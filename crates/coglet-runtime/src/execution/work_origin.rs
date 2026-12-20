//! Original Work emission custody, retained in the SAME begin/result WAL frames.
//! This relies on trusted Engine/authenticated recovery custody; it is not
//! independent guest replay, assignment, execution or publication permission.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkOrigin {
    anchor: String,
    instance: String,
    logical_us: u64,
    continuous_us: u64,
}

impl RuntimeService {
    /// Pin the immutable Work binding, not a transport's translated outer
    /// deadline. This is deterministic data, never evidence of an emission.
    /// The native lookup below must still resolve ONE actual original action.
    pub fn work_request_binding_pin(action: &Value) -> Result<String> {
        if action["capability"] != "intent.request"
            || !action["coglet"].is_string()
            || !action["args"].is_object()
            || !action["correlation_id"].is_string()
        {
            return Err("invalid original Work binding".into());
        }
        Ok(digest(&cbor(&json!({
            "origin": action["coglet"],
            "request": action["args"],
            "correlation": action["correlation_id"],
        }))?))
    }

    pub(super) fn validate_work_origins(state: &ServiceState, records: &[Value]) -> Result<()> {
        let hex = |s: &str, n: usize| {
            s.len() == n
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        let valid = |p: &WorkOrigin| hex(&p.anchor, 64) && hex(&p.instance, 64);
        if state.work_origins.len() > 4096
            || state
                .work_attempt_origin
                .as_ref()
                .is_some_and(|p| !valid(p) || state.runtime.unresolved_attempt.is_none())
        {
            return Err("invalid original Work provenance state".into());
        }
        if state.work_origins.is_empty() {
            return Ok(());
        }
        let actions: BTreeMap<_, _> = records
            .iter()
            .flat_map(|r| r["actions"].as_array().into_iter().flatten())
            .filter(|a| a["capability"] == "intent.request")
            .filter_map(|a| a["id"].as_str().map(|id| (id, a)))
            .collect();
        for (id, pin) in &state.work_origins {
            if !hex(id, 32)
                || !valid(pin)
                || actions.get(id.as_str()).is_none_or(|a| {
                    !a["args"]["deadline"]
                        .as_u64()
                        .and_then(|d| d.checked_sub(pin.logical_us))
                        .is_some_and(|r| r > 0 && r <= coglet_types::work_clock::MAX_LIFETIME_US)
                })
            {
                return Err("original Work provenance differs from committed history".into());
            }
        }
        Ok(())
    }

    pub(super) fn work_origin(&self) -> Result<Option<WorkOrigin>> {
        // Logical-only runtimes and legacy records never acquire native proof.
        if self.state.clock_anchor.is_none() {
            return Ok(None);
        }
        let observed = self.watched_clock_observation()?;
        Ok(Some(WorkOrigin {
            anchor: observed.anchor().into(),
            instance: observed.instance().into(),
            logical_us: observed.logical_us(),
            continuous_us: observed.continuous_us(),
        }))
    }

    pub(super) fn retain_work_origins(next: &mut ServiceState, record: &Value) -> Result<()> {
        let Some(origin) = next.work_attempt_origin.take() else {
            return Ok(());
        };
        // Keep only custody which could still be live for this actual emitter.
        // Historical journal/dispatch receipts remain untouched. Removed origins
        // are never backfilled from a later query or a reopened instance.
        next.work_origins.retain(|_, old| {
            old.instance == origin.instance
                && old.anchor == origin.anchor
                && origin
                    .logical_us
                    .checked_sub(old.logical_us)
                    .is_none_or(|age| age < coglet_types::work_clock::MAX_LIFETIME_US)
        });
        for action in record["actions"].as_array().ok_or("missing actions")? {
            if action["capability"] != "intent.request" {
                continue;
            }
            // Never make an originally unbounded request eligible by waiting
            // until a later sample happens to be within the safety horizon.
            if !action["args"]["deadline"]
                .as_u64()
                .and_then(|d| d.checked_sub(origin.logical_us))
                .is_some_and(|r| r > 0 && r <= coglet_types::work_clock::MAX_LIFETIME_US)
            {
                continue;
            }
            let id = action["id"].as_str().ok_or("missing action id")?;
            if next.work_origins.len() >= 4096 {
                // No provenance for excess requests, and no later backfill.
                // Never strand a genuine already-entered outcome/reconciliation
                // on an optional provenance-ledger capacity boundary.
                continue;
            }
            if next.work_origins.contains_key(id) {
                return Err("conflict: original Work action provenance already retained".into());
            }
            next.work_origins.insert(id.into(), origin.clone());
        }
        Ok(())
    }

    /// Read-only original-emission sample for a trusted native supervisor. The
    /// caller must already own this service; this never reopens or rebases it.
    pub fn supervised_work_request_pin(
        &self,
        id: &str,
        action_sha256: &str,
    ) -> Result<RuntimeClockObservation> {
        if !self.store.is_healthy() {
            return Err("original Work WAL requires recovery".into());
        }
        let action = self.original_work_action_pin(id, action_sha256)?;
        let sample = self.watched_clock_observation()?;
        self.original_work_action(&action, &sample)?;
        Ok(sample)
    }

    /// Resolve the original request from its full immutable binding. Surface
    /// adapters translate an action's OUTER deadline; they cannot know its ABI
    /// action digest by hashing that translated envelope. This lookup never
    /// adopts their timestamp, and refuses duplicate original request IDs even
    /// when the duplicate happens to have identical binding bytes.
    pub fn supervised_work_request_binding(
        &self,
        request: &str,
        binding_sha256: &str,
    ) -> Result<RuntimeClockObservation> {
        let action = self.original_work_binding(request, binding_sha256)?;
        let sample = self.watched_clock_observation()?;
        self.original_work_action(&action, &sample)?;
        Ok(sample)
    }

    pub(crate) fn original_work_binding(&self, request: &str, pin: &str) -> Result<Value> {
        let hex = |s: &str, n: usize| {
            s.len() == n
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if !hex(request, 32) || !hex(pin, 64) {
            return Err("invalid original Work binding pin".into());
        }
        let mut actions = self
            .store
            .record_heads()
            .iter()
            .flat_map(|r| r["actions"].as_array().into_iter().flatten())
            .filter(|a| a["capability"] == "intent.request" && a["args"]["request"] == request);
        let action = actions.next().ok_or("original Work request missing")?;
        if actions.next().is_some() || Self::work_request_binding_pin(action)? != pin {
            return Err("original Work binding pin mismatch or ambiguous request".into());
        }
        Ok(action.clone())
    }

    pub(crate) fn original_work_action_pin(&self, id: &str, pin: &str) -> Result<Value> {
        let hex = |s: &str, n: usize| {
            s.len() == n
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if !hex(id, 32) || !hex(pin, 64) {
            return Err("invalid original Work action pin".into());
        }
        let mut actions = self
            .store
            .record_heads()
            .iter()
            .flat_map(|r| r["actions"].as_array().into_iter().flatten())
            .filter(|a| a["id"] == id);
        let action = actions.next().ok_or("original Work action missing")?;
        if actions.next().is_some() || digest(&cbor(action)?) != pin {
            return Err("original Work action pin mismatch".into());
        }
        Ok(action.clone())
    }

    /// Resolve only an exact action actually emitted by this native instance.
    /// A journal or retained anchor alone cannot recreate live origin custody.
    /// Used under the original source's runtime lock and monotonic watch.
    pub(crate) fn original_work_action(
        &self,
        action: &Value,
        now: &RuntimeClockObservation,
    ) -> Result<()> {
        if !self.store.is_healthy() {
            return Err("original Work WAL requires recovery".into());
        }
        if action["capability"] != "intent.request" || action["coglet"] != now.coglet() {
            return Err("original Work action binding mismatch".into());
        }
        self.catalog
            .check("intent.request", "action", false, &action["args"])?;
        let origin = self
            .state
            .work_origins
            .get(action["id"].as_str().ok_or("missing action id")?)
            .ok_or("original Work emission custody missing")?;
        if origin.anchor != now.anchor()
            || origin.instance != now.instance()
            || now.logical_us() < origin.logical_us
            || now.continuous_us() < origin.continuous_us
        {
            return Err("original Work emitting runtime retired".into());
        }
        // Initial setup actions are not emissions. Recheck request uniqueness
        // on EVERY observation, including a retained token's refresh: another
        // action ID must not make a previously unique request ambiguous.
        let mut emitted = self
            .store
            .record_heads()
            .iter()
            .flat_map(|r| r["actions"].as_array().into_iter().flatten())
            .filter(|a| {
                a["capability"] == "intent.request"
                    && a["args"]["request"] == action["args"]["request"]
            });
        if emitted.next() != Some(action) || emitted.next().is_some() {
            return Err("original Work action differs from committed journal".into());
        }
        let remaining = action["args"]["deadline"]
            .as_u64()
            .and_then(|d| d.checked_sub(now.logical_us()))
            .filter(|r| *r > 0 && *r <= coglet_types::work_clock::MAX_LIFETIME_US);
        if remaining.is_none() {
            return Err("original Work deadline unavailable or expired".into());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../work_origin_tests.rs"]
mod tests;
