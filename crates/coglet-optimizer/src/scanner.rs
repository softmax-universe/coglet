//! Scanner inputs require a detector-produced stall and obey a cap on the
//! *serialized JSON*, including escaping/metadata. Only verdicts, never patches.
use crate::stall::{MAX_COOLDOWN, Stall, StallReason, StallThresholds, StepSeen};
use serde::{Deserialize, Serialize};

pub const MAX_SLICE_STEPS: usize = 60;
pub const MAX_SLICE_BYTES: usize = 32 * 1024;
pub const MAX_BRIEF_BYTES: usize = 4096;
pub const MAX_VERDICT_BYTES: usize = 8192;
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TraceStep {
    pub step: StepSeen,
    pub detail: String,
}
/// Not Deserialize: persisted/untrusted trace must re-enter through `new` so
/// callers cannot bypass its hard limits. Input order is newest-first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Slice {
    stall: Stall,
    steps: Vec<TraceStep>,
}
impl Slice {
    pub fn new(stall: Stall, steps: impl IntoIterator<Item = TraceStep>) -> Self {
        let mut slice = Self {
            stall,
            steps: Vec::new(),
        };
        // take bounds iterator consumption too, even for an infinite trace.
        for trace in steps.into_iter().take(MAX_SLICE_STEPS) {
            if trace.detail.len() > MAX_SLICE_BYTES {
                break;
            }
            slice.steps.push(trace);
            if serde_json::to_vec(&slice)
                .expect("serializable slice")
                .len()
                > MAX_SLICE_BYTES
            {
                slice.steps.pop();
                break;
            }
        }
        slice
    }
    pub fn steps(&self) -> &[TraceStep] {
        &self.steps
    }
    pub fn stall(&self) -> &Stall {
        &self.stall
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum ScannerVerdict {
    Nothing,
    ChangePolicy(String),
    ChangeThresholds(StallThresholds),
    Cooldown(u32),
    Escalate(String),
}
pub trait Scanner {
    fn scan(&mut self, slice: &Slice) -> ScannerVerdict;
}
/// Conservative baseline: recurring situations/actions ask Factory to inspect
/// policy; verification failures escalate; a no-progress window backs off.
pub struct RuleScanner;
impl Scanner for RuleScanner {
    fn scan(&mut self, slice: &Slice) -> ScannerVerdict {
        match slice.stall.reason() {
            StallReason::SameSituation | StallReason::SameActionInSameSituation => {
                ScannerVerdict::ChangePolicy(format!(
                    "Inspect repeated situation/action for goal {}",
                    slice.stall.goal_id()
                ))
            }
            StallReason::NotVerifiedInARow | StallReason::NotVerifiedOfNewest => {
                ScannerVerdict::Escalate(format!(
                    "Unverified actions for goal {}",
                    slice.stall.goal_id()
                ))
            }
            StallReason::StepsWithoutProgress => ScannerVerdict::Cooldown(20),
        }
    }
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RawVerdict {
    Nothing {},
    ChangePolicy { brief: String },
    ChangeThresholds { thresholds: StallThresholds },
    Cooldown { steps: u32 },
    Escalate { reason: String },
}
pub(crate) fn bounded_text(text: &str) -> Result<(), String> {
    if text.trim().is_empty() || text.len() > MAX_BRIEF_BYTES {
        Err("text must be nonempty and at most MAX_BRIEF_BYTES".into())
    } else {
        Ok(())
    }
}
/// Strict JSON only: no markdown, trailing text, unknown/duplicate fields,
/// non-integers, oversized text or invalid threshold windows. Cooldown alone is
/// normalized rather than rejected, and is always within [20, MAX_COOLDOWN].
pub fn parse_verdict(json: &str) -> Result<ScannerVerdict, String> {
    if json.len() > MAX_VERDICT_BYTES {
        return Err("verdict too large".into());
    }
    let raw: RawVerdict = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(match raw {
        RawVerdict::Nothing {} => ScannerVerdict::Nothing,
        RawVerdict::ChangePolicy { brief } => {
            bounded_text(&brief)?;
            ScannerVerdict::ChangePolicy(brief)
        }
        RawVerdict::ChangeThresholds { thresholds } => {
            thresholds.validate()?;
            if thresholds.same_situation == 0
                && thresholds.same_action_in_same_situation == 0
                && thresholds.not_verified_in_a_row == 0
                && thresholds.not_verified_of_newest.is_none()
                && thresholds.steps_without_progress == 0
            {
                return Err("scanner cannot disable all stall checks".into());
            }
            ScannerVerdict::ChangeThresholds(thresholds)
        }
        RawVerdict::Cooldown { steps } => ScannerVerdict::Cooldown(steps.clamp(20, MAX_COOLDOWN)),
        RawVerdict::Escalate { reason } => {
            bounded_text(&reason)?;
            ScannerVerdict::Escalate(reason)
        }
    })
}
