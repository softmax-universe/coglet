//! Physical-only ABI snapshot factoring; exported records remain unchanged.
use super::*;

// Physical-only snapshot factoring. The ABI record is reconstructed before
// validation/export; neither its hash nor any exported byte is changed.
pub(super) fn record_basis(state: &Value) -> Value {
    let files = state
        .get("runtime")
        .and_then(|r| r.get("files"))
        .unwrap_or(&Value::Null);
    json!({"input_files":files,"output_files":files})
}

pub(super) const KEY: &str = "journal_delta_v2";
/// Its boundary changes are factored against each other, as in `state_delta_v3`.
pub(super) const CHAINED_KEY: &str = "journal_delta_v3";

/// The key of the frame it goes under, and the delta.
pub(super) fn record_delta(state: &Value, record: &Value) -> Result<(&'static str, V)> {
    // Recovery materializes the ABI record before validation. Reject over-budget
    // records before append, even when snapshot factoring makes the frame tiny.
    if crate::cbor_size(record)? > MAX_TRANSACTION {
        return Err("resource_exhausted: materialized WAL record too large".into());
    }
    let mut record = record.clone();
    let (key, against) = match state_delta::repeats(record.get("boundary")) {
        true => (CHAINED_KEY, Basis::Chain),
        false => (KEY, Basis::Files),
    };
    if let Some(changes) = record.get_mut("boundary") {
        state_delta::boundary_fields(changes, &state["runtime"]["files"], false, against)?;
    }
    let delta = profile_value(
        &state_delta::compact_difference(&record_basis(state), &record),
        1,
    )?;
    Ok((key, delta))
}
