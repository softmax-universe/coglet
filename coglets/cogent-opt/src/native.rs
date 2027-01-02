//! Host-owned native telemetry. Never interpret event payloads as trusted log files.
use crate::{
    journal,
    state::{GrowthEntry, Settings, State, ToolError, TurnRecord},
};
use coglet_kinds::step::Cx;
use serde::{Deserialize, Serialize};

pub const PATH: &str = "/logs/turn_log.jsonl";
pub const MAX_BYTES: usize = 256 * 1024;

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
    #[serde(default)]
    cogent_sync: Option<String>,
    steps: Vec<Step>,
    app_version: String,
    #[serde(default)]
    extension_version: Option<String>,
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
            && self.cogent_sync.as_deref().is_none_or(code)
            && version(&self.app_version)
            && self.extension_version.as_deref().is_none_or(version)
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
            cogent_sync: self.cogent_sync,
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
    // Every wake re-reads the tail, so this counts the current tail only.
    state.native.rejected = 0;
    if bytes.len() > MAX_BYTES {
        state.native.rejected = 1;
        return;
    }
    // Process at most the rolling tail's lines; incomplete final lines wait for the next wake.
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        if !line.ends_with(b"\n") {
            break;
        }
        let Ok(turn) = serde_json::from_slice::<NativeTurn>(line) else {
            state.native.rejected += 1;
            continue;
        };
        if !turn.valid() {
            state.native.rejected += 1;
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
            status: None,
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

/// Journals source coverage once a stream has been seen. Unchanged coverage is
/// repeated only once per `heartbeat_interval_us` (default 24h), while `ingest_fresh`
/// uses `audit_interval_us * 2` (matching `AuditDigest::recent`). A source that never
/// appeared is already reported by the digest as missing.
pub fn coverage(
    state: &mut State,
    cx: &mut Cx,
    audit_interval_us: u64,
    heartbeat_interval_us: u64,
) {
    let c = state.native;
    if !c.stream_present && c.cursor == 0 && c.rejected == 0 {
        return;
    }
    // Same window as `AuditDigest::recent`.
    let fresh = c.stream_present
        && c.ingested_at_us
            .is_some_and(|at| at <= cx.now && cx.now - at <= audit_interval_us.saturating_mul(2));
    let sync = if state.observations.iter().any(|r| r.cogent_sync.is_some()) {
        ""
    } else {
        ",cogent_sync"
    };
    let summary = format!(
        "Native stream={} ingest_fresh={} accepted={} gaps={} rejected={}; unavailable: turn_age,prompt_bytes,model_rounds,reply_class,heard_shape{sync}",
        c.stream_present, fresh, c.accepted, c.sequence_gaps, c.rejected
    );
    // Compare in the stored form: the journal scrubs and bounds summaries.
    let stored = journal::scrub_summary(&summary);
    let unchanged = state
        .recent_journal
        .iter()
        .rev()
        .find(|e| e.kind == "native_coverage")
        .is_some_and(|e| {
            e.summary == stored
                && (cx.now / 1000).saturating_sub(e.ts_ms) < heartbeat_interval_us / 1000
        });
    if unchanged {
        return;
    }
    journal::record(
        state,
        cx,
        GrowthEntry {
            ts_ms: cx.now / 1000,
            kind: "native_coverage".into(),
            axis: "meta".into(),
            status: None,
            summary,
            target: None,
            lane: None,
            dedup_key: None,
            metrics: None,
        },
    );
}
