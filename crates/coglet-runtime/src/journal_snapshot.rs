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
    let Some(fields) = record.as_object() else {
        return profile_value(&json!([record]), 1);
    };
    // The difference to `record_basis`, without copying either one's files.
    let files = &state["runtime"]["files"];
    let mut edits = serde_json::Map::new();
    for name in ["input_files", "output_files"] {
        let edit = match fields.get(name) {
            Some(value) => state_delta::compact_change(files, value),
            None => Some(json!([])),
        };
        edits.extend(edit.map(|edit| (name.to_owned(), edit)));
    }
    for (name, value) in fields {
        if matches!(name.as_str(), "input_files" | "output_files") {
            continue;
        }
        let mut value = value.clone();
        if name == "boundary" {
            state_delta::boundary_fields(&mut value, files, false)?;
        }
        edits.insert(name.clone(), Value::Array(vec![value]));
    }
    profile_value(&Value::Object(edits), 1)
}
