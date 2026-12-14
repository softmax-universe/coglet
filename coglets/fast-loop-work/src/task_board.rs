//! Read-only live predicates for the mission board. No completion cursor is
//! trusted for declarative tasks; physical in-flight actions still require the
//! existing verified/not-entered/cancellation handshake.
use super::{Task, TaskState};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "predicate", rename_all = "snake_case", deny_unknown_fields)]
pub enum Requirement {
    Equals { pointer: String, value: Value },
    AtLeast { pointer: String, value: u64 },
}
impl Requirement {
    pub fn valid(&self) -> bool {
        let pointer = match self {
            Self::Equals { pointer, .. } | Self::AtLeast { pointer, .. } => pointer,
        };
        pointer.len() <= 256 && (pointer.is_empty() || pointer.starts_with('/'))
    }
    pub fn satisfied(&self, live: &Value) -> bool {
        match self {
            Self::Equals { pointer, value } => live.pointer(pointer) == Some(value),
            Self::AtLeast { pointer, value } => live
                .pointer(pointer)
                .and_then(Value::as_u64)
                .is_some_and(|n| n >= *value),
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TickGuard {
    /// When true, interrupt before another task can enter. Guards are data,
    /// never callbacks or code supplied by a planner.
    pub when: Requirement,
}

pub fn interrupted(tasks: &[Task], live: Option<&Value>) -> bool {
    live.is_some_and(|live| {
        tasks
            .iter()
            .filter(|t| t.state != TaskState::Cancelled)
            .flat_map(|t| &t.guards)
            .any(|g| g.when.satisfied(live))
    })
}
/// Return true when no new task may enter. Unknown state waits for observation.
/// A running task is never marked complete or re-entered from a predicate alone.
pub fn refresh(tasks: &mut [Task], live: Option<&Value>) -> bool {
    let guarded = tasks.iter().any(|t| !t.guards.is_empty());
    if interrupted(tasks, live) || (guarded && live.is_none()) {
        return true;
    }
    let mut waiting = false;
    for task in tasks {
        if task.state == TaskState::Cancelled {
            continue;
        }
        if let Some(requirement) = &task.requirement {
            if let Some(live) = live {
                if task.state != TaskState::Running {
                    task.state = if requirement.satisfied(live) {
                        TaskState::Done
                    } else {
                        TaskState::Pending
                    };
                }
            } else {
                waiting = true;
            }
        }
    }
    waiting
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rechecks_done_after_interrupt_and_never_reenters_running_work() {
        let mut tasks: Vec<Task> = serde_json::from_value(json!([{"id":"a","skill":"collect",
            "requirement":{"predicate":"at_least","pointer":"/stock","value":5},
            "guards":[{"when":{"predicate":"equals","pointer":"/danger","value":true}}]}]))
        .unwrap();
        assert!(!refresh(
            &mut tasks,
            Some(&json!({"stock":5,"danger":false}))
        ));
        assert_eq!(tasks[0].state, TaskState::Done);
        assert!(refresh(&mut tasks, Some(&json!({"stock":0,"danger":true}))));
        assert!(refresh(&mut tasks, None));
        assert!(!refresh(
            &mut tasks,
            Some(&json!({"stock":0,"danger":false}))
        ));
        assert_eq!(tasks[0].state, TaskState::Pending);
        tasks[0].state = TaskState::Running;
        refresh(&mut tasks, Some(&json!({"stock":5,"danger":false})));
        assert_eq!(tasks[0].state, TaskState::Running);
    }
}
