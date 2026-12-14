//! Zero-model counts over committed step summaries, isolated per goal.
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const MAX_GOALS: usize = 12;
pub const MAX_HISTORY: usize = 10_000;
pub const NEWEST: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepSeen {
    pub situation_hash: u64,
    pub action_hash: u64,
    pub verified: bool,
    pub progress: bool,
    pub goal_id: u64,
}

/// Zero disables a line. Repetition counts cover the newest MAX_HISTORY
/// steps since progress or a stall; no counter can require an unbounded log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StallThresholds {
    pub same_situation: u32,
    pub same_action_in_same_situation: u32,
    pub not_verified_in_a_row: u32,
    pub not_verified_of_newest: u32,
    pub steps_without_progress: u32,
}
impl Default for StallThresholds {
    fn default() -> Self {
        Self {
            same_situation: 5,
            same_action_in_same_situation: 3,
            not_verified_in_a_row: 5,
            not_verified_of_newest: 20,
            steps_without_progress: 100,
        }
    }
}
impl StallThresholds {
    pub fn valid(&self) -> bool {
        let lines = [
            self.same_situation,
            self.same_action_in_same_situation,
            self.not_verified_in_a_row,
            self.steps_without_progress,
        ];
        lines.iter().all(|&n| n != 1 && n <= MAX_HISTORY as u32)
            && self.not_verified_of_newest != 1
            && self.not_verified_of_newest <= NEWEST as u32
            && (lines.iter().any(|&n| n > 0) || self.not_verified_of_newest > 0)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StallKind {
    SameSituation,
    SameActionInSameSituation,
    NotVerifiedInARow,
    NotVerifiedOfNewest,
    StepsWithoutProgress,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stall {
    pub kind: StallKind,
    pub count: u32,
    pub step: u64,
    pub goal_id: u64,
}
#[derive(Debug, Default)]
struct Goal {
    id: u64,
    history: VecDeque<StepSeen>,
    unverified: u32,
    without_progress: u32,
}
impl Goal {
    fn reset(&mut self) {
        self.history.clear();
        self.unverified = 0;
        self.without_progress = 0;
    }
}
#[derive(Debug)]
pub struct StallDetector {
    thresholds: StallThresholds,
    goals: VecDeque<Goal>,
    steps: u64,
}
impl StallDetector {
    pub fn new(thresholds: StallThresholds) -> Result<Self, &'static str> {
        if !thresholds.valid() {
            return Err("invalid stall thresholds");
        }
        Ok(Self {
            thresholds,
            goals: VecDeque::new(),
            steps: 0,
        })
    }
    pub fn thresholds(&self) -> StallThresholds {
        self.thresholds
    }
    /// Changing policy/thresholds explicitly starts fresh counts, not progress.
    pub fn set_thresholds(&mut self, thresholds: StallThresholds) -> Result<(), &'static str> {
        if !thresholds.valid() {
            return Err("invalid stall thresholds");
        }
        self.thresholds = thresholds;
        self.goals.clear();
        Ok(())
    }
    pub fn tracked_goals(&self) -> usize {
        self.goals.len()
    }
    /// Deterministic LRU eviction at twelve goals; a newly seen/evicted goal
    /// starts fresh. At most one trigger is returned per step, then counts reset.
    pub fn observe(&mut self, step: StepSeen) -> Option<Stall> {
        self.steps = self.steps.saturating_add(1);
        let mut goal = self
            .goals
            .iter()
            .position(|g| g.id == step.goal_id)
            .and_then(|at| self.goals.remove(at))
            .unwrap_or_else(|| Goal {
                id: step.goal_id,
                ..Goal::default()
            });
        if step.progress {
            goal.reset();
        }
        goal.without_progress = if step.progress {
            0
        } else {
            goal.without_progress.saturating_add(1)
        };
        goal.unverified = if step.verified {
            0
        } else {
            goal.unverified.saturating_add(1)
        };
        if goal.history.len() == MAX_HISTORY {
            goal.history.pop_front();
        }
        goal.history.push_back(step);
        let situation = goal
            .history
            .iter()
            .filter(|s| s.situation_hash == step.situation_hash)
            .count() as u32;
        let pair = goal
            .history
            .iter()
            .filter(|s| {
                s.situation_hash == step.situation_hash && s.action_hash == step.action_hash
            })
            .count() as u32;
        let newest = goal
            .history
            .iter()
            .rev()
            .take(NEWEST)
            .filter(|s| !s.verified)
            .count() as u32;
        let t = self.thresholds;
        let crossed = [
            (
                StallKind::SameActionInSameSituation,
                pair,
                t.same_action_in_same_situation,
            ),
            (StallKind::SameSituation, situation, t.same_situation),
            (
                StallKind::NotVerifiedInARow,
                goal.unverified,
                t.not_verified_in_a_row,
            ),
            (
                StallKind::NotVerifiedOfNewest,
                newest,
                t.not_verified_of_newest,
            ),
            (
                StallKind::StepsWithoutProgress,
                goal.without_progress,
                t.steps_without_progress,
            ),
        ]
        .into_iter()
        .find(|(_, count, line)| *line > 0 && count >= line);
        if crossed.is_some() {
            goal.reset();
        }
        self.goals.push_back(goal);
        if self.goals.len() > MAX_GOALS {
            self.goals.pop_front();
        }
        crossed.map(|(kind, count, _)| Stall {
            kind,
            count,
            step: self.steps,
            goal_id: step.goal_id,
        })
    }
}
impl Default for StallDetector {
    fn default() -> Self {
        Self::new(StallThresholds::default()).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn off() -> StallThresholds {
        StallThresholds {
            same_situation: 0,
            same_action_in_same_situation: 0,
            not_verified_in_a_row: 0,
            not_verified_of_newest: 0,
            steps_without_progress: 0,
        }
    }
    fn step(n: u64) -> StepSeen {
        StepSeen {
            situation_hash: n,
            action_hash: n,
            verified: true,
            progress: false,
            goal_id: 1,
        }
    }
    #[test]
    fn every_trigger_and_reset() {
        for (kind, t) in [
            (
                StallKind::SameSituation,
                StallThresholds {
                    same_situation: 3,
                    ..off()
                },
            ),
            (
                StallKind::SameActionInSameSituation,
                StallThresholds {
                    same_action_in_same_situation: 3,
                    ..off()
                },
            ),
            (
                StallKind::NotVerifiedInARow,
                StallThresholds {
                    not_verified_in_a_row: 3,
                    ..off()
                },
            ),
            (
                StallKind::NotVerifiedOfNewest,
                StallThresholds {
                    not_verified_of_newest: 3,
                    ..off()
                },
            ),
            (
                StallKind::StepsWithoutProgress,
                StallThresholds {
                    steps_without_progress: 3,
                    ..off()
                },
            ),
        ] {
            let mut d = StallDetector::new(t).unwrap();
            for cycle in 0..2 {
                for n in 0..3 {
                    let s = StepSeen {
                        situation_hash: 7,
                        action_hash: if kind == StallKind::SameSituation {
                            n
                        } else {
                            1
                        },
                        verified: false,
                        ..step(n)
                    };
                    let got = d.observe(s);
                    if n < 2 {
                        assert_eq!(got, None);
                    } else {
                        assert_eq!(
                            got,
                            Some(Stall {
                                kind,
                                count: 3,
                                step: cycle * 3 + 3,
                                goal_id: 1
                            })
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn progress_verification_and_goals_are_independent() {
        let mut d = StallDetector::new(StallThresholds {
            steps_without_progress: 3,
            ..off()
        })
        .unwrap();
        d.observe(step(1));
        d.observe(step(2));
        assert_eq!(
            d.observe(StepSeen {
                progress: true,
                ..step(3)
            }),
            None
        );
        d.observe(step(4));
        d.observe(StepSeen {
            goal_id: 2,
            ..step(5)
        });
        assert_eq!(d.observe(step(6)), None);
        assert!(d.observe(step(7)).is_some());
        let mut d = StallDetector::new(StallThresholds {
            not_verified_in_a_row: 2,
            ..off()
        })
        .unwrap();
        d.observe(StepSeen {
            verified: false,
            ..step(1)
        });
        d.observe(step(2));
        assert_eq!(
            d.observe(StepSeen {
                verified: false,
                ..step(3)
            }),
            None
        );
    }
    #[test]
    fn sliding_surprises_need_not_be_consecutive_and_expire() {
        let mut d = StallDetector::new(StallThresholds {
            not_verified_of_newest: 3,
            ..off()
        })
        .unwrap();
        for n in 0..4 {
            assert_eq!(
                d.observe(StepSeen {
                    verified: n % 2 != 0,
                    ..step(n)
                }),
                None
            );
        }
        assert_eq!(
            d.observe(StepSeen {
                verified: false,
                ..step(4)
            })
            .unwrap()
            .kind,
            StallKind::NotVerifiedOfNewest
        );
        d.observe(StepSeen {
            verified: false,
            ..step(5)
        });
        for n in 6..50 {
            assert_eq!(d.observe(step(n)), None);
        }
        assert_eq!(
            d.observe(StepSeen {
                verified: false,
                ..step(50)
            }),
            None
        );
    }
    #[test]
    fn bounded_lru_and_history_and_validation() {
        assert!(StallDetector::new(off()).is_err());
        assert!(
            StallDetector::new(StallThresholds {
                same_situation: 1,
                ..off()
            })
            .is_err()
        );
        let mut d = StallDetector::new(StallThresholds {
            same_situation: MAX_HISTORY as u32,
            ..off()
        })
        .unwrap();
        for n in 0..MAX_HISTORY as u64 + 10 {
            d.observe(step(n));
        }
        assert_eq!(d.goals[0].history.len(), MAX_HISTORY);
        for n in 2..20 {
            d.observe(StepSeen {
                goal_id: n,
                ..step(n)
            });
        }
        assert_eq!(d.tracked_goals(), MAX_GOALS);
        assert!(!d.goals.iter().any(|g| g.id == 1));
    }
}
