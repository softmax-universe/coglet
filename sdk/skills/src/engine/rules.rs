//! Pure dependency-graph and health-transition rules.

use super::{EngineError, Outcome};
use crate::docs::{
    DEGRADE_AFTER, DepGraph, MAX_DEP_DEPTH, QUARANTINE_AFTER, RECOVER_AFTER_SUCCESSES,
};
use crate::model::{HealthStatus, SkillStats};

/// Cycle + depth check on a fully projected graph (used by pack import).
pub(super) fn check_projected(graph: &DepGraph, root: &str) -> Result<(), EngineError> {
    fn walk(
        graph: &DepGraph,
        node: &str,
        depth: usize,
        stack: &mut Vec<String>,
    ) -> Result<(), EngineError> {
        if depth > MAX_DEP_DEPTH {
            return Err(EngineError::DepGraph(format!(
                "depth exceeds {MAX_DEP_DEPTH}"
            )));
        }
        for k in graph.0.get(node).into_iter().flatten() {
            if stack.contains(k) {
                return Err(EngineError::DepGraph(format!("cycle through `{k}`")));
            }
            stack.push(k.clone());
            walk(graph, k, depth + 1, stack)?;
            stack.pop();
        }
        Ok(())
    }
    walk(graph, root, 0, &mut vec![root.to_owned()])
}

/// Deterministic `Healthy -> Degraded -> Quarantined` transitions with staged recovery.
pub(super) fn next_health(
    before: HealthStatus,
    st: &SkillStats,
    outcome: &Outcome,
) -> HealthStatus {
    if outcome.aborted {
        return before;
    }
    if !outcome.success {
        return match before {
            HealthStatus::Quarantined => HealthStatus::Quarantined,
            _ if st.consecutive_failures >= QUARANTINE_AFTER => HealthStatus::Quarantined,
            _ if st.consecutive_failures >= DEGRADE_AFTER => HealthStatus::Degraded,
            other => other,
        };
    }
    // Success: every `RECOVER_AFTER_SUCCESSES` consecutive successes recover one level.
    if st.consecutive_successes == 0
        || !st
            .consecutive_successes
            .is_multiple_of(RECOVER_AFTER_SUCCESSES)
    {
        return before;
    }
    match before {
        HealthStatus::Quarantined => HealthStatus::Degraded,
        HealthStatus::Degraded | HealthStatus::Stale => HealthStatus::Healthy,
        HealthStatus::Healthy => HealthStatus::Healthy,
    }
}
