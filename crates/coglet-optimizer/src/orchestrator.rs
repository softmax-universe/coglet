//! Sole scheduling decision point for Factory/Optimizer turns. One instance is
//! scoped to one coglet/account. Calls are serialized by its host and use injected
//! monotonic logical milliseconds, never wall-clock time.
//!
//! Ledger reads are admission snapshots, NOT atomic gateway reservations. The
//! executor must still enqueue through Gateway (which reserves transactionally)
//! before spending, use estimated_cost as a hard execution ceiling, acknowledge
//! preemption cancellation before launching its replacement, and persist state.
//! No scheduler verdict grants policy installation rights: Gate admits patches.
use crate::scanner::bounded_text;
use coglet_llm::{Gateway, Ledger};
use serde::{Deserialize, Serialize};

pub const PREEMPT_WITHIN_MS: u64 = 60_000;
pub const MAX_REQUESTS: usize = 32;
/// Read-only adapter; errors fail closed, without scheduler mutation.
pub trait SpendLedger {
    fn ledger(&self, coglet: &str) -> Result<Ledger, String>;
}
impl SpendLedger for Gateway {
    fn ledger(&self, coglet: &str) -> Result<Ledger, String> {
        Gateway::ledger(self, coglet)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Asker {
    Scanner,
    Metacognition,
    EpisodeEnd,
    Review,
    Sleep,
    Operator,
    Gate,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Urgency {
    Deferred,
    StalledNow,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub asker: Asker,
    pub urgency: Urgency,
    /// Stable semantic dedupe key, scoped to this scheduler/account.
    pub about: String,
    pub brief: String,
    /// Upper-bound execution estimate in ledger micro-units; no floats.
    pub estimated_cost: u64,
}
impl Request {
    fn validate(&self) -> Result<(), String> {
        bounded_text(&self.about)?;
        bounded_text(&self.brief)?;
        if self.estimated_cost > i64::MAX as u64 {
            return Err("estimate outside ledger range".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    pub id: u64,
    pub started_ms: u64,
    pub urgency: Urgency,
    pub requests: Vec<Request>,
    pub estimated_cost: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ruling {
    Start(Turn),
    Covered,
    Merged,
    Preempted { previous: Turn, next: Turn },
    CapReached,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowCap {
    pub duration_ms: u64,
    pub microunits: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SchedulerState {
    coglet: String,
    cap: Option<WindowCap>,
    window_start: Option<u64>,
    window_used: u64,
    last_ms: Option<u64>,
    next_id: u64,
    running: Option<Turn>,
    waiting: Vec<Request>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "SchedulerState", into = "SchedulerState")]
pub struct Orchestrator {
    state: SchedulerState,
}
impl From<Orchestrator> for SchedulerState {
    fn from(o: Orchestrator) -> Self {
        o.state
    }
}
impl TryFrom<SchedulerState> for Orchestrator {
    type Error = String;
    fn try_from(s: SchedulerState) -> Result<Self, String> {
        validate_config(&s.coglet, s.cap)?;
        validate_requests(&s.waiting)?;
        if s.next_id == 0
            || s.cap.is_some_and(|c| s.window_used > c.microunits)
            // Recorded capped usage must never be mistaken for first use by clock().
            || (s.cap.is_some() && s.window_used > 0 && s.window_start.is_none())
            || s.window_start
                .is_some_and(|w| s.last_ms.is_none_or(|last| w > last))
        {
            return Err("invalid scheduler state".into());
        }
        if let Some(t) = &s.running {
            validate_requests(&t.requests)?;
            if t.requests.is_empty()
                || t.id >= s.next_id
                || t.id == 0
                || t.estimated_cost != total(&t.requests)?
                || t.urgency != urgency(&t.requests)
                || s.last_ms.is_none_or(|last| t.started_ms > last)
                || t.requests
                    .iter()
                    .any(|r| s.waiting.iter().any(|w| w.about == r.about))
            {
                return Err("invalid running turn".into());
            }
        }
        Ok(Self { state: s })
    }
}
fn validate_config(coglet: &str, cap: Option<WindowCap>) -> Result<(), String> {
    bounded_text(coglet)?;
    if cap.is_some_and(|c| c.duration_ms == 0 || c.microunits > i64::MAX as u64) {
        return Err("invalid window cap".into());
    }
    Ok(())
}
fn validate_requests(requests: &[Request]) -> Result<(), String> {
    if requests.len() > MAX_REQUESTS {
        return Err("too many requests".into());
    }
    let mut keys = std::collections::BTreeSet::new();
    for r in requests {
        r.validate()?;
        if !keys.insert(&r.about) {
            return Err("duplicate request".into());
        }
    }
    total(requests)?;
    Ok(())
}
fn total(requests: &[Request]) -> Result<u64, String> {
    requests.iter().try_fold(0u64, |sum, r| {
        sum.checked_add(r.estimated_cost)
            .filter(|n| *n <= i64::MAX as u64)
            .ok_or_else(|| "estimate overflow".into())
    })
}
fn urgency(requests: &[Request]) -> Urgency {
    requests
        .iter()
        .map(|r| r.urgency)
        .max()
        .unwrap_or(Urgency::Deferred)
}
impl Orchestrator {
    pub fn new(coglet: impl Into<String>, cap: Option<WindowCap>) -> Result<Self, String> {
        let coglet = coglet.into();
        validate_config(&coglet, cap)?;
        Ok(Self {
            state: SchedulerState {
                coglet,
                cap,
                window_start: None,
                window_used: 0,
                last_ms: None,
                next_id: 1,
                running: None,
                waiting: Vec::new(),
            },
        })
    }
    pub fn running(&self) -> Option<&Turn> {
        self.state.running.as_ref()
    }
    pub fn waiting(&self) -> &[Request] {
        &self.state.waiting
    }
    fn clock(&mut self, now: u64) -> Result<(), String> {
        if self.state.last_ms.is_some_and(|last| now < last) {
            return Err("logical clock regressed".into());
        }
        self.state.last_ms = Some(now);
        if let Some(cap) = self.state.cap
            && self
                .state
                .window_start
                .is_none_or(|start| now - start >= cap.duration_ms)
        {
            self.state.window_start = Some(now);
            self.state.window_used = 0;
        }
        Ok(())
    }
    fn allows(&self, cost: u64, ledger: &impl SpendLedger) -> Result<bool, String> {
        let l = ledger.ledger(&self.state.coglet)?;
        let available = if l.budget < 0 || l.spent < 0 || l.reserved < 0 {
            None
        } else {
            l.budget
                .checked_sub(l.spent)
                .and_then(|n| n.checked_sub(l.reserved))
                .filter(|n| *n >= 0)
        };
        Ok(available.is_some_and(|n| cost <= n as u64)
            && self.state.cap.is_none_or(|c| {
                self.state
                    .window_used
                    .checked_add(cost)
                    .is_some_and(|used| used <= c.microunits)
            }))
    }
    fn start(&mut self, mut requests: Vec<Request>, now: u64) -> Result<Turn, String> {
        validate_requests(&requests)?;
        let cost = total(&requests)?;
        // Stable sort: urgency first, arrival order within a lane.
        requests.sort_by_key(|r| std::cmp::Reverse(r.urgency));
        let id = self.state.next_id;
        self.state.next_id = id.checked_add(1).ok_or("turn id exhausted")?;
        if self.state.cap.is_some() {
            self.state.window_used = self
                .state
                .window_used
                .checked_add(cost)
                .ok_or("window overflow")?;
        }
        let turn = Turn {
            id,
            started_ms: now,
            urgency: urgency(&requests),
            requests,
            estimated_cost: cost,
        };
        self.state.waiting.clear();
        self.state.running = Some(turn.clone());
        Ok(turn)
    }
    pub fn ask(
        &mut self,
        request: Request,
        now_ms: u64,
        ledger: &impl SpendLedger,
    ) -> Result<Ruling, String> {
        request.validate()?;
        // Transactional in-memory updates: even ledger errors/overflow leave the
        // original serializable scheduler unchanged.
        let mut next = self.clone();
        next.clock(now_ms)?;
        if next.state.waiting.iter().any(|r| r.about == request.about)
            || next
                .running()
                .is_some_and(|t| t.requests.iter().any(|r| r.about == request.about))
        {
            return Ok(Ruling::Covered);
        }
        let previous = next.state.running.clone();
        let preempt = previous.as_ref().is_some_and(|t| {
            request.urgency > t.urgency && now_ms - t.started_ms < PREEMPT_WITHIN_MS
        });
        let mut requests = next.state.waiting.clone();
        requests.push(request);
        if preempt {
            requests.extend(
                previous
                    .as_ref()
                    .expect("preempt has running")
                    .requests
                    .clone(),
            );
        }
        validate_requests(&requests)?;
        if !next.allows(total(&requests)?, ledger)? {
            return Ok(Ruling::CapReached);
        }
        let ruling = if previous.is_none() || preempt {
            let turn = next.start(requests, now_ms)?;
            if let Some(previous) = previous {
                Ruling::Preempted {
                    previous,
                    next: turn,
                }
            } else {
                Ruling::Start(turn)
            }
        } else {
            next.state.waiting = requests;
            Ruling::Merged
        };
        *self = next;
        Ok(ruling)
    }
    /// Completion is identity-fenced: a cancelled/preempted turn cannot complete
    /// its replacement. Pending requests survive cap refusal and can be resumed.
    pub fn complete(
        &mut self,
        turn_id: u64,
        now_ms: u64,
        ledger: &impl SpendLedger,
    ) -> Result<Option<Ruling>, String> {
        if self.running().is_none_or(|t| t.id != turn_id) {
            return Err("stale turn completion".into());
        }
        let mut next = self.clone();
        next.clock(now_ms)?;
        next.state.running = None;
        let ruling = next.resume(now_ms, ledger)?;
        *self = next;
        Ok(ruling)
    }
    pub fn resume(
        &mut self,
        now_ms: u64,
        ledger: &impl SpendLedger,
    ) -> Result<Option<Ruling>, String> {
        let mut next = self.clone();
        next.clock(now_ms)?;
        if next.running().is_some() {
            return Err("turn still running".into());
        }
        let ruling = if next.state.waiting.is_empty() {
            None
        } else if !next.allows(total(&next.state.waiting)?, ledger)? {
            Some(Ruling::CapReached)
        } else {
            Some(Ruling::Start(
                next.start(next.state.waiting.clone(), now_ms)?,
            ))
        };
        *self = next;
        Ok(ruling)
    }
}
