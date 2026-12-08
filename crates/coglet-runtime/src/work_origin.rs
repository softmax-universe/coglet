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

    /// Resolve only an exact action actually emitted by this native instance.
    /// A journal or retained anchor alone cannot recreate live origin custody.
    /// Used under the original source's runtime lock and monotonic watch.
    pub(crate) fn original_work_action(
        &self,
        action: &Value,
        now: &RuntimeClockObservation,
    ) -> Result<()> {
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
        // Initial setup actions are not emissions. Never backfill an old record
        // from whatever instance happens to answer a new clock query.
        let mut emitted = self
            .store
            .records()
            .iter()
            .flat_map(|r| r["actions"].as_array().into_iter().flatten())
            .filter(|a| a["id"] == action["id"]);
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
#[path = "work_origin_tests.rs"]
mod tests;
