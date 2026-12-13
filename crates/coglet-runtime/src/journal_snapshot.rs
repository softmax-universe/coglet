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

pub(super) fn record_delta(state: &Value, record: &Value) -> Result<V> {
    // Recovery materializes the ABI record before validation. Reject over-budget
    // records before append, even when snapshot factoring makes the frame tiny.
    if crate::cbor_size(record)? > MAX_TRANSACTION {
        return Err("resource_exhausted: materialized WAL record too large".into());
    }
    let mut record = record.clone();
    if let Some(changes) = record.get_mut("boundary") {
        state_delta::boundary_fields(changes, &state["runtime"]["files"], false)?;
    }
    profile_value(
        &state_delta::compact_difference(&record_basis(state), &record),
        1,
    )
}
