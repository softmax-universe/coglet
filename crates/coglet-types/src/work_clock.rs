//! Separate executor time from the immutable origin tuple.
//!
//! This is arithmetic, NOT clock discovery or authentication. The native host
//! must authenticate the complete mapping against the actual retained origin
//! and executor runtime anchors and the current peer session before admitting a
//! guest step or publishing any of its effects. A code file by itself is not
//! that proof. No wire payload may supply this mapping.
use serde::{Deserialize, Serialize};

pub const MAX_LIFETIME_US: u64 = 30_000_000;
pub const CLOCK_PATH: &str = "/code/fast-loop/work-clock.json";

/// Trusted supervisor calibration: the original runtime was sampled between
/// `executor_before` and `executor_after` in the executor's ACTUAL runtime epoch.
/// Project from the EARLIER endpoint, never the midpoint/later endpoint: network
/// uncertainty can shorten an origin expiry, never extend it. The supervisor
/// owns clock-rate/uncertainty qualification over this bounded validity window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockMapping {
    pub origin_router: String,
    pub executor_router: String,
    pub origin: String,
    pub owner: String,
    pub executor: String,
    pub origin_anchor: String,
    pub executor_anchor: String,
    pub peer_epoch: String,
    pub work_epoch: u64,
    pub origin_sample: u64,
    pub executor_before: u64,
    pub executor_after: u64,
    pub valid_until: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionDeadline {
    pub mapping: ClockMapping,
    pub local_deadline: u64,
}

fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn principal(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix).is_some_and(|s| hex(s, 64))
}
impl ClockMapping {
    pub fn valid(&self) -> bool {
        principal(&self.origin_router, "hub:")
            && principal(&self.executor_router, "hub:")
            && self.origin_router != self.executor_router
            && principal(&self.origin, "coglet:")
            && principal(&self.owner, "coglet:")
            && principal(&self.executor, "coglet:")
            && self.origin != self.executor
            && hex(&self.origin_anchor, 64)
            && hex(&self.executor_anchor, 64)
            && hex(&self.peer_epoch, 32)
            && self.work_epoch > 0
            && self.origin_sample > 0
            && self.executor_before > 0
            && self.executor_before <= self.executor_after
            && self.executor_after < self.valid_until
            && self
                .valid_until
                .checked_sub(self.executor_before)
                .is_some_and(|lifetime| lifetime <= MAX_LIFETIME_US)
    }

    pub fn deadline(&self, origin_deadline: u64, now: u64) -> Option<ExecutionDeadline> {
        if !self.valid() || now < self.executor_after || now >= self.valid_until {
            return None;
        }
        let remaining = origin_deadline.checked_sub(self.origin_sample)?;
        let projected = self.executor_before.checked_add(remaining)?;
        if projected.checked_sub(now)? > MAX_LIFETIME_US {
            return None;
        }
        let local_deadline = projected.min(self.valid_until);
        let lifetime = local_deadline.checked_sub(now)?;
        if lifetime == 0 || lifetime > MAX_LIFETIME_US {
            return None;
        }
        Some(ExecutionDeadline {
            mapping: self.clone(),
            local_deadline,
        })
    }
}
impl ExecutionDeadline {
    pub fn current(&self, mapping: Option<&ClockMapping>, origin_deadline: u64, now: u64) -> bool {
        mapping == Some(&self.mapping)
            && self.mapping.deadline(origin_deadline, now).as_ref() == Some(self)
    }
}
