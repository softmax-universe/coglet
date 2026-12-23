//! Admission uses materialized sizes: WAL snapshot factoring is not a budget.
use super::*;

const MAX_TRANSACTION: usize = 64 * 1024 * 1024;
// Single-step host WAL reserve: up to 4 MiB of call diagnostics plus 12 MiB of
// net committed file/effect/log CBOR growth. `host_bytes` budgets all Wasm
// host-boundary transfers, not materialized WAL output, so it is not used raw.
pub(super) const MAX_HOST_RECORD_RESERVE: usize = 16 * 1024 * 1024;
pub(crate) const FULL: &str =
    "resource_exhausted: staged inbox exceeds materialized WAL admission budget";

fn cbor_head_len(len: usize) -> usize {
    match len as u64 {
        0..=23 => 1,
        24..=0xff => 2,
        0x100..=0xffff => 3,
        0x1_0000..=0xffff_ffff => 5,
        _ => 9,
    }
}

/// Exact CBOR size of a file map without materializing it.
pub(super) fn cbor_files_size(files: &BTreeMap<String, String>) -> usize {
    files
        .iter()
        .fold(cbor_head_len(files.len()), |acc, (k, v)| {
            acc.saturating_add(cbor_head_len(k.len()))
                .saturating_add(k.len())
                .saturating_add(cbor_head_len(v.len()))
                .saturating_add(v.len())
        })
}

/// Deterministic committed growth caused by one step's host output.
pub(super) fn step_host_growth(input: &Snapshot, host: &StepHost) -> Result<usize> {
    let file_growth =
        cbor_files_size(host.files.files()).saturating_sub(cbor_files_size(input.files()));
    let effects = crate::cbor_size(&json!(host.actions))?
        .saturating_add(crate::cbor_size(&json!(host.timers))?)
        .saturating_add(crate::cbor_size(&json!(host.llm_requests))?)
        .saturating_add(crate::cbor_size(&json!(host.logs))?);
    Ok(file_growth
        .saturating_add(usize::try_from(host.diagnostic_bytes).unwrap_or(usize::MAX))
        .saturating_add(effects))
}
// Keys, hashes, counters, usage, engine metadata and array/map headers. Retained
// manifest/router/service metadata is counted separately, not hidden here.
const ENVELOPE: usize = 64 * 1024;

impl RuntimeService {
    /// Staged inbox rows, each with a wake, that the next step will consume.
    pub(crate) fn has_staged_inbox(&self) -> bool {
        self.state.staged_boundary.as_ref().is_some_and(|staged| {
            staged
                .changes
                .iter()
                .any(|change| change["path"] == "/data/inbox.jsonl")
        })
    }
}

pub(super) fn check(state: &ServiceState, method: &str) -> Result<()> {
    let Some(staged) = &state.staged_boundary else {
        return Ok(());
    };
    let size = |value: &Value| crate::cbor_size(value);
    let retained = size(&serde_json::to_value(state).map_err(|e| e.to_string())?)?;
    let boundary = size(&json!(staged.changes))?;
    let files = cbor_files_size(staged.runtime.files.files());
    let router = size(&serde_json::to_value(&state.router).map_err(|e| e.to_string())?)?;
    let manifest = size(&staged.runtime.manifest)?;
    let host = usize::try_from(
        staged.runtime.manifest["budgets"]["host_bytes"]
            .as_u64()
            .ok_or("missing host_bytes budget")?,
    )
    .map_err(|_| "resource_exhausted: host budget overflow")?;
    let host_reserve = host.saturating_mul(36).min(MAX_HOST_RECORD_RESERVE);
    // A committed step can grow the retained state by up to the host reserve.
    let post_commit_growth = host_reserve.saturating_sub(files.saturating_add(boundary));
    // The fence retains the entire staged boundary AND a copy in attempt inputs.
    let entry = retained
        .saturating_add(boundary.max(post_commit_growth))
        .saturating_add(router)
        .saturating_add(manifest)
        .saturating_add(ENVELOPE);
    // Both full file trees and the complete boundary survive record_delta's
    // materialized-size check. Host output can occur in calls, effects and the
    // hex-encoded output tree (JSON escaping expands a byte by at most six).
    // StepHost caps call diagnostics at min(4 host budgets, 4 MiB) and
    // Runtime::step aborts steps whose materialized growth exceeds the reserve.
    let record = files
        .saturating_mul(2)
        .saturating_add(boundary)
        .saturating_add(router)
        .saturating_add(manifest)
        .saturating_add(host_reserve)
        .saturating_add(ENVELOPE);
    let mut entry = entry;
    let mut record = record;
    if method != "runtime.receipt" {
        let count = state.runtime.pending_actions.len().saturating_add(
            state
                .dispatches
                .values()
                .filter(|d| d.terminal_at.is_none())
                .count(),
        );
        // A terminal frame is bounded by the existing surface transport limit.
        // JSON escaping (6x), then inbox hex (2x), plus the inbox envelope.
        let row = crate::surface::SURFACE_MAX_FRAME
            .saturating_mul(12)
            .saturating_add(ENVELOPE);
        let current = staged
            .runtime
            .files
            .files()
            .get("/data/inbox.jsonl")
            .map_or(0, String::len);
        // Each future boundary holds before+after cumulative inbox images. It
        // is duplicated at entry; staged files and record input/output grow too.
        let changes = current
            .saturating_mul(count)
            .saturating_mul(2)
            .saturating_add(row.saturating_mul(count).saturating_mul(count));
        let growth = row.saturating_mul(count);
        entry = entry
            .saturating_add(changes.saturating_mul(2))
            .saturating_add(growth);
        record = record
            .saturating_add(changes)
            .saturating_add(growth.saturating_mul(2));
    }
    if entry > MAX_TRANSACTION || record > MAX_TRANSACTION {
        return Err(FULL.into());
    }
    Ok(())
}
