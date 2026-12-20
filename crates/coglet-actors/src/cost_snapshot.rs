//! `CostSnapshot` `0`-hop pure forecasting types and `.repopt/archive/pop-quiz-{NNN}.jsonl` rotation.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::economics::{ForecastId, POP_QUIZ_SHARD_MAX_RECORDS, SubjectId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum WorkClass {
    Product,
    SelfHeal,
    Simplify,
    Replenish,
    Guardrail,
    Ceremony,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CostStratumKey {
    pub subsystem: String,
    pub work_class: WorkClass,
    pub slice_bucket: u8,
    pub cache_tier: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StratumQuantiles {
    pub sample_size: u32,
    pub tokens_p50: u64,
    pub tokens_p90: u64,
    pub cost_usd_p50: f64,
    pub cost_usd_p90: f64,
    pub active_minutes_p50: f64,
    pub active_minutes_p90: f64,
    pub median_cache_hit_ratio: f32,
    pub mean_value_per_mtok: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColdStartPrior {
    pub prior_id: String,
    pub tokens_p50: u64,
    pub tokens_p90: u64,
    pub cost_usd_p50: f64,
    pub cost_usd_p90: f64,
    pub active_minutes_p50: f64,
    pub active_minutes_p90: f64,
    pub expected_cache_hit_ratio: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostSubject {
    pub subject_id: SubjectId,
    pub subsystem: String,
    pub work_class: WorkClass,
    pub estimated_slices: u32,
    pub warm_prefix_cache: bool,
    pub is_ceremony_exempt: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ForecastBasis {
    EmpiricalQuantile { sample_size: u32 },
    ColdStartPrior { prior_id: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BudgetVerdict {
    AutoApproveEligible,
    EscalateOfferBrief,
    DeferCeremonyCap,
    RejectRunawayCap,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CostForecast {
    pub forecast_id: ForecastId,
    pub subject_id: SubjectId,
    pub tokens_p50: u64,
    pub tokens_p90: u64,
    pub expected_cache_hit_ratio: f32,
    pub cost_usd_p50: f64,
    pub cost_usd_p90: f64,
    pub active_minutes_p50: f64,
    pub active_minutes_p90: f64,
    pub predicted_value_per_mtok: Option<f64>,
    pub basis: ForecastBasis,
    pub verdict: BudgetVerdict,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CostSnapshot {
    pub snapshot_epoch: u64,
    pub strata: BTreeMap<CostStratumKey, StratumQuantiles>,
    pub priors: BTreeMap<WorkClass, ColdStartPrior>,
    pub rolling_24h_ceremony_share: f64,
    pub auto_approve_max_p90_usd: f64,
    pub runaway_cost_cap_usd: f64,
    pub ceremony_max_24h_share: f64,
}

impl Default for CostSnapshot {
    fn default() -> Self {
        let priors = [
            (WorkClass::Product, 0.85, 2.40, 95_000, 260_000),
            (WorkClass::SelfHeal, 0.60, 1.80, 70_000, 190_000),
            (WorkClass::Simplify, 0.50, 1.40, 60_000, 150_000),
            (WorkClass::Replenish, 0.35, 0.95, 45_000, 110_000),
            (WorkClass::Guardrail, 0.40, 1.10, 50_000, 125_000),
            (WorkClass::Ceremony, 0.30, 0.80, 40_000, 95_000),
        ]
        .into_iter()
        .map(|(wc, p50, p90, t50, t90)| {
            (
                wc,
                ColdStartPrior {
                    prior_id: format!("prior:{wc:?}:v1"),
                    tokens_p50: t50,
                    tokens_p90: t90,
                    cost_usd_p50: p50,
                    cost_usd_p90: p90,
                    active_minutes_p50: 4.0,
                    active_minutes_p90: 11.0,
                    expected_cache_hit_ratio: 0.72,
                },
            )
        })
        .collect();
        Self {
            snapshot_epoch: 0,
            strata: BTreeMap::new(),
            priors,
            rolling_24h_ceremony_share: 0.0,
            auto_approve_max_p90_usd: 5.0,
            runaway_cost_cap_usd: 50.0,
            ceremony_max_24h_share: 0.15,
        }
    }
}

impl CostSnapshot {
    pub fn slice_bucket(slices: u32) -> u8 {
        match slices {
            0..=1 => 1,
            2..=3 => 2,
            _ => 3,
        }
    }

    pub fn quote(&self, subject: &CostSubject) -> CostForecast {
        let key = CostStratumKey {
            subsystem: subject.subsystem.clone(),
            work_class: subject.work_class,
            slice_bucket: Self::slice_bucket(subject.estimated_slices),
            cache_tier: u8::from(subject.warm_prefix_cache),
        };
        let slices = u64::from(subject.estimated_slices.max(1));
        let scale = slices as f64;
        let (tok50, tok90, usd50, usd90, min50, min90, cache_ratio, val_mtok, basis) =
            if let Some(q) = self.strata.get(&key).filter(|q| q.sample_size >= 3) {
                (
                    q.tokens_p50,
                    q.tokens_p90,
                    q.cost_usd_p50,
                    q.cost_usd_p90,
                    q.active_minutes_p50,
                    q.active_minutes_p90,
                    q.median_cache_hit_ratio,
                    q.mean_value_per_mtok,
                    ForecastBasis::EmpiricalQuantile {
                        sample_size: q.sample_size,
                    },
                )
            } else {
                let p = self
                    .priors
                    .get(&subject.work_class)
                    .cloned()
                    .unwrap_or(ColdStartPrior {
                        prior_id: "prior:fallback:v1".into(),
                        tokens_p50: 80_000,
                        tokens_p90: 200_000,
                        cost_usd_p50: 0.80,
                        cost_usd_p90: 2.20,
                        active_minutes_p50: 4.0,
                        active_minutes_p90: 10.0,
                        expected_cache_hit_ratio: 0.65,
                    });
                let mult = if subject.warm_prefix_cache { 1.0 } else { 1.45 };
                let hit = if subject.warm_prefix_cache {
                    p.expected_cache_hit_ratio
                } else {
                    0.20
                };
                (
                    p.tokens_p50.saturating_mul(slices),
                    p.tokens_p90.saturating_mul(slices),
                    p.cost_usd_p50 * scale * mult,
                    p.cost_usd_p90 * scale * mult,
                    p.active_minutes_p50 * scale,
                    p.active_minutes_p90 * scale,
                    hit,
                    None,
                    ForecastBasis::ColdStartPrior {
                        prior_id: p.prior_id,
                    },
                )
            };

        let is_ceremony = matches!(
            subject.work_class,
            WorkClass::Replenish | WorkClass::Ceremony
        );
        let verdict = if usd90 > self.runaway_cost_cap_usd {
            BudgetVerdict::RejectRunawayCap
        } else if is_ceremony
            && !subject.is_ceremony_exempt
            && self.rolling_24h_ceremony_share >= self.ceremony_max_24h_share
        {
            BudgetVerdict::DeferCeremonyCap
        } else if usd90 > self.auto_approve_max_p90_usd {
            BudgetVerdict::EscalateOfferBrief
        } else {
            BudgetVerdict::AutoApproveEligible
        };

        CostForecast {
            forecast_id: format!("fc:{}:{}", self.snapshot_epoch, subject.subject_id),
            subject_id: subject.subject_id.clone(),
            tokens_p50: tok50,
            tokens_p90: tok90,
            expected_cache_hit_ratio: cache_ratio,
            cost_usd_p50: usd50,
            cost_usd_p90: usd90,
            active_minutes_p50: min50,
            active_minutes_p90: min90,
            predicted_value_per_mtok: val_mtok,
            basis,
            verdict,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopQuizShardEntry {
    pub file: String,
    pub records: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopQuizArchiveIndex {
    pub schema_version: u32,
    pub shard_max_records: usize,
    pub shards: Vec<PopQuizShardEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopQuizRotationPlan {
    pub retained_active_rows: Vec<String>,
    pub shards: BTreeMap<String, Vec<String>>,
    pub index: PopQuizArchiveIndex,
}

pub fn plan_pop_quiz_archive_rotation(
    active_rows: &[String],
    keep_active: usize,
    existing_shards: &BTreeMap<String, Vec<String>>,
) -> PopQuizRotationPlan {
    let mut shards = existing_shards.clone();
    let non_empty: Vec<String> = active_rows
        .iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let (to_archive, retained_active_rows) = if non_empty.len() > keep_active {
        let split = non_empty.len() - keep_active;
        (&non_empty[..split], non_empty[split..].to_vec())
    } else {
        (&[][..], non_empty)
    };
    let mut next_num: usize = shards
        .keys()
        .filter_map(|n| {
            n.strip_prefix("pop-quiz-")?
                .strip_suffix(".jsonl")?
                .parse()
                .ok()
        })
        .max()
        .unwrap_or(1);

    for row in to_archive {
        loop {
            let bucket = shards
                .entry(format!("pop-quiz-{next_num:03}.jsonl"))
                .or_default();
            if bucket.len() < POP_QUIZ_SHARD_MAX_RECORDS {
                bucket.push(row.clone());
                break;
            }
            next_num += 1;
        }
    }
    let index = PopQuizArchiveIndex {
        schema_version: 1,
        shard_max_records: POP_QUIZ_SHARD_MAX_RECORDS,
        shards: shards
            .iter()
            .map(|(file, rows)| PopQuizShardEntry {
                file: file.clone(),
                records: rows.len(),
            })
            .collect(),
    };
    PopQuizRotationPlan {
        retained_active_rows,
        shards,
        index,
    }
}
