//! Metacognitive self-watch (`doing_and_why`). On a host-chosen cadence an
//! external judge (usually a cheap model) classifies whether recent behaviour
//! serves the active goal. This module never trusts that claim alone: plain-code
//! progress counters over the newest `WINDOW` steps override an optimistic
//! `Serves`. Three consecutive `DoesNotServe` verdicts escalate to a wider review
//! (`look_wider`) over up to `WIDER_WINDOW` steps, whose strictly parsed `Remedy`
//! is a *request* only. A turn goes through the `Orchestrator`, a rollback becomes
//! a host `RollbackRequest`, and set-aside rule IDs become an Optimizer-sealed
//! `SetAsideStatements` envelope. Nothing here installs or edits policy.
//!
//! Cadence is counted in observed steps, which keeps replays deterministic.
//! Wall-clock cadences (e.g. 20 s) belong to the host scheduler.
use crate::orchestrator::{Asker, Request, Urgency};
use crate::scanner::bounded_text;
use crate::stall::StepSeen;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, VecDeque};

pub const WINDOW: usize = 60;
pub const WIDER_WINDOW: usize = 240;
pub const STRIKES: u32 = 3;
pub const MAX_SET_ASIDE: usize = 4;
pub const MAX_RULE_ID_BYTES: usize = 128;
pub const MAX_CADENCE: u32 = 10_000;
pub const MAX_REVIEW_BYTES: usize = 8192;
/// Prefix for goal-qualified look-wider dedupe keys.
pub const LOOK_WIDER_ABOUT: &str = "metacognition:look_wider";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Serving {
    Serves,
    DoesNotServe,
    CannotTell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchConfig {
    /// Observed steps between checks, `1..=MAX_CADENCE`.
    pub cadence_steps: u32,
    /// A claimed `Serves` stands only with at least this many progress steps in
    /// the newest `WINDOW`, `1..=WINDOW`.
    pub min_progress: u32,
}
impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            cadence_steps: 20,
            min_progress: 1,
        }
    }
}
impl WatchConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.cadence_steps == 0 || self.cadence_steps > MAX_CADENCE {
            return Err("cadence_steps must be in 1..=MAX_CADENCE".into());
        }
        if self.min_progress == 0 || self.min_progress as usize > WINDOW {
            return Err("min_progress must be in 1..=WINDOW".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WatchState {
    config: WatchConfig,
    history: VecDeque<StepSeen>,
    since_check: u32,
    strikes: u32,
}

/// Serializable, validated self-watch state. History is oldest-first, bounded
/// to `WIDER_WINDOW`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "WatchState", into = "WatchState")]
pub struct SelfWatch {
    state: WatchState,
}
impl From<SelfWatch> for WatchState {
    fn from(w: SelfWatch) -> Self {
        w.state
    }
}
impl TryFrom<WatchState> for SelfWatch {
    type Error = String;
    fn try_from(state: WatchState) -> Result<Self, String> {
        state.config.validate()?;
        if state.history.len() > WIDER_WINDOW
            || state.since_check > MAX_CADENCE
            || state.strikes >= STRIKES
            // Without evidence there is no goal to own either counter. Older
            // snapshots could retain empty-window strikes; reject rather than
            // attributing those failures to the first goal observed on restore.
            || (state.history.is_empty() && (state.strikes != 0 || state.since_check != 0))
            || state
                .history
                .front()
                .is_some_and(|first| state.history.iter().any(|s| s.goal_id != first.goal_id))
        {
            return Err("invalid self-watch state".into());
        }
        Ok(Self { state })
    }
}

/// Outcome of `SelfWatch::judge`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Judgement {
    pub claimed: Serving,
    /// Verdict after the plain-code cross-check.
    pub verdict: Serving,
    pub progress_in_window: u32,
    pub window_len: u32,
    /// Consecutive `DoesNotServe` count after this judgement (0 after escalation).
    pub strikes: u32,
    pub look_wider: Option<LookWider>,
}
impl Judgement {
    pub fn overridden(&self) -> bool {
        self.claimed != self.verdict
    }
}

/// Evidence for a wider slow-model review: the newest steps (oldest-first, at
/// most `WIDER_WINDOW`). Producing it does not schedule anything.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LookWider {
    goal_id: u64,
    steps: Vec<StepSeen>,
}
impl LookWider {
    pub fn steps(&self) -> &[StepSeen] {
        &self.steps
    }
    /// Urgent Orchestrator request. The host supplies the ceiling estimate; the
    /// Orchestrator still applies dedupe and spend caps.
    pub fn request(&self, brief: String, estimated_cost: u64) -> Request {
        Request {
            asker: Asker::Metacognition,
            urgency: Urgency::StalledNow,
            about: format!("{LOOK_WIDER_ABOUT}:goal:{}", self.goal_id),
            brief,
            estimated_cost,
        }
    }
}

