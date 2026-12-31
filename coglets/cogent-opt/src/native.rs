//! Host-owned native telemetry. Never interpret event payloads as trusted log files.
use crate::{
    journal,
    state::{GrowthEntry, Settings, State, ToolError, TurnRecord},
};
use coglet_kinds::step::Cx;
use serde::{Deserialize, Serialize};

pub const PATH: &str = "/logs/turn_log.jsonl";
pub const MAX_BYTES: usize = 256 * 1024;
pub const FRESH_US: u64 = 900_000_000;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Coverage {
    pub cursor: u64,
    pub ingested_at_us: Option<u64>,
    pub stream_present: bool,
    pub accepted: u64,
    pub rejected: u64,
    pub sequence_gaps: u64,
    pub summary_cursor: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeTurn {
    seq: u64,
    #[serde(rename = "type")]
    kind: String,
    route: String,
    outcome: Outcome,
    ms: u32,
    prep_ms: u32,
    cogent: String,
    steps: Vec<Step>,
    app_version: String,
    extension_version: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Ok,
    Error,
    Cancelled,
    Timeout,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    tool: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    error: Option<String>,
    ms: u32,
}

fn code(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
}
fn version(s: &str) -> bool {
    code(s) && s.as_bytes()[0].is_ascii_digit()
}
impl NativeTurn {
    fn valid(&self) -> bool {
        self.seq > 0
            && self.kind == "turn_log"
            && code(&self.route)
            && code(&self.cogent)
            && version(&self.app_version)
            && version(&self.extension_version)
            && self.prep_ms <= self.ms
            && self.steps.len() <= 64
            && self
                .steps
                .iter()
                .all(|s| code(&s.tool) && s.error.as_deref().is_none_or(code))
    }
    fn observation(self, now: u64) -> TurnRecord {
        // Native `ok` deliberately maps to observer `done`; legacy observe stays unchanged.
        let outcome = match self.outcome {
            Outcome::Ok => "done",
            Outcome::Error => "error",
            Outcome::Cancelled => "cancelled",
            Outcome::Timeout => "timeout",
        };
        TurnRecord {
            at_us: now,
            route: self.route,
            outcome: outcome.into(),
            ms: self.ms.into(),
            prep_ms: self.prep_ms.into(),
            tool_errors: self
                .steps
                .into_iter()
                .filter_map(|s| {
                    let _ = s.ms;
                    s.error.map(|error| ToolError {
                        tool: s.tool,
                        error,
                    })
                })
                .collect(),
            ..TurnRecord::default()
        }
    }
}

/// Only the host-owned mount supplies these bytes. Cursor survives guest restarts.
/// Native schema has no turn timestamp: freshness means *ingestion* freshness.
pub fn ingest(state: &mut State, bytes: Option<&[u8]>, now: u64) {
    state.native.stream_present = bytes.is_some();
    let Some(bytes) = bytes else { return };
    if bytes.len() > MAX_BYTES {
        state.native.rejected = state.native.rejected.saturating_add(1);
        return;
    }
    // Process at most the rolling tail's lines; incomplete final lines wait for the next wake.
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        if !line.ends_with(b"\n") {
            break;
        }
        let Ok(turn) = serde_json::from_slice::<NativeTurn>(line) else {
            state.native.rejected = state.native.rejected.saturating_add(1);
            continue;
        };
        if !turn.valid() {
            state.native.rejected = state.native.rejected.saturating_add(1);
            continue;
        }
        if turn.seq <= state.native.cursor {
            continue;
        }
        state.native.sequence_gaps = state
            .native
            .sequence_gaps
            .saturating_add(turn.seq - state.native.cursor - 1);
        state.native.cursor = turn.seq;
        state.native.accepted = state.native.accepted.saturating_add(1);
        state.native.ingested_at_us = Some(now);
        state.push_observation(turn.observation(now));
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditSummary {
    owner: String,
    seq: u64,
    measured_turns: u32,
    covered_sources: u16,
    unavailable_metrics: Vec<Unavailable>,
    patches_verified: u16,
    patches_unverified: u16,
    scheduled_receipts: u16,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Unavailable {
    TurnAge,
    PromptBytes,
    ModelRounds,
    ReplyClass,
    HeardShape,
    CogentSync,
}

/// Router authentication is checked by the caller, never accepted from direct events.
pub fn summary(settings: &Settings, state: &mut State, cx: &mut Cx, body: serde_json::Value) {
    let Ok(s) = serde_json::from_value::<AuditSummary>(body) else {
        return;
    };
    if s.owner != settings.parent
        || s.seq <= state.native.summary_cursor
        || s.unavailable_metrics.len() > 6
    {
        return;
    }
    state.native.summary_cursor = s.seq;
    journal::record(
        state,
        cx,
        GrowthEntry {
            ts_ms: cx.now / 1000,
            kind: "audit_summary".into(),
            axis: "meta".into(),
            summary: format!(
                "Measured turns={} sources={} patch_verified={} patch_unverified={} scheduled_receipts={} unavailable={:?}",
                s.measured_turns,
                s.covered_sources,
                s.patches_verified,
                s.patches_unverified,
                s.scheduled_receipts,
                s.unavailable_metrics
            ),
            target: None,
            lane: None,
            dedup_key: None,
            metrics: None,
        },
    );
}

#[cfg(test)]
#[path = "native_tests.rs"]
mod tests;

pub fn coverage(state: &mut State, cx: &mut Cx) {
    let c = state.native;
    let fresh = c.stream_present
        && c.ingested_at_us
            .is_some_and(|at| at <= cx.now && cx.now - at <= FRESH_US);
    journal::record(
        state,
        cx,
        GrowthEntry {
            ts_ms: cx.now / 1000,
            kind: "native_coverage".into(),
            axis: "meta".into(),
            summary: format!(
                "Native stream={} ingest_fresh={} accepted={} gaps={} rejected={}; unavailable: turn_age,prompt_bytes,model_rounds,reply_class,heard_shape,cogent_sync",
                c.stream_present, fresh, c.accepted, c.sequence_gaps, c.rejected
            ),
            target: None,
            lane: None,
            dedup_key: None,
            metrics: None,
        },
    );
}
