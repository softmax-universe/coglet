//! Internal, lossless state deltas. Never an ABI journal encoding.
//!
//! A singleton array replaces a value (including null, arrays and objects).
//! A map edits an existing object recursively; [] removes an existing key.
//! Paths are literal map keys, not JSON pointers. Arrays are replaced atomically.
use crate::Result;
use serde_json::{Map, Value};

pub(super) const KEY: &str = "state_delta_v1";
// Small frames retain the historical layout. Large states only use a delta
// when it saves at least half the state bytes, so metadata never amplifies it.
const MIN_STATE: usize = 1024 * 1024;

#[cfg(test)]
pub(super) fn difference(before: &Value, after: &Value) -> Value {
    diff(before, after, false)
}
pub(super) fn compact_difference(before: &Value, after: &Value) -> Value {
    diff(before, after, true)
}
fn diff(before: &Value, after: &Value, compact: bool) -> Value {
    if compact && let (Some(old), Some(new)) = (before.as_str(), after.as_str()) {
        // UTF-8 boundaries make these byte offsets lossless for all text, not
        // just the hex filesystem convention. Keep only the changed middle.
        let mut prefix = old
            .bytes()
            .zip(new.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
            prefix -= 1;
        }
        let mut suffix = old.as_bytes()[prefix..]
            .iter()
            .rev()
            .zip(new.as_bytes()[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        while !old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix)
        {
            suffix -= 1;
        }
        if prefix + suffix > 64 {
            return serde_json::json!([prefix, suffix, &new[prefix..new.len() - suffix]]);
        }
    }
    if let (Some(before), Some(after)) = (before.as_object(), after.as_object()) {
        let mut edits = Map::new();
        for (key, value) in after {
            match before.get(key) {
                Some(old) if old == value => (),
                Some(old) => {
                    edits.insert(key.clone(), diff(old, value, compact));
                }
                None => {
                    edits.insert(key.clone(), Value::Array(vec![value.clone()]));
                }
            }
        }
        for key in before.keys().filter(|key| !after.contains_key(*key)) {
            edits.insert(key.clone(), Value::Array(vec![]));
        }
        Value::Object(edits)
    } else {
        Value::Array(vec![after.clone()])
    }
}

// v2 factors the optional staged runtime against the SAME frame's runtime.
// A staged snapshot is derived data, but v1 treated null -> object atomically
// and consequently copied every installed binary (including initial_setup).
pub(super) const STAGED_KEY: &str = "state_delta_v2";

fn packed(state: &Value) -> Value {
    let mut state = state.clone();
    if let Some(staged) = state.get("staged_boundary").and_then(Value::as_object)
        && let Some(runtime) = staged.get("runtime")
        && let Some(basis) = state.get("runtime")
    {
        let delta = compact_difference(basis, runtime);
        state["staged_boundary"]["runtime"] = delta;
    }
    state
}

pub(super) fn apply_staged(before: &Value, delta: &Value) -> Result<Value> {
    let mut state = apply_compact(&packed(before), delta)?;
    if let Some(staged) = state.get("staged_boundary").and_then(Value::as_object)
        && let Some(delta) = staged.get("runtime")
    {
        let runtime = apply_compact(
            state.get("runtime").ok_or("missing staged WAL basis")?,
            delta,
        )?;
        state["staged_boundary"]["runtime"] = runtime;
    }
    // Check the expanded state too: factoring must not bypass the state budget.
    if crate::cbor_size(&state)? > super::MAX_TRANSACTION {
        return Err("resource_exhausted: materialized WAL state too large".into());
    }
    Ok(state)
}

pub(super) fn encode(
    before: Option<&Value>,
    after: &Value,
) -> Result<(&'static str, coglet_types::Value)> {
    // Retain the full materialized-state budget and profile/depth validation,
    // even when the physical frame is small. Deltas are not a budget escape.
    let size = crate::cbor_size(after)?;
    if size > super::MAX_TRANSACTION {
        return Err("resource_exhausted: materialized WAL state too large".into());
    }
    if size >= MIN_STATE
        && let Some(before) = before
    {
        let staged = before.get("staged_boundary").is_some_and(Value::is_object)
            || after.get("staged_boundary").is_some_and(Value::is_object);
        let delta = compact_difference(&packed(before), &packed(after));
        // A replacement wrapper can exceed the profile depth at its limit;
        // use the already validated full state in that case.
        if let Ok(encoded) = crate::profile_value(&delta, 1)
            && let Ok(bytes) = coglet_types::encode_profile(&encoded)
            && (staged || bytes.len() < size / 2)
        {
            return Ok((STAGED_KEY, encoded));
        }
    }
    Ok(("state", crate::profile_value(after, 0)?))
}

pub(super) fn apply(before: &Value, delta: &Value) -> Result<Value> {
    apply_inner(before, delta, false)
}
pub(super) fn apply_compact(before: &Value, delta: &Value) -> Result<Value> {
    apply_inner(before, delta, true)
}
fn apply_inner(before: &Value, delta: &Value, compact: bool) -> Result<Value> {
    fn edit(value: &mut Value, delta: &Value, compact: bool) -> Result<()> {
        match delta {
            Value::Array(values) if compact && values.len() == 3 => {
                let old = value.as_str().ok_or("WAL splice requires text")?;
                let prefix = values[0]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid WAL splice prefix")?;
                let suffix = values[1]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid WAL splice suffix")?;
                let middle = values[2].as_str().ok_or("invalid WAL splice text")?;
                if prefix > old.len()
                    || suffix > old.len() - prefix
                    || !old.is_char_boundary(prefix)
                    || !old.is_char_boundary(old.len() - suffix)
                {
                    return Err("invalid WAL splice bounds".into());
                }
                *value = Value::String(format!(
                    "{}{}{}",
                    &old[..prefix],
                    middle,
                    &old[old.len() - suffix..]
                ));
            }
            Value::Array(values) if values.len() == 1 => *value = values[0].clone(),
            Value::Object(edits) => {
                let object = value
                    .as_object_mut()
                    .ok_or("WAL delta requires an object")?;
                for (key, delta) in edits {
                    if delta.as_array().is_some_and(Vec::is_empty) {
                        object
                            .remove(key)
                            .ok_or("WAL delta removes a missing key")?;
                    } else if let Some(value) = object.get_mut(key) {
                        edit(value, delta, compact)?;
                    } else if let Value::Array(values) = delta
                        && values.len() == 1
                    {
                        object.insert(key.clone(), values[0].clone());
                    } else {
                        return Err("WAL delta edits a missing key".into());
                    }
                }
            }
            _ => return Err("invalid WAL state delta".into()),
        }
        Ok(())
    }
    let mut state = before.clone();
    edit(&mut state, delta, compact)?;
    if crate::cbor_size(&state)? > super::MAX_TRANSACTION {
        return Err("resource_exhausted: materialized WAL state too large".into());
    }
    Ok(state)
}

#[cfg(test)]
#[path = "journal_delta_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "journal_compact_tests.rs"]
mod compact_tests;
