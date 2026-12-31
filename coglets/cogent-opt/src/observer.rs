//! Pure 3-axis telemetry aggregator (success, latency, simplification).
use crate::state::{MetricPoint, TurnRecord};
use std::collections::{BTreeMap, VecDeque};

/// Coverage uses the receiver's logical clock, never wall-clock time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Coverage {
    #[default]
    Missing,
    Stale,
    Available,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditDigest {
    pub coverage: Coverage,
    pub turns: u32,
    pub succeeded: u32,
    pub cancelled: u32,
    pub success_pct: u8,
    pub p50_ms: u64,
    pub p95_ms: u64,
    pub p50_prep_ms: u64,
    pub cogent_late: u32,
    pub slow_minecraft_turns: u32,
    pub punct_only_turns: u32,
    pub bloated_prompt_turns: u32,
    pub high_round_turns: u32,
    pub unavailable_replies: u32,
    pub tool_error_counts: BTreeMap<(String, String, String), u32>,
}

impl AuditDigest {
    pub fn fresh(obs: &VecDeque<TurnRecord>, now: u64) -> Self {
        let fresh = obs
            .iter()
            .filter(|r| r.at_us <= now && now - r.at_us <= crate::native::FRESH_US)
            .cloned()
            .collect();
        Self::from_observations(&fresh)
    }

    pub fn from_observations(obs: &VecDeque<TurnRecord>) -> Self {
        let mut d = Self::default();
        if obs.is_empty() {
            return d;
        }
        d.coverage = Coverage::Available;
        let mut latencies: Vec<u64> = Vec::with_capacity(obs.len());
        let mut preps: Vec<u64> = Vec::with_capacity(obs.len());

        for r in obs {
            d.turns += 1;
            let ok = r.outcome == "done"
                && r.tool_errors.is_empty()
                && r.reply_class != "all_caps_unavailable"
                && r.reply_class != "blocked_action"
                && r.reply_class != "paused_unconfirmed";
            if ok {
                d.succeeded += 1;
            }
            if r.outcome == "cancelled" {
                d.cancelled += 1;
            }
            latencies.push(r.ms);
            if r.prep_ms > 0 {
                preps.push(r.prep_ms);
            }
            if r.cogent_sync.as_deref() == Some("late") {
                d.cogent_late += 1;
            }
            if r.route == "minecraft" && (r.ms > 5_000 || r.outcome == "cancelled") {
                d.slow_minecraft_turns += 1;
            }
            if r.heard_shape == "punct_only" {
                d.punct_only_turns += 1;
            }
            if r.prompt_bytes > 12_288 {
                d.bloated_prompt_turns += 1;
            }
            if r.model_rounds > 3 {
                d.high_round_turns += 1;
            }
            if r.reply_class == "all_caps_unavailable" {
                d.unavailable_replies += 1;
            }
            for te in &r.tool_errors {
                let key = (r.route.clone(), te.tool.clone(), te.error.clone());
                *d.tool_error_counts.entry(key).or_insert(0) += 1;
            }
        }

        d.success_pct = ((u64::from(d.succeeded) * 100) / u64::from(d.turns)) as u8;
        latencies.sort_unstable();
        preps.sort_unstable();
        d.p50_ms = percentile(&latencies, 50);
        d.p95_ms = percentile(&latencies, 95);
        d.p50_prep_ms = percentile(&preps, 50);
        d
    }

    /// Only dated samples within two audit intervals are current. Undated and
    /// future samples cannot establish current coverage.
    pub fn recent(obs: &VecDeque<TurnRecord>, now: u64, interval: u64) -> Self {
        let recent = obs
            .iter()
            .filter(|r| {
                r.at_us > 0 && r.at_us <= now && now - r.at_us <= interval.saturating_mul(2)
            })
            .cloned()
            .collect();
        let mut digest = Self::from_observations(&recent);
        if digest.turns == 0 && !obs.is_empty() {
            digest.coverage = Coverage::Stale;
        }
        digest
    }

    /// Keep the stored metric format readable by older versions: absence is
    /// represented by the existing optional GrowthEntry.metrics, not fake zeros.
    pub fn available_point(&self, ts_ms: u64, simplifications: u32) -> Option<MetricPoint> {
        (self.coverage == Coverage::Available).then(|| self.metric_point(ts_ms, simplifications))
    }

    pub fn unavailable_summary(&self) -> String {
        format!(
            "Telemetry unavailable ({:?} observations); success, latency and health cannot be assessed.",
            self.coverage
        )
    }

    pub fn metric_point(&self, ts_ms: u64, simplifications: u32) -> MetricPoint {
        MetricPoint {
            ts_ms,
            turns: self.turns,
            success_pct: self.success_pct,
            p50_ms: self.p50_ms,
            p95_ms: self.p95_ms,
            simplifications,
        }
    }
}

fn percentile(sorted: &[u64], pct: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() - 1) * pct) / 100;
    sorted[idx]
}
