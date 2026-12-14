//! Silent-collapse canary and deterministic rollback gate for unattended
//! promotion, composed over [`ManageAdmit`] without touching the patch wire.
//!
//! The owner supplies a frozen [`CanaryFixture`]; the candidate judge never
//! edits it. Promotion is allowed only when deleting the passing signal from
//! every calibration case measurably moves the judge (`sigma(v) >= sigma_min`),
//! the judge is not constant, and every golden rejection stays rejected.
//! Rollback of a failed probation restores the retained g=0 snapshot and is
//! structurally judge-free: no judge, generator or LLM is reachable from it.
use crate::manage_admit::{AdmitError, Calibration, ManageAdmit};

/// One calibration case: evidence whose presence should make the judge accept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanaryCase {
    pub passing_evidence: Vec<String>,
}

/// Frozen thresholds and fixtures. Scores are integer permille (0..=1000).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanaryFixture {
    passing: Vec<CanaryCase>,
    golden_rejections: Vec<Vec<String>>,
    accept_at: u32,
    sigma_min: u32,
}

/// Why the canary refused to certify the judge. Every variant fails closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanaryAlarm {
    /// No passing cases or no golden rejections: nothing to measure against.
    EmptyFixture,
    /// A passing case carries no evidence, so there is no signal to delete.
    EmptyEvidence { case: usize },
    /// A passing case is not accepted with its evidence present.
    RejectsPassing { case: usize },
    /// A golden rejection was accepted (NUCR != 0).
    AcceptsGolden { case: usize },
    /// Every score was identical (e.g. a judge stuck at 250): silent collapse.
    ZeroVariance,
    /// The judge still accepts a case after its passing evidence is deleted.
    AcceptsDeleted { case: usize },
    /// Deleting the evidence moved the judge by less than `sigma_min`.
    BelowSigmaMin { case: usize, sigma: i64 },
}

/// Canary outcome with the measured sensitivity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanaryReport {
    /// min over cases of score(evidence) - score(evidence deleted), permille.
    pub sigma: i64,
    pub judge_calls: u32,
    pub alarm: Option<CanaryAlarm>,
}
impl CanaryReport {
    pub fn healthy(&self) -> bool {
        self.alarm.is_none()
    }
}

impl CanaryFixture {
    pub fn new(
        passing: Vec<CanaryCase>,
        golden_rejections: Vec<Vec<String>>,
        accept_at: u32,
        sigma_min: u32,
    ) -> Self {
        Self {
            passing,
            golden_rejections,
            accept_at,
            sigma_min,
        }
    }

    /// Run the delete-the-signal probe. Alarms are reported, never raised as
    /// panics, and the first alarm in fixture order wins deterministically.
    pub fn probe(&self, mut judge: impl FnMut(&[String]) -> u32) -> CanaryReport {
        let mut calls = 0u32;
        let mut score = |evidence: &[String]| {
            calls = calls.saturating_add(1);
            judge(evidence)
        };
        let mut sigma = i64::MAX;
        let mut worst = 0;
        let mut alarm = None;
        let mut seen: Vec<u32> = Vec::new();
        if self.passing.is_empty() || self.golden_rejections.is_empty() {
            alarm = Some(CanaryAlarm::EmptyFixture);
        }
        if alarm.is_none() {
            for (case, c) in self.passing.iter().enumerate() {
                if c.passing_evidence.is_empty() {
                    alarm = Some(CanaryAlarm::EmptyEvidence { case });
                    break;
                }
                let with = score(&c.passing_evidence);
                let without = score(&[]);
                seen.push(with);
                seen.push(without);
                if with < self.accept_at {
                    alarm = Some(CanaryAlarm::RejectsPassing { case });
                    break;
                }
                if without >= self.accept_at {
                    alarm = Some(CanaryAlarm::AcceptsDeleted { case });
                    break;
                }
                let delta = i64::from(with) - i64::from(without);
                if delta < sigma {
                    sigma = delta;
                    worst = case;
                }
            }
        }
        if alarm.is_none() {
            for (case, evidence) in self.golden_rejections.iter().enumerate() {
                let s = score(evidence);
                seen.push(s);
                if s >= self.accept_at {
                    alarm = Some(CanaryAlarm::AcceptsGolden { case });
                    break;
                }
            }
        }
        if alarm.is_none() && seen.windows(2).all(|w| w[0] == w[1]) {
            alarm = Some(CanaryAlarm::ZeroVariance);
        }
        if alarm.is_none() && sigma < i64::from(self.sigma_min) {
            let case = worst;
            alarm = Some(CanaryAlarm::BelowSigmaMin { case, sigma });
        }
        CanaryReport {
            sigma: if sigma == i64::MAX { 0 } else { sigma },
            judge_calls: calls,
            alarm,
        }
    }

    /// Boolean calibration for `ManageAdmit::finish_probation`'s own check.
    fn calibration(&self) -> Calibration {
        Calibration::new(
            self.passing
                .iter()
                .map(|c| c.passing_evidence.clone())
                .collect(),
            self.golden_rejections.clone(),
        )
    }
}

/// Final disposition of a probation under unattended promotion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Disposition {
    Promoted { sigma: i64 },
    RolledBack(RollbackReceipt),
}

/// Evidence that rollback was deterministic and judge-free.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackReceipt {
    pub from_revision: String,
    pub restored_revision: String,
    /// Always zero: rollback has no judge, generator or LLM parameter.
    pub llm_calls: u32,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum GateError {
    #[error("silent-collapse canary alarm: {0:?}")]
    Alarm(CanaryAlarm),
    #[error(transparent)]
    Admit(#[from] AdmitError),
}

/// Restore the immutable g=0 snapshot of a failed probation. No judge is
/// accepted, so zero LLM calls is a property of the signature, not a promise.
pub fn rollback_to_g0(state: &mut ManageAdmit) -> Result<RollbackReceipt, AdmitError> {
    let restored = state
        .retained_g0()
        .ok_or(AdmitError::Probation)?
        .revision()
        .to_string();
    let from_revision = state.live().revision().to_string();
    let empty = Calibration::new(vec![], vec![]);
    state.finish_probation(false, &empty, |_| {
        unreachable!("rollback never consults a judge")
    })?;
    Ok(RollbackReceipt {
        from_revision,
        restored_revision: restored,
        llm_calls: 0,
    })
}

/// Unattended probation exit. A failed probation rolls back to g=0 without the
/// canary or judge; a passing one promotes only if the canary is healthy, and
/// otherwise leaves probation (and the retained g=0 snapshot) untouched.
pub fn finish_unattended(
    state: &mut ManageAdmit,
    probation_passed: bool,
    fixture: &CanaryFixture,
    mut judge: impl FnMut(&[String]) -> u32,
) -> Result<Disposition, GateError> {
    if state.retained_g0().is_none() {
        return Err(AdmitError::Probation.into());
    }
    if !probation_passed {
        return Ok(Disposition::RolledBack(rollback_to_g0(state)?));
    }
    let report = fixture.probe(&mut judge);
    if let Some(alarm) = report.alarm {
        return Err(GateError::Alarm(alarm));
    }
    let accept_at = fixture.accept_at;
    state.finish_probation(true, &fixture.calibration(), |e| judge(e) >= accept_at)?;
    Ok(Disposition::Promoted {
        sigma: report.sigma,
    })
}