impl SelfWatch {
    pub fn new(config: WatchConfig) -> Result<Self, String> {
        config.validate()?;
        Ok(Self {
            state: WatchState {
                config,
                history: VecDeque::new(),
                since_check: 0,
                strikes: 0,
            },
        })
    }
    pub fn config(&self) -> WatchConfig {
        self.state.config
    }
    pub fn strikes(&self) -> u32 {
        self.state.strikes
    }
    /// Record one committed step. Returns true when a check is due. Due stays
    /// true until `judge` runs, so skipped checks are never lost.
    pub fn observe(&mut self, step: StepSeen) -> bool {
        // A goal switch starts a new evidence/strike/cadence scope. Never use
        // another goal's progress (or failures) to certify this one.
        if self
            .state
            .history
            .back()
            .is_some_and(|last| last.goal_id != step.goal_id)
        {
            self.state.history.clear();
            self.state.since_check = 0;
            self.state.strikes = 0;
        }
        if self.state.history.len() == WIDER_WINDOW {
            self.state.history.pop_front();
        }
        self.state.history.push_back(step);
        self.state.since_check = (self.state.since_check + 1).min(MAX_CADENCE);
        self.due()
    }
    pub fn due(&self) -> bool {
        self.state.since_check >= self.state.config.cadence_steps
    }
    /// The newest `WINDOW` steps, oldest-first: the slice a judge should see.
    pub fn window(&self) -> Vec<StepSeen> {
        let skip = self.state.history.len().saturating_sub(WINDOW);
        self.state.history.iter().skip(skip).copied().collect()
    }
    /// Apply a claimed verdict. Plain-code counters only ever make it more
    /// pessimistic. An empty window can't support `Serves`, so the verdict becomes
    /// `CannotTell`. Too little progress turns `Serves` into `DoesNotServe`.
    /// `CannotTell` neither adds a strike nor resets the count. `Serves` resets it.
    pub fn judge(&mut self, claimed: Serving) -> Judgement {
        let window = self.window();
        let progress = window.iter().filter(|s| s.progress).count() as u32;
        let verdict = match claimed {
            _ if window.is_empty() => Serving::CannotTell,
            Serving::Serves if progress < self.state.config.min_progress => Serving::DoesNotServe,
            other => other,
        };
        self.state.since_check = 0;
        match verdict {
            Serving::Serves => self.state.strikes = 0,
            Serving::DoesNotServe => self.state.strikes += 1,
            Serving::CannotTell => {}
        }
        let look_wider = (self.state.strikes >= STRIKES).then(|| {
            self.state.strikes = 0;
            LookWider {
                goal_id: self
                    .state
                    .history
                    .back()
                    .expect("nonempty judged scope")
                    .goal_id,
                steps: self.state.history.iter().copied().collect(),
            }
        });
        Judgement {
            claimed,
            verdict,
            progress_in_window: progress,
            window_len: window.len() as u32,
            strikes: self.state.strikes,
            look_wider,
        }
    }
}

/// What a wider review may ask for. None of these is authority by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Remedy {
    /// Nothing to change.
    Nothing,
    /// A Factory/Optimizer turn; use `remedy_request` to schedule it.
    Turn(String),
    /// Ask the host to reinstall `PolicyState.previous`.
    Rollback(String),
    /// Ask for 1..=MAX_SET_ASIDE distinct rules to be set aside immediately.
    SetAside {
        rule_ids: Vec<String>,
        reason: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RawRemedy {
    Nothing {},
    Turn {
        brief: String,
    },
    Rollback {
        reason: String,
    },
    SetAside {
        rule_ids: Vec<String>,
        reason: String,
    },
}

/// Strict JSON only. It rejects unknown or duplicate fields, oversized input,
/// empty or oversized text, and more than `MAX_SET_ASIDE` (or repeated) rule IDs.
pub fn parse_remedy(json: &str) -> Result<Remedy, String> {
    if json.len() > MAX_REVIEW_BYTES {
        return Err("review too large".into());
    }
    let raw: RawRemedy = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(match raw {
        RawRemedy::Nothing {} => Remedy::Nothing,
        RawRemedy::Turn { brief } => {
            bounded_text(&brief)?;
            Remedy::Turn(brief)
        }
        RawRemedy::Rollback { reason } => {
            bounded_text(&reason)?;
            Remedy::Rollback(reason)
        }
        RawRemedy::SetAside { rule_ids, reason } => {
            bounded_text(&reason)?;
            if rule_ids.is_empty() || rule_ids.len() > MAX_SET_ASIDE {
                return Err("set_aside must name 1..=MAX_SET_ASIDE rules".into());
            }
            let mut seen = BTreeSet::new();
            for id in &rule_ids {
                if id.trim().is_empty()
                    || id.len() > MAX_RULE_ID_BYTES
                    || id.chars().any(char::is_control)
                    || !seen.insert(id.as_str())
                {
                    return Err("rule ids must be distinct, nonempty and bounded".into());
                }
            }
            Remedy::SetAside { rule_ids, reason }
        }
    })
}

/// Deferred Orchestrator request for a `Remedy::Turn`. Other remedies are not
/// scheduler work and return `None`.
pub fn remedy_request(remedy: &Remedy, goal_id: u64, estimated_cost: u64) -> Option<Request> {
    match remedy {
        Remedy::Turn(brief) => Some(Request {
            asker: Asker::Metacognition,
            urgency: Urgency::Deferred,
            about: format!("metacognition:remedy_turn:goal:{goal_id}"),
            brief: brief.clone(),
            estimated_cost,
        }),
        _ => None,
    }
}
