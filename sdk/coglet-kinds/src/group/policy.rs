//! What a group decides, and the policy it starts with.
use crate::contract::{Do, Handling, Raised, Trouble as Kind};
use crate::manage::Fault;
use crate::step::SECOND;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// The decisions of a group.
pub trait Policy {
    /// The member that gets a request, or `None` to keep it waiting. `attempts` is
    /// how many members lost it before.
    fn pick(&self, members: &[Candidate<'_>], body: &Value, attempts: u32) -> Option<usize>;
    /// The member that keeps a stream. The answer must not change while the
    /// members stay the same, because the stream's running state lives there.
    /// This one moves as few streams as possible when members come and go.
    fn keep(&self, members: &[&str], stream: &str) -> Option<usize> {
        (0..members.len()).max_by_key(|i| Sha256::digest([members[*i], stream].join("\0")))
    }
    fn recover(&self, failure: &Trouble<'_>) -> Recovery;
    /// Requests a member must complete before its code counts as good.
    fn proof(&self) -> u32;
    /// Members that may be given one request before the caller hears it failed.
    fn attempts(&self) -> u32;
    /// Whether a request this member loses has used up an attempt.
    fn counts(&self, _member: &str) -> bool {
        true
    }
    /// The answer to an exception a member raised about a request, and when to give it,
    /// or `None` to raise the exception further. `before` says how many of its kind this
    /// policy has answered for the request, and `now` when the member asked first.
    fn handle(&self, _exception: &Raised, _before: usize, _now: u64) -> Option<(u64, Handling)> {
        None
    }
    /// How long a member may keep a request before it counts as an attempt.
    fn patience(&self) -> u64;
}

pub struct Candidate<'a> {
    pub name: &'a str,
    pub open_requests: usize,
}

pub struct Trouble<'a> {
    pub fault: &'a Fault,
    /// The last code this member proved, if it is not the code that failed.
    pub good: Option<&'a str>,
    /// Failures of this very event so far, this one included.
    pub event_failures: usize,
    /// Failures and replacements of this member, this one included, by time. Failures of
    /// code that was taken back since are not among them.
    pub failures: &'a [u64],
    pub replacements: &'a [u64],
    pub now: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// Same code, same event.
    Restart,
    /// The last good code on the current state, same event.
    RollBack,
    /// Same code, without the event that fails.
    DropEvent,
    /// A new member with fresh state.
    Replace,
    /// Leave it stopped and raise it.
    GiveUp,
}

/// The policy a group starts with.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Simple {
    /// Requests one member may work on at a time. Above 1, dropping an event
    /// costs every request of that member an attempt: the host does not say
    /// which of them the event was about.
    pub capacity: usize,
    pub proof: u32,
    pub attempts: u32,
    /// An event that fails this often is dropped. Before that, and at its second failure at
    /// the latest, the member goes back to its last good code.
    pub event_failures: usize,
    /// A member that fails more often than this within the window goes back to its last
    /// good code. Without any it is replaced.
    pub failures: usize,
    /// A member replaced this often within the window is given up.
    pub replacements: usize,
    pub window_us: u64,
    pub patience_us: u64,
    /// The kinds of exceptions that a request gets new tries for before they are raised
    /// further, with the pause before each try. Those that only a person may answer
    /// always go up.
    pub retries_us: BTreeMap<Kind, Vec<u64>>,
}
/// Whoever waits longer than this for something to work by itself should be asked.
const LONG: u64 = 24 * 3600 * SECOND;
impl Default for Simple {
    fn default() -> Self {
        Self {
            capacity: 1,
            proof: 1,
            attempts: 3,
            event_failures: 2,
            failures: 8,
            replacements: 2,
            window_us: 600 * SECOND,
            patience_us: 24 * 3600 * SECOND,
            retries_us: BTreeMap::new(),
        }
    }
}
impl Policy for Simple {
    fn pick(&self, members: &[Candidate<'_>], _: &Value, _: u32) -> Option<usize> {
        (0..members.len())
            .filter(|i| members[*i].open_requests < self.capacity)
            .min_by_key(|i| members[*i].open_requests)
    }
    fn recover(&self, t: &Trouble<'_>) -> Recovery {
        let recent = |times: &[u64]| {
            times
                .iter()
                .filter(|at| t.now - **at < self.window_us)
                .count()
        };
        let often = recent(t.failures) > self.failures;
        // Failures now and then can be chance, and to go back for them would cost code
        // that is good.
        let again = t.event_failures >= self.event_failures.min(2);
        if t.good.is_some() && (again || often) {
            Recovery::RollBack
        } else if often {
            if recent(t.replacements) < self.replacements {
                Recovery::Replace
            } else {
                Recovery::GiveUp
            }
        } else if t.event_failures >= self.event_failures {
            Recovery::DropEvent
        } else {
            Recovery::Restart
        }
    }
    fn proof(&self) -> u32 {
        self.proof
    }
    fn attempts(&self) -> u32 {
        self.attempts
    }
    fn patience(&self) -> u64 {
        self.patience_us
    }
    fn handle(&self, exception: &Raised, before: usize, now: u64) -> Option<(u64, Handling)> {
        if matches!(exception.kind, Kind::Permission | Kind::Access) {
            return None;
        }
        let pause = *self.retries_us.get(&exception.kind)?.get(before)?;
        let ready = exception.retry_at.unwrap_or(now);
        if ready > now.saturating_add(LONG) {
            return None;
        }
        let handling = Handling {
            what: Do::Retry,
            say: None,
            by: "the supervisor".into(),
        };
        Some((ready.max(now.saturating_add(pause)), handling))
    }
}
