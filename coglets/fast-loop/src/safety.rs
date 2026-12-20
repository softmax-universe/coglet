//! Local, authenticated world-memory projection. No remote reads on the reflex path.
use coglet_fast_loop::policy::ExpectedResult;
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
pub const CONFIG: &str = "/code/live-safety.json";
/// Implemented by the authorized Optimizer host's existing manage client. The
/// port must retain signed, admitted artifacts and reapply via manage.patch;
/// this interface grants no authority and never rebuilds Factory output.
pub trait ManagePort {
    fn current_version(&mut self, skill: &str) -> Result<u64>;
    fn known_good(&mut self, skill: &str, version: u64) -> Result<bool>;
    fn manage_patch(
        &mut self,
        skill: &str,
        expected_version: u64,
        admitted_version: u64,
    ) -> Result<()>;
}
pub fn rollback(port: &mut impl ManagePort, entry: &SetAside) -> Result<()> {
    let target = entry
        .rollback_version
        .filter(|v| *v > 0 && *v < entry.version)
        .ok_or(HostError::InvalidArgument)?;
    if !port.known_good(&entry.skill_id, target)? {
        return Err(HostError::PermissionDenied);
    }
    let current = port.current_version(&entry.skill_id)?;
    if current == target {
        return Ok(());
    } // reply-lost recovery, no duplicate patch
    if current != entry.version {
        return Err(HostError::Conflict);
    }
    port.manage_patch(&entry.skill_id, entry.version, target)
}
type Result<T> = std::result::Result<T, HostError>;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedDelta {
    pub world: ExpectedResult,
    /// Minimum receipt-backed counts, not UI estimates.
    pub evidence: BTreeMap<String, u64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub version: u64,
    pub delta: ExpectedDelta,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub memory: String,
    pub coworld: String,
    pub skills: BTreeMap<String, Binding>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetAside {
    pub skill_id: String,
    pub version: u64,
    pub reason: String,
    pub set_aside_at: u64,
    pub rollback_version: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub coworld: String,
    pub revision: u64,
    pub world: Value,
    pub set_aside: Vec<SetAside>,
    pub receipt_id: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub config: Option<Config>,
    pub snapshot: Option<Snapshot>,
    pub denied: Vec<(String, u64)>,
    pub surprises: BTreeMap<String, u64>,
}
impl State {
    pub fn configure(&mut self, bytes: Option<Vec<u8>>) -> Result<()> {
        let Some(bytes) = bytes else {
            return if self.config.is_some() {
                Err(HostError::PermissionDenied)
            } else {
                Ok(())
            };
        };
        if bytes.len() > 16384 {
            return Err(HostError::ResourceExhausted);
        }
        let c: Config = serde_json::from_slice(&bytes).map_err(|_| HostError::InvalidArgument)?;
        if c.memory.is_empty()
            || c.coworld.is_empty()
            || c.skills.len() > 32
            || c.skills
                .values()
                .any(|b| b.version == 0 || b.delta.evidence.len() > 8)
            || self
                .config
                .as_ref()
                .is_some_and(|old| old.memory != c.memory || old.coworld != c.coworld)
        {
            return Err(HostError::InvalidArgument);
        }
        self.config = Some(c);
        Ok(())
    }
    pub fn install(&mut self, snapshot: Snapshot) -> Result<()> {
        let c = self.config.as_ref().ok_or(HostError::PermissionDenied)?;
        if snapshot.coworld != c.coworld
            || snapshot.set_aside.len() > 128
            || !snapshot.world.is_object()
            || self.snapshot.as_ref().is_some_and(|s| {
                snapshot.revision < s.revision || snapshot.revision == s.revision && &snapshot != s
            })
        {
            return Err(HostError::Conflict);
        }
        self.snapshot = Some(snapshot);
        Ok(())
    }
    pub fn banned(&self, skill: &str) -> Option<&SetAside> {
        let version = self.config.as_ref()?.skills.get(skill)?.version;
        self.snapshot
            .as_ref()?
            .set_aside
            .iter()
            .find(|s| s.skill_id == skill && s.version == version)
    }
    pub fn allowed(&self, skill: &str) -> bool {
        let Some(c) = &self.config else {
            return true;
        };
        let Some(b) = c.skills.get(skill) else {
            return false;
        };
        self.snapshot.is_some()
            && self.banned(skill).is_none()
            && !self.denied.contains(&(skill.into(), b.version))
    }

    pub fn deny_version(&mut self, skill: &str, version: u64) -> Result<()> {
        let key = (skill.into(), version);
        if !self.denied.contains(&key) {
            if self.denied.len() >= 128 {
                return Err(HostError::ResourceExhausted);
            }
            self.denied.push(key);
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub skill: String,
    pub version: u64,
    pub delta: ExpectedDelta,
    pub before_revision: u64,
    pub before_world: Value,
}
impl State {
    pub fn check(&self, skill: &str) -> Option<Check> {
        let binding = self.config.as_ref()?.skills.get(skill)?;
        let snapshot = self.snapshot.as_ref()?;
        Some(Check {
            skill: skill.into(),
            version: binding.version,
            delta: binding.delta.clone(),
            before_revision: snapshot.revision,
            before_world: snapshot.world.clone(),
        })
    }
    pub fn verify(&self, check: &Check, receipt_id: &str, evidence: &Value) -> bool {
        self.allowed(&check.skill)
            && !self.denied.contains(&(check.skill.clone(), check.version))
            && self.snapshot.as_ref().is_some_and(|s| {
                !s.set_aside
                    .iter()
                    .any(|e| e.skill_id == check.skill && e.version == check.version)
                    && s.revision > check.before_revision
                    && s.receipt_id.as_deref() == Some(receipt_id)
                    && check.delta.world.verify(&check.before_world, &s.world)
                    && check
                        .delta
                        .evidence
                        .iter()
                        .all(|(key, min)| evidence[key].as_u64().is_some_and(|n| n >= *min))
            })
    }
}

/// Verify the selected progress counter against the body state captured before
/// dispatch and the state in the matched terminal receipt. Collection uses
/// the exact inventory key named by the mission's unit. Both maps must have
/// been observed. A missing item in a known inventory has a count of zero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutcomeTracker {
    pub counter: ProgressCounter,
    before: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressCounter {
    pub kind: String,
    pub unit: String,
}
impl ProgressCounter {
    pub fn valid(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "changed" | "cleared" | "placed" | "collected"
        ) && (1..=128).contains(&self.unit.len())
            && !self.unit.chars().any(char::is_control)
    }

    fn count(&self, state: &Value) -> Option<u64> {
        if self.kind == "collected" {
            let inventory = state["inventory"].as_object()?;
            inventory.get(&self.unit).map_or(Some(0), Value::as_u64)
        } else {
            state[&self.kind].as_u64()
        }
    }
}
impl OutcomeTracker {
    pub fn begin(counter: ProgressCounter, state: &Value) -> Self {
        let before = counter.count(state);
        Self { counter, before }
    }

    pub fn evidence(&self, state: &Value, claimed: &Value) -> Value {
        let measured = self
            .counter
            .count(state)
            .zip(self.before)
            .and_then(|(after, before)| after.checked_sub(before));
        match (measured, claimed[&self.counter.kind].as_u64()) {
            (Some(delta), Some(n)) if n <= delta && (self.counter.kind != "collected" || n > 0) => {
                serde_json::json!({&self.counter.kind: n})
            }
            _ => Value::Null,
        }
    }
}

const MINUTE_US: u64 = 60_000_000;

/// Fixed-size, receipt/observation-driven recovery. The latch prevents
/// automatic re-entry until a new owner instruction.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Healer {
    alive: Option<bool>,
    deaths: [Option<u64>; 3],
    failures: [Option<u64>; 4],
    failed_action: Option<String>,
    pub halted: bool,
}
impl Healer {
    pub fn observe(&mut self, alive: bool, now: u64) -> bool {
        if self.alive.replace(alive) == Some(true) && !alive {
            self.deaths.rotate_left(1);
            self.deaths[2] = Some(now);
            if within(self.deaths[0], now, 5 * MINUTE_US) {
                return self.halt();
            }
        }
        false
    }

    pub fn receipt(&mut self, action: &str, success: bool, now: u64) -> bool {
        if success || self.failed_action.as_deref() != Some(action) {
            self.failures = [None; 4];
            self.failed_action = (!success).then(|| action.to_owned());
        }
        if !success {
            self.failures.rotate_left(1);
            self.failures[3] = Some(now);
            if within(self.failures[0], now, 10 * MINUTE_US) {
                return self.halt();
            }
        }
        false
    }

    pub fn owner_instruction(&mut self) {
        *self = Self {
            alive: self.alive,
            ..Self::default()
        };
    }

    fn halt(&mut self) -> bool {
        !std::mem::replace(&mut self.halted, true)
    }
}

fn within(start: Option<u64>, now: u64, window: u64) -> bool {
    start
        .and_then(|at| now.checked_sub(at))
        .is_some_and(|age| age <= window)
}

impl super::Router {
    pub(super) fn heal<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut super::State,
        e: &Event,
        reason: &str,
    ) -> Result<()> {
        s.concierge.supersede(true)?;
        s.stop_epoch = s
            .stop_epoch
            .checked_add(1)
            .ok_or(HostError::ResourceExhausted)?;
        self.slow(ctx, s, e, reason)?;
        if s.queued.as_ref().is_some_and(|q| q.trigger == "stop")
            || s.flight.as_ref().is_some_and(|f| f.owner_stop)
        {
            return Ok(());
        }
        let was_cancelling =
            s.mode == super::Mode::Pausing && s.queued.is_none() && !s.healing_pause;
        s.queued = None;
        if !was_cancelling && s.cursor.is_some() {
            self.control(ctx, s, e, "preempted")?;
        }
        if was_cancelling {
            return Ok(());
        }
        if s.pause_id.is_some() {
            s.healing_pause = true;
            return Ok(());
        }
        if s.flight.is_none() {
            s.cursor = None;
            s.mode = super::Mode::Idle;
            s.priority = 0;
            return Ok(());
        }
        if let Some(cursor) = &mut s.cursor {
            cursor.uncertain = true;
        }
        Self::next_lease(s)?;
        s.mode = super::Mode::Pausing;
        s.healing_pause = true;
        s.pause_correlation = Some(e.correlation_id.clone());
        s.pause_id = Some(self.notify(
            ctx,
            e,
            "body.pause",
            json!({"lease":s.lease,"action_id":s.flight.as_ref().map(|f| &f.id)}),
        )?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcome_requires_measured_delta_and_never_trusts_claimed_completion() {
        for kind in ["changed", "cleared", "placed"] {
            let tracker = OutcomeTracker::begin(
                ProgressCounter {
                    kind: kind.into(),
                    unit: "blocks".into(),
                },
                &json!({kind: 10}),
            );
            assert!(
                tracker
                    .evidence(&json!({kind: 10}), &json!({kind: 1}))
                    .is_null()
            );
            assert!(
                tracker
                    .evidence(&json!({kind: 11}), &json!({kind: 2}))
                    .is_null()
            );
            assert!(
                tracker
                    .evidence(&json!({kind: 9}), &json!({kind: 1}))
                    .is_null()
            );
            assert!(tracker.evidence(&json!({}), &json!({kind: 1})).is_null());
            assert_eq!(
                tracker.evidence(&json!({kind: 12}), &json!({kind: 2})),
                json!({kind: 2})
            );
        }
        let counter = ProgressCounter {
            kind: "collected".into(),
            unit: "oak_log".into(),
        };
        let tracker = OutcomeTracker::begin(counter.clone(), &json!({"inventory": {}}));
        assert_eq!(
            tracker.evidence(&json!({"inventory":{"oak_log":3}}), &json!({"collected":3})),
            json!({"collected":3})
        );
        assert!(
            tracker
                .evidence(&json!({"inventory":{"stone":3}}), &json!({"collected":3}))
                .is_null()
        );
        assert!(
            tracker
                .evidence(&json!({}), &json!({"collected":3}))
                .is_null()
        );
        let unknown = OutcomeTracker::begin(counter, &Value::Null);
        assert!(
            unknown
                .evidence(&json!({"inventory":{"oak_log":3}}), &json!({"collected":3}))
                .is_null()
        );
    }

    #[test]
    fn healer_windows_expire_and_success_breaks_failed_act_streak() {
        let mut healer = Healer::default();
        for _ in 0..4 {
            let now = healer.deaths.last().copied().flatten().unwrap_or(0) + 6 * MINUTE_US;
            assert!(!healer.observe(true, now - 1));
            assert!(!healer.observe(false, now));
        }
        for time in 0..3 {
            assert!(!healer.receipt("op", false, time));
        }
        assert!(!healer.receipt("op", true, 3));
        for time in 4..7 {
            assert!(!healer.receipt("op", false, time));
        }
        assert!(healer.receipt("op", false, 7));
        assert!(!healer.receipt("op", false, 8));
        healer.owner_instruction();
        assert!(!healer.halted);
    }
}
