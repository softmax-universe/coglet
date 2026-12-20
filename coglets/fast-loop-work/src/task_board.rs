//! Live-state task board policy, independent of the mission receipt ledger.
use super::one;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A world requirement, not a receipt counter or a remembered task status.
/// Paths are JSON pointers into the caller's current, authenticated observation.
/// Missing fields and values of the wrong type never satisfy a requirement.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Requirement {
    Equals { path: String, value: Value },
    AtLeast { path: String, value: u64 },
}
impl Requirement {
    pub fn holds(&self, live_state: &Value) -> bool {
        match self {
            Self::Equals { path, value } => live_state.pointer(path) == Some(value),
            Self::AtLeast { path, value } => live_state
                .pointer(path)
                .and_then(Value::as_u64)
                .is_some_and(|n| n >= *value),
        }
    }
}

/// A repeatable skill whose postcondition is checked from the world on every tick.
/// Skill success alone does not complete a step; a previously met step can reopen.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BoardStep {
    pub id: String,
    pub skill: String,
    #[serde(default = "one")]
    pub version: u64,
    pub requirement: Requirement,
}

/// Level-triggered guards have priority in declaration order, even during a skill.
/// The caller must stop/pause its current skill when this guard is selected. A
/// guard remains active until its condition clears; no cooldown can mask danger.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TickGuard {
    pub id: String,
    pub when: Requirement,
}

/// Pure live-state policy for a tick-driven body controller. This is deliberately
/// separate from Mission's receipt/lease ledger: it grants no body authority and
/// never replays an uncertain physical effect. Call `tick` before each body tick
/// (including while a skill runs), with a fresh authenticated observation; use
/// the existing Fast Loop pause/cancel and receipt fences to enact its decision.
/// There is no completion cursor to restore after an interrupt or restart.
#[derive(Clone, Default, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TaskBoard {
    pub steps: Vec<BoardStep>,
    #[serde(default)]
    pub guards: Vec<TickGuard>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardDecision<'a> {
    Interrupt(&'a TickGuard),
    Run(&'a BoardStep),
    Complete,
}

#[derive(Debug, PartialEq, Eq)]
pub struct BoardTick<'a> {
    /// One entry per declared step, re-evaluated even on an interrupted tick.
    pub met: Vec<bool>,
    pub decision: BoardDecision<'a>,
}
impl TaskBoard {
    pub fn tick(&self, live_state: &Value) -> BoardTick<'_> {
        let met: Vec<_> = self
            .steps
            .iter()
            .map(|step| step.requirement.holds(live_state))
            .collect();
        let decision = if let Some(guard) = self
            .guards
            .iter()
            .find(|guard| guard.when.holds(live_state))
        {
            BoardDecision::Interrupt(guard)
        } else if let Some(index) = met.iter().position(|met| !met) {
            BoardDecision::Run(&self.steps[index])
        } else {
            BoardDecision::Complete
        };
        BoardTick { met, decision }
    }
}
