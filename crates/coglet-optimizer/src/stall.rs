//! Zero-model checks over committed summaries. Counts are per goal; recurrence
//! counts use the newest MAX_WINDOW steps (not necessarily consecutive). A zero
//! threshold disables that check. First matching reason wins in enum order.
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const MAX_GOALS: usize = 12;
pub const MAX_WINDOW: usize = 256;
pub const MAX_COUNTER: u32 = 100_000;
pub const MAX_COOLDOWN: u32 = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepSeen {
    pub situation_hash: u64,
    pub action_hash: u64,
    pub verified: bool,
    pub progress: bool,
    /// Host-assigned stable goal identity; not free-form trace text.
    pub goal_id: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Newest {
    pub k: u32,
    pub n: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StallThresholds {
    pub same_situation: u32,
    pub same_action_in_same_situation: u32,
    pub not_verified_in_a_row: u32,
    pub not_verified_of_newest: Option<Newest>,
    pub steps_without_progress: u32,
}
impl Default for StallThresholds {
    fn default() -> Self {
        Self {
            same_situation: 5,
            same_action_in_same_situation: 3,
            not_verified_in_a_row: 5,
            not_verified_of_newest: Some(Newest { k: 20, n: 40 }),
            steps_without_progress: 100,
        }
    }
}
impl StallThresholds {
    pub fn validate(&self) -> Result<(), String> {
        if self.same_situation > MAX_WINDOW as u32
            || self.same_action_in_same_situation > MAX_WINDOW as u32
            || self.not_verified_in_a_row > MAX_COUNTER
            || self.steps_without_progress > MAX_COUNTER
        {
            return Err("threshold exceeds bounded counter/window".into());
        }
        if let Some(Newest { k, n }) = self.not_verified_of_newest
            && (k == 0 || n == 0 || k > n || n > MAX_WINDOW as u32)
        {
            return Err("newest requires 1 <= k <= n <= MAX_WINDOW".into());
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StallReason {
    SameSituation,
    SameActionInSameSituation,
    NotVerifiedInARow,
    NotVerifiedOfNewest,
    StepsWithoutProgress,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stall {
    goal_id: u64,
    reason: StallReason,
    count: u32,
}
impl Stall {
    pub fn goal_id(&self) -> u64 {
        self.goal_id
    }
    pub fn reason(&self) -> StallReason {
        self.reason
    }
    pub fn count(&self) -> u32 {
        self.count
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Goal {
    id: u64,
    history: VecDeque<StepSeen>,
    unverified: u32,
    without_progress: u32,
    cooldown: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DetectorState {
    thresholds: StallThresholds,
    goals: VecDeque<Goal>,
}
/// LRU order is serialized explicitly: front is evicted, every observation
/// moves its goal to the back. Cooldown is measured in that goal's steps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "DetectorState", into = "DetectorState")]
pub struct StallDetector {
    state: DetectorState,
}
impl From<StallDetector> for DetectorState {
    fn from(d: StallDetector) -> Self {
        d.state
    }
}
impl TryFrom<DetectorState> for StallDetector {
    type Error = String;
    fn try_from(state: DetectorState) -> Result<Self, String> {
        state.thresholds.validate()?;
        if state.goals.len() > MAX_GOALS {
            return Err("too many goals".into());
        }
        let mut ids = std::collections::BTreeSet::new();
        for g in &state.goals {
            if !ids.insert(g.id)
                || g.history.len() > MAX_WINDOW
                || g.history.iter().any(|s| s.goal_id != g.id)
                || g.unverified > MAX_COUNTER
                || g.without_progress > MAX_COUNTER
                || g.cooldown > MAX_COOLDOWN
            {
                return Err("invalid goal state".into());
            }
        }
        Ok(Self { state })
    }
}
impl StallDetector {
    pub fn new(thresholds: StallThresholds) -> Result<Self, String> {
        thresholds.validate()?;
        Ok(Self {
            state: DetectorState {
                thresholds,
                goals: VecDeque::new(),
            },
        })
    }
    /// Threshold updates preserve evidence; invalid changes do not mutate state.
    pub fn set_thresholds(&mut self, thresholds: StallThresholds) -> Result<(), String> {
        thresholds.validate()?;
        self.state.thresholds = thresholds;
        Ok(())
    }
    pub fn goal_ids(&self) -> Vec<u64> {
        self.state.goals.iter().map(|g| g.id).collect()
    }
    pub fn cooldown(&mut self, goal_id: u64, steps: u32) {
        if let Some(g) = self.state.goals.iter_mut().find(|g| g.id == goal_id) {
            g.cooldown = steps.clamp(20, MAX_COOLDOWN);
        }
    }
    pub fn observe(&mut self, step: StepSeen) -> Option<Stall> {
        let mut g = match self.state.goals.iter().position(|g| g.id == step.goal_id) {
            Some(i) => self.state.goals.remove(i).expect("position exists"),
            None => {
                if self.state.goals.len() == MAX_GOALS {
                    self.state.goals.pop_front();
                }
                Goal {
                    id: step.goal_id,
                    history: VecDeque::new(),
                    unverified: 0,
                    without_progress: 0,
                    cooldown: 0,
                }
            }
        };
        g.unverified = if step.verified {
            0
        } else {
            (g.unverified + 1).min(MAX_COUNTER)
        };
        g.without_progress = if step.progress {
            0
        } else {
            (g.without_progress + 1).min(MAX_COUNTER)
        };
        if g.history.len() == MAX_WINDOW {
            g.history.pop_front();
        }
        g.history.push_back(step);
        let t = self.state.thresholds;
        let same = g
            .history
            .iter()
            .filter(|s| s.situation_hash == step.situation_hash)
            .count() as u32;
        let pair = g
            .history
            .iter()
            .filter(|s| {
                s.situation_hash == step.situation_hash && s.action_hash == step.action_hash
            })
            .count() as u32;
        let newest = t.not_verified_of_newest.map_or(0, |v| {
            g.history
                .iter()
                .rev()
                .take(v.n as usize)
                .filter(|s| !s.verified)
                .count() as u32
        });
        let checks = [
            (StallReason::SameSituation, same, t.same_situation),
            (
                StallReason::SameActionInSameSituation,
                pair,
                t.same_action_in_same_situation,
            ),
            (
                StallReason::NotVerifiedInARow,
                g.unverified,
                t.not_verified_in_a_row,
            ),
            (
                StallReason::NotVerifiedOfNewest,
                newest,
                t.not_verified_of_newest.map_or(0, |v| v.k),
            ),
            (
                StallReason::StepsWithoutProgress,
                g.without_progress,
                t.steps_without_progress,
            ),
        ];
        let stall = if g.cooldown > 0 {
            g.cooldown -= 1;
            None
        } else {
            checks
                .into_iter()
                .find(|(_, count, line)| *line > 0 && count >= line)
                .map(|(reason, count, _)| Stall {
                    goal_id: step.goal_id,
                    reason,
                    count,
                })
        };
        // Evidence is not erased by an alarm: the scanner must explicitly request
        // cooldown or change thresholds; persistent stalls remain observable.
        self.state.goals.push_back(g);
        stall
    }
}
