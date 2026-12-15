//! Capability-gap classification for live routing failures.
use super::SURPRISE_LIMIT;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    OutOfReach,
    Occupied,
    MissingMaterials,
    MissingOp,
    MissingSkill,
    PolicySurprise,
    Other,
}
pub fn capability_gap(reason: Failure, count: u64) -> bool {
    matches!(reason, Failure::MissingOp | Failure::MissingSkill)
        || reason == Failure::PolicySurprise && count >= SURPRISE_LIMIT
}
