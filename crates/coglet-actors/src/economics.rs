//! Level 3.1 — `EconomicsLedger`: `0`-hop `CostSnapshot::quote()`, `ProvenComplete` calibration gate
//! (`IncompleteUnknown != $0.00`), two-horizon lineage join, and sequential `<= 500`-record pop-quiz archiver.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::actor::{
    Actor, ActorException, Alarm, AlarmKind, AlarmSeverity, CodeTreeHash, CogletId, Effects, Event,
    EventPayload, LineageCtx, StepContext, Usage,
};
pub use crate::cost_snapshot::{
    BudgetVerdict, ColdStartPrior, CostForecast, CostSnapshot, CostStratumKey, CostSubject,
    ForecastBasis, PopQuizArchiveIndex, PopQuizRotationPlan, PopQuizShardEntry, StratumQuantiles,
    WorkClass, plan_pop_quiz_archive_rotation,
};
use crate::evaluator::{
    CompletedCohort, OutcomeAdjustment, ParsimonyMetrics, ProbeDelta, RealizedValue,
};
use crate::memory::{MemoryWrite, RecordScope};

pub type CohortId = String;
pub type SubjectId = String;
pub type ForecastId = String;
pub const POP_QUIZ_SHARD_MAX_RECORDS: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum CohortTag {
    Lkg(u64),
    Canary(u64),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CohortCreditRecord {
    pub cohort_id: CohortId,
    pub credit_seq: u32,
    pub supersedes_seq: Option<u32>,
    pub variant_tag: CohortTag,
    pub member_revisions: BTreeMap<CogletId, CodeTreeHash>,
    pub member_tokens: BTreeMap<CogletId, u64>,
    pub total_group_tokens: u64,
    pub realized_net_value: f64,
    pub group_value_per_mtok: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalibrationDelta {
    pub stratum: CostStratumKey,
    pub predicted_p90_usd: f64,
    pub actual_usd: f64,
    pub drift_ratio: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuardrailProposal {
    pub proposal_id: String,
    pub signature: String,
    pub summary: String,
    pub quiz_row_json: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum EconIn {
    Boot,
    MeteredSpend {
        cohort_id: CohortId,
        member_id: CogletId,
        code_rev: CodeTreeHash,
        stratum: CostStratumKey,
        predicted_p90_usd: Option<f64>,
        usage: Usage,
    },
    OperatorFeedback {
        cohort_id: Option<CohortId>,
        job_id: Option<String>,
        signature: Option<String>,
        tactical_directive: Option<String>,
        score_override: Option<f64>,
        reason: String,
    },
    VerificationBounce {
        cohort_id: CohortId,
        job_id: Option<String>,
        signature: String,
        summary: String,
    },
    CohortDelivered {
        cohort_id: CohortId,
        variant_tag: CohortTag,
        artifact_rev: String,
        diff_summary: String,
        worker_self_summary: Option<String>,
        probe_deltas: Vec<ProbeDelta>,
        parsimony: ParsimonyMetrics,
    },
    OutcomeReverted {
        cohort_id: CohortId,
        revert_rev: String,
        signature: Option<String>,
        recovery_usage: Option<Usage>,
    },
    RealizedValue(RealizedValue),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum EconOut {
    SnapshotPublished(CostSnapshot),
    Calibration(CalibrationDelta),
    TacticalSteer { job_id: String, directive: String },
    EvaluateCohort(CompletedCohort),
    ToValueEvaluator(OutcomeAdjustment),
    OptimizerCredit(CohortCreditRecord),
    MemoryLesson(MemoryWrite),
    GraduateToGuardrail(GuardrailProposal),
}

#[derive(Clone, Debug)]
struct CohortLineage {
    variant_tag: CohortTag,
    member_revisions: BTreeMap<CogletId, CodeTreeHash>,
    member_tokens: BTreeMap<CogletId, u64>,
    usage: Usage,
    has_any_receipt: bool,
    stratum: Option<CostStratumKey>,
    predicted_p90_usd: Option<f64>,
}

impl Default for CohortLineage {
    fn default() -> Self {
        Self {
            variant_tag: CohortTag::Lkg(0),
            member_revisions: BTreeMap::new(),
            member_tokens: BTreeMap::new(),
            usage: Usage::zero_proven(),
            has_any_receipt: false,
            stratum: None,
            predicted_p90_usd: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct EconomicsLedger {
    snapshot: CostSnapshot,
    samples: BTreeMap<CostStratumKey, Vec<(u64, f64, f64, f32)>>,
    cohorts: BTreeMap<CohortId, CohortLineage>,
    miss_signatures: BTreeMap<String, u32>,
}

impl EconomicsLedger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> &CostSnapshot {
        &self.snapshot
    }

    fn q_f64(sorted: &[f64], q: f64) -> f64 {
        sorted[((((sorted.len() - 1) as f64) * q).round() as usize).min(sorted.len() - 1)]
    }

    fn q_u64(sorted: &[u64], q: f64) -> u64 {
        sorted[((((sorted.len() - 1) as f64) * q).round() as usize).min(sorted.len() - 1)]
    }

    fn record_miss(&mut self, sig: &str, summary: &str, step: u64, outputs: &mut Vec<EconOut>) {
        let count = self.miss_signatures.entry(sig.to_owned()).or_insert(0);
        *count = count.saturating_add(1);
        let safe_tag: String = sig
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .take(32)
            .collect();
        outputs.push(EconOut::MemoryLesson(MemoryWrite {
            lineage: LineageCtx::default(),
            record: format!("lesson:{safe_tag}:{step}"),
            text: format!("recurring miss ({count}x) [{sig}]: {summary}"),
            tags: vec!["econ_lesson".into(), safe_tag],
            supersedes: None,
            scope: RecordScope::EphemeralRunNote { ttl_steps: 64 },
        }));
        if *count >= 2 {
            outputs.push(EconOut::GraduateToGuardrail(GuardrailProposal {
                proposal_id: format!("guardrail:{sig}:{count}"),
                signature: sig.to_owned(),
                summary: summary.to_owned(),
                quiz_row_json: serde_json::json!({
                    "id": format!("guardrail-{count}"),
                    "held_out_anchor": false,
                    "lesson": summary,
                    "signature": sig,
                }),
            }));
        }
    }

    fn calibrate_proven_delivery(
        &mut self,
        stratum: CostStratumKey,
        predicted_p90: Option<f64>,
        usage: &Usage,
        ctx: &StepContext,
        fx: &mut Effects<EconOut>,
    ) {
        let actual_usd = (usage.micro_usd.unwrap_or(0) as f64) / 1_000_000.0;
        if let Some(pred) = predicted_p90.filter(|p| *p > 0.0 && actual_usd > *p * 1.20) {
            let drift_ratio = actual_usd / pred;
            fx.alarms.push(Alarm {
                source: ctx.addr().clone(),
                severity: AlarmSeverity::Warning,
                kind: AlarmKind::CostUnderestimationDrift,
                summary: format!("actual ${actual_usd:.2} > p90 ${pred:.2} ({drift_ratio:.2}x)"),
            });
            fx.outputs.push(EconOut::Calibration(CalibrationDelta {
                stratum: stratum.clone(),
                predicted_p90_usd: pred,
                actual_usd,
                drift_ratio,
            }));
        }
        let list = self.samples.entry(stratum.clone()).or_default();
        list.push((
            usage.total_tokens(),
            actual_usd,
            (usage.active_work_ms as f64) / 60_000.0,
            usage.cache_hit_ratio(),
        ));
        let mut toks: Vec<u64> = list.iter().map(|s| s.0).collect();
        let mut usds: Vec<f64> = list.iter().map(|s| s.1).collect();
        let mut mins: Vec<f64> = list.iter().map(|s| s.2).collect();
        let mut hits: Vec<f64> = list.iter().map(|s| f64::from(s.3)).collect();
        toks.sort_unstable();
        usds.sort_by(f64::total_cmp);
        mins.sort_by(f64::total_cmp);
        hits.sort_by(f64::total_cmp);
        self.snapshot.strata.insert(
            stratum,
            StratumQuantiles {
                sample_size: list.len() as u32,
                tokens_p50: Self::q_u64(&toks, 0.50),
                tokens_p90: Self::q_u64(&toks, 0.90),
                cost_usd_p50: Self::q_f64(&usds, 0.50),
                cost_usd_p90: Self::q_f64(&usds, 0.90),
                active_minutes_p50: Self::q_f64(&mins, 0.50),
                active_minutes_p90: Self::q_f64(&mins, 0.90),
                median_cache_hit_ratio: Self::q_f64(&hits, 0.50) as f32,
                mean_value_per_mtok: None,
            },
        );
        self.snapshot.snapshot_epoch = self.snapshot.snapshot_epoch.saturating_add(1);
        fx.outputs
            .push(EconOut::SnapshotPublished(self.snapshot.clone()));
    }
}

impl Actor for EconomicsLedger {
    type In = EconIn;
    type Out = EconOut;

    fn handle(
        &mut self,
        events: &[Event<EventPayload<Self::In>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<Self::Out>, ActorException> {
        let mut fx = Effects::new();
        for ev in events {
            let EventPayload::Msg(msg) = &ev.payload else {
                continue;
            };
            match msg {
                EconIn::Boot => fx
                    .outputs
                    .push(EconOut::SnapshotPublished(self.snapshot.clone())),
                EconIn::MeteredSpend {
                    cohort_id,
                    member_id,
                    code_rev,
                    stratum,
                    predicted_p90_usd,
                    usage,
                } => {
                    let e = self.cohorts.entry(cohort_id.clone()).or_default();
                    e.has_any_receipt = true;
                    e.member_revisions
                        .insert(member_id.clone(), code_rev.clone());
                    *e.member_tokens.entry(member_id.clone()).or_insert(0) += usage.total_tokens();
                    e.usage.accumulate(usage);
                    e.stratum = Some(stratum.clone());
                    if predicted_p90_usd.is_some() {
                        e.predicted_p90_usd = *predicted_p90_usd;
                    }
                }
                EconIn::OperatorFeedback {
                    cohort_id,
                    job_id,
                    signature,
                    tactical_directive,
                    score_override,
                    reason,
                } => {
                    if let (Some(jid), Some(dir)) = (job_id, tactical_directive) {
                        fx.outputs.push(EconOut::TacticalSteer {
                            job_id: jid.clone(),
                            directive: dir.clone(),
                        });
                    }
                    if let (Some(cid), Some(val)) = (cohort_id, score_override) {
                        fx.outputs.push(EconOut::ToValueEvaluator(
                            OutcomeAdjustment::HumanScoreOverride {
                                cohort_id: cid.clone(),
                                new_net_value: *val,
                                reason: reason.clone(),
                            },
                        ));
                    }
                    if let Some(sig) = signature {
                        self.record_miss(sig, reason, ctx.step(), &mut fx.outputs);
                    }
                }
                EconIn::VerificationBounce {
                    job_id,
                    signature,
                    summary,
                    ..
                } => {
                    if let Some(jid) = job_id {
                        fx.outputs.push(EconOut::TacticalSteer {
                            job_id: jid.clone(),
                            directive: format!("fix verification bounce [{signature}]: {summary}"),
                        });
                    }
                    self.record_miss(signature, summary, ctx.step(), &mut fx.outputs);
                }
                EconIn::CohortDelivered {
                    cohort_id,
                    variant_tag,
                    artifact_rev,
                    diff_summary,
                    worker_self_summary,
                    probe_deltas,
                    parsimony,
                } => {
                    let (proven_complete, usage_clone, stratum_opt, pred_p90) = {
                        let e = self.cohorts.entry(cohort_id.clone()).or_default();
                        e.variant_tag = variant_tag.clone();
                        let ok = e.has_any_receipt
                            && e.usage.provenance.is_proven_complete()
                            && e.usage.micro_usd.is_some();
                        (ok, e.usage.clone(), e.stratum.clone(), e.predicted_p90_usd)
                    };
                    if proven_complete {
                        if let Some(stratum) = stratum_opt {
                            self.calibrate_proven_delivery(
                                stratum,
                                pred_p90,
                                &usage_clone,
                                ctx,
                                &mut fx,
                            );
                        }
                    }
                    let proven_group_tokens = (proven_complete && usage_clone.total_tokens() > 0)
                        .then(|| usage_clone.total_tokens());
                    fx.outputs.push(EconOut::EvaluateCohort(CompletedCohort {
                        cohort_id: cohort_id.clone(),
                        artifact_rev: artifact_rev.clone(),
                        diff_summary: diff_summary.clone(),
                        worker_self_summary: worker_self_summary.clone(),
                        probe_deltas: probe_deltas.clone(),
                        parsimony: parsimony.clone(),
                        proven_group_tokens,
                    }));
                }
                EconIn::OutcomeReverted {
                    cohort_id,
                    revert_rev,
                    signature,
                    recovery_usage,
                } => {
                    fx.outputs.push(EconOut::ToValueEvaluator(
                        OutcomeAdjustment::PostDeliveryRevert {
                            cohort_id: cohort_id.clone(),
                            revert_rev: revert_rev.clone(),
                            recovery_usage: recovery_usage.clone(),
                        },
                    ));
                    if let Some(sig) = signature {
                        self.record_miss(sig, "post-delivery revert", ctx.step(), &mut fx.outputs);
                    }
                }
                EconIn::RealizedValue(rv) => {
                    let e = self.cohorts.entry(rv.cohort_id.clone()).or_default();
                    fx.outputs
                        .push(EconOut::OptimizerCredit(CohortCreditRecord {
                            cohort_id: rv.cohort_id.clone(),
                            credit_seq: rv.credit_seq,
                            supersedes_seq: rv.supersedes_seq,
                            variant_tag: e.variant_tag.clone(),
                            member_revisions: e.member_revisions.clone(),
                            member_tokens: e.member_tokens.clone(),
                            total_group_tokens: e.usage.total_tokens(),
                            realized_net_value: rv.realized_net_value,
                            group_value_per_mtok: rv.realized_value_per_mtok,
                        }));
                }
            }
        }
        Ok(fx)
    }
}
