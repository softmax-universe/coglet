//! Level 3.2 — `ValueEvaluator`: blind whole-cohort `CompletedCohort` valuation (stripping worker prose),
//! `ProbeDelta` + `ParsimonyMetrics`, monotonic `+24h` (`86_400_000ms`) soak, and fixed-denominator revert clawback.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::actor::{
    Actor, ActorException, Alarm, AlarmKind, AlarmSeverity, Effects, Event, EventPayload,
    StepContext, TimerId, TimerRequest, Usage,
};
use crate::economics::CohortId;

pub type ArtifactRev = String;
pub const SOAK_DURATION_MS: u64 = 86_400_000;
const DAY_MS: u64 = 86_400_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProbeDelta {
    pub probe_id: String,
    pub baseline_score: f64,
    pub candidate_score: f64,
    pub weight: f64,
    pub passed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsimonyMetrics {
    pub net_loc_delta: i64,
    pub net_unit_delta: i64,
    pub added_files: u32,
    pub added_routes: u32,
    pub added_deps: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompletedCohort {
    pub cohort_id: CohortId,
    pub artifact_rev: ArtifactRev,
    pub diff_summary: String,
    pub worker_self_summary: Option<String>,
    pub probe_deltas: Vec<ProbeDelta>,
    pub parsimony: ParsimonyMetrics,
    pub proven_group_tokens: Option<u64>,
}

/// Blind view of `CompletedCohort` with `worker_self_summary` strictly withheld.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlindCohortInput {
    pub cohort_id: CohortId,
    pub artifact_rev: ArtifactRev,
    pub diff_summary: String,
    pub probe_deltas: Vec<ProbeDelta>,
    pub parsimony: ParsimonyMetrics,
}

impl CompletedCohort {
    pub fn to_blind_input(&self) -> BlindCohortInput {
        BlindCohortInput {
            cohort_id: self.cohort_id.clone(),
            artifact_rev: self.artifact_rev.clone(),
            diff_summary: self.diff_summary.clone(),
            probe_deltas: self.probe_deltas.clone(),
            parsimony: self.parsimony.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ValueAssessment {
    pub cohort_id: CohortId,
    pub probe_value: f64,
    pub blind_reference_score: f64,
    pub complexity_tax: f64,
    pub deletion_bonus: f64,
    pub initial_net_value: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CohortSoakState {
    Soaking { timer_id: TimerId, due_at_ms: u64 },
    Reverted { revert_rev: ArtifactRev },
    Settled,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum OutcomeAdjustment {
    PostDeliveryRevert {
        cohort_id: CohortId,
        revert_rev: ArtifactRev,
        recovery_usage: Option<Usage>,
    },
    HumanScoreOverride {
        cohort_id: CohortId,
        new_net_value: f64,
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RealizedValue {
    pub cohort_id: CohortId,
    pub credit_seq: u32,
    pub supersedes_seq: Option<u32>,
    pub state: CohortSoakState,
    pub realized_net_value: f64,
    pub original_proven_group_mtok: Option<f64>,
    pub realized_value_per_mtok: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ValueIn {
    Evaluate(CompletedCohort),
    Adjust(OutcomeAdjustment),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ValueOut {
    Assessed {
        assessment: ValueAssessment,
        soak_state: CohortSoakState,
    },
    Realized(RealizedValue),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvaluatorConfig {
    pub base_delivery_value: f64,
    pub revert_base_penalty: f64,
    pub recovery_cost_weight: f64,
    pub loc_tax_per_100: f64,
    pub unit_tax: f64,
    pub file_tax: f64,
    pub route_tax: f64,
    pub dep_tax: f64,
    pub deletion_bonus_per_unit: f64,
}

impl Default for EvaluatorConfig {
    fn default() -> Self {
        Self {
            base_delivery_value: 10.0,
            revert_base_penalty: 15.0,
            recovery_cost_weight: 5.0,
            loc_tax_per_100: 0.25,
            unit_tax: 0.15,
            file_tax: 0.30,
            route_tax: 0.50,
            dep_tax: 2.00,
            deletion_bonus_per_unit: 0.40,
        }
    }
}

#[derive(Clone, Debug)]
struct TrackedCohort {
    assessment: ValueAssessment,
    state: CohortSoakState,
    original_proven_group_mtok: Option<f64>,
    last_credit_seq: u32,
}

/// Independent blind result evaluator with monotonic `+24h` soak and fixed-denominator revert clawback.
#[derive(Clone, Debug, Default)]
pub struct ValueEvaluator {
    config: EvaluatorConfig,
    cohorts: BTreeMap<CohortId, TrackedCohort>,
    timer_to_cohort: BTreeMap<TimerId, CohortId>,
    realized_history: Vec<(u64, f64)>,
}

impl ValueEvaluator {
    pub fn new(config: EvaluatorConfig) -> Self {
        Self {
            config,
            cohorts: BTreeMap::new(),
            timer_to_cohort: BTreeMap::new(),
            realized_history: Vec::new(),
        }
    }

    pub fn soak_state(&self, cohort_id: &str) -> Option<&CohortSoakState> {
        self.cohorts.get(cohort_id).map(|c| &c.state)
    }

    pub fn assess_blind(&self, blind: &BlindCohortInput) -> ValueAssessment {
        let all_probes_green = blind.probe_deltas.iter().all(|p| p.passed);
        let probe_value: f64 = blind
            .probe_deltas
            .iter()
            .map(|p| {
                let delta = p.candidate_score - p.baseline_score;
                let pass_bonus = if p.passed { 1.0 } else { -2.0 };
                (delta + pass_bonus) * p.weight
            })
            .sum();

        let blind_reference_score = if all_probes_green {
            self.config.base_delivery_value
        } else {
            0.0
        };

        let pos_loc = (blind.parsimony.net_loc_delta.max(0) as f64) / 100.0;
        let pos_units = blind.parsimony.net_unit_delta.max(0) as f64;
        let complexity_tax = pos_loc * self.config.loc_tax_per_100
            + pos_units * self.config.unit_tax
            + f64::from(blind.parsimony.added_files) * self.config.file_tax
            + f64::from(blind.parsimony.added_routes) * self.config.route_tax
            + f64::from(blind.parsimony.added_deps) * self.config.dep_tax;

        let deletion_bonus = if all_probes_green && blind.parsimony.net_unit_delta < 0 {
            ((-blind.parsimony.net_unit_delta) as f64) * self.config.deletion_bonus_per_unit
        } else {
            0.0
        };

        let initial_net_value =
            blind_reference_score + probe_value + deletion_bonus - complexity_tax;

        ValueAssessment {
            cohort_id: blind.cohort_id.clone(),
            probe_value,
            blind_reference_score,
            complexity_tax,
            deletion_bonus,
            initial_net_value,
        }
    }

    fn emit_realized(
        tracked: &mut TrackedCohort,
        history: &mut Vec<(u64, f64)>,
        cohort_id: &str,
        net_value: f64,
        logical_time: u64,
        ctx: &StepContext,
        fx: &mut Effects<ValueOut>,
    ) {
        let prev = tracked.last_credit_seq;
        let next_seq = prev.saturating_add(1);
        tracked.last_credit_seq = next_seq;
        let val_per_mtok = tracked.original_proven_group_mtok.map(|m| net_value / m);

        if let Some(vpm) = val_per_mtok {
            history.push((logical_time, vpm));
            let cut_30d = logical_time.saturating_sub(30 * DAY_MS);
            let cut_7d = logical_time.saturating_sub(7 * DAY_MS);
            history.retain(|(t, _)| *t >= cut_30d);

            let baseline_pts: Vec<f64> = history
                .iter()
                .filter(|(t, _)| *t < cut_7d)
                .map(|(_, v)| *v)
                .collect();
            let recent_pts: Vec<f64> = history
                .iter()
                .filter(|(t, _)| *t >= cut_7d)
                .map(|(_, v)| *v)
                .collect();
            if baseline_pts.len() >= 2 && recent_pts.len() >= 2 {
                let mean_30d_prior = baseline_pts.iter().sum::<f64>() / (baseline_pts.len() as f64);
                let mean_7d = recent_pts.iter().sum::<f64>() / (recent_pts.len() as f64);
                if mean_30d_prior > 0.0 && mean_7d < mean_30d_prior * 0.75 {
                    fx.alarms.push(Alarm {
                        source: ctx.addr().clone(),
                        severity: AlarmSeverity::Warning,
                        kind: AlarmKind::ValuePerMtokRegression,
                        summary: format!(
                            "7d val/Mtok ({mean_7d:.2}) dropped >25% below baseline ({mean_30d_prior:.2})"
                        ),
                    });
                }
            }
        }

        fx.outputs.push(ValueOut::Realized(RealizedValue {
            cohort_id: cohort_id.to_owned(),
            credit_seq: next_seq,
            supersedes_seq: (prev > 0).then_some(prev),
            state: tracked.state.clone(),
            realized_net_value: net_value,
            original_proven_group_mtok: tracked.original_proven_group_mtok,
            realized_value_per_mtok: val_per_mtok,
        }));
    }
}

impl Actor for ValueEvaluator {
    type In = ValueIn;
    type Out = ValueOut;

    fn handle(
        &mut self,
        events: &[Event<EventPayload<Self::In>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<Self::Out>, ActorException> {
        let mut fx = Effects::new();
        for ev in events {
            match &ev.payload {
                EventPayload::Timer { timer_id, .. } => {
                    let Some(cohort_id) = self.timer_to_cohort.remove(timer_id) else {
                        continue;
                    };
                    let Some(tracked) = self.cohorts.get_mut(&cohort_id) else {
                        continue;
                    };
                    // Monotonic soak: if already `Reverted` or `Settled`, late `+24h` timer is a strict no-op!
                    if !matches!(tracked.state, CohortSoakState::Soaking { .. }) {
                        continue;
                    }
                    tracked.state = CohortSoakState::Settled;
                    let val = tracked.assessment.initial_net_value;
                    Self::emit_realized(
                        tracked,
                        &mut self.realized_history,
                        &cohort_id,
                        val,
                        ev.logical_time,
                        ctx,
                        &mut fx,
                    );
                }
                EventPayload::Msg(ValueIn::Evaluate(completed)) => {
                    // Strip worker self-summary prose before valuation.
                    let blind = completed.to_blind_input();
                    let assessment = self.assess_blind(&blind);
                    let timer_id = ctx.next_deterministic_id("soak24h");
                    let due_at_ms = ev.logical_time.saturating_add(SOAK_DURATION_MS);
                    let soak_state = CohortSoakState::Soaking {
                        timer_id: timer_id.clone(),
                        due_at_ms,
                    };
                    let orig_mtok = completed
                        .proven_group_tokens
                        .filter(|&t| t > 0)
                        .map(|t| (t as f64) / 1_000_000.0);

                    self.timer_to_cohort
                        .insert(timer_id.clone(), completed.cohort_id.clone());
                    self.cohorts.insert(
                        completed.cohort_id.clone(),
                        TrackedCohort {
                            assessment: assessment.clone(),
                            state: soak_state.clone(),
                            original_proven_group_mtok: orig_mtok,
                            last_credit_seq: 0,
                        },
                    );
                    fx.timers.push(TimerRequest {
                        timer_id,
                        deliver_at_ms: due_at_ms,
                    });
                    fx.outputs.push(ValueOut::Assessed {
                        assessment,
                        soak_state,
                    });
                }
                EventPayload::Msg(ValueIn::Adjust(adj)) => match adj {
                    OutcomeAdjustment::PostDeliveryRevert {
                        cohort_id,
                        revert_rev,
                        recovery_usage,
                    } => {
                        let Some(tracked) = self.cohorts.get_mut(cohort_id) else {
                            continue;
                        };
                        if matches!(tracked.state, CohortSoakState::Reverted { .. }) {
                            continue;
                        }
                        tracked.state = CohortSoakState::Reverted {
                            revert_rev: revert_rev.clone(),
                        };
                        let recovery_mtok = recovery_usage
                            .as_ref()
                            .map(|u| (u.total_tokens() as f64) / 1_000_000.0)
                            .unwrap_or(0.0);
                        let clawback = -self.config.revert_base_penalty
                            - (self.config.recovery_cost_weight * recovery_mtok);
                        Self::emit_realized(
                            tracked,
                            &mut self.realized_history,
                            cohort_id,
                            clawback,
                            ev.logical_time,
                            ctx,
                            &mut fx,
                        );
                    }
                    OutcomeAdjustment::HumanScoreOverride {
                        cohort_id,
                        new_net_value,
                        ..
                    } => {
                        let Some(tracked) = self.cohorts.get_mut(cohort_id) else {
                            continue;
                        };
                        Self::emit_realized(
                            tracked,
                            &mut self.realized_history,
                            cohort_id,
                            *new_net_value,
                            ev.logical_time,
                            ctx,
                            &mut fx,
                        );
                    }
                },
                _ => {}
            }
        }
        Ok(fx)
    }
}
