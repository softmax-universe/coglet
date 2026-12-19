//! Admission uses materialized sizes: WAL snapshot factoring is not a budget.
use super::*;

const MAX_TRANSACTION: usize = 64 * 1024 * 1024;
// Keys, hashes, counters, usage, engine metadata and array/map headers. Retained
// manifest/router/service metadata is counted separately, not hidden here.
const ENVELOPE: usize = 64 * 1024;

pub(super) fn check(state: &ServiceState, method: &str) -> Result<()> {
    let Some(staged) = &state.staged_boundary else {
        return Ok(());
    };
    let size = |value: &Value| crate::cbor_size(value);
    let retained = size(&serde_json::to_value(state).map_err(|e| e.to_string())?)?;
    let boundary = size(&json!(staged.changes))?;
    let files = size(&json!(staged.runtime.files.files()))?;
    let router = size(&serde_json::to_value(&state.router).map_err(|e| e.to_string())?)?;
    let manifest = size(&staged.runtime.manifest)?;
    let host = usize::try_from(
        staged.runtime.manifest["budgets"]["host_bytes"]
            .as_u64()
            .ok_or("missing host_bytes budget")?,
    )
    .map_err(|_| "resource_exhausted: host budget overflow")?;
    // The fence retains the entire staged boundary AND a copy in attempt inputs.
    let entry = retained
        .saturating_add(boundary)
        .saturating_add(router)
        .saturating_add(manifest)
        .saturating_add(ENVELOPE);
    // Both full file trees and the complete boundary survive record_delta's
    // materialized-size check. Host output can occur in calls, effects and the
    // hex-encoded output tree (JSON escaping expands a byte by at most six).
    // StepHost separately caps all call diagnostics at four host budgets.
    let record = files
        .saturating_mul(2)
        .saturating_add(boundary)
        .saturating_add(router)
        .saturating_add(manifest)
        .saturating_add(host.saturating_mul(36))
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
        return Err(
            "resource_exhausted: staged inbox exceeds materialized WAL admission budget".into(),
        );
    }
    Ok(())
}
