//! Internal, lossless state deltas. Never an ABI journal encoding.
//!
//! A singleton array replaces a value (including null, arrays and objects).
//! A map edits an existing object recursively; [] removes an existing key.
//! Paths are literal map keys, not JSON pointers. Arrays are replaced atomically.
use crate::{Result, cbor};
use serde_json::{Map, Value};

pub(super) const KEY: &str = "state_delta_v1";
// Small frames retain the historical layout. Large states only use a delta
// when it saves at least half the state bytes, so metadata never amplifies it.
const MIN_STATE: usize = 1024 * 1024;

fn difference(before: &Value, after: &Value) -> Value {
    if let (Some(before), Some(after)) = (before.as_object(), after.as_object()) {
        let mut edits = Map::new();
        for (key, value) in after {
            match before.get(key) {
                Some(old) if old == value => (),
                Some(old) => {
                    edits.insert(key.clone(), difference(old, value));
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

pub(super) fn encode(
    before: Option<&Value>,
    after: &Value,
) -> Result<(&'static str, coglet_types::Value)> {
    // Retain the full materialized-state budget and profile/depth validation,
    // even when the physical frame is small. Deltas are not a budget escape.
    let full = crate::profile_value(after, 0)?;
    let size = coglet_types::encode_profile(&full)?.len();
    if size > super::MAX_TRANSACTION {
        return Err("resource_exhausted: materialized WAL state too large".into());
    }
    if size >= MIN_STATE
        && let Some(before) = before
    {
        let delta = difference(before, after);
        // A replacement wrapper can exceed the profile depth at its limit;
        // use the already validated full state in that case.
        if let Ok(encoded) = crate::profile_value(&delta, 1)
            && let Ok(bytes) = coglet_types::encode_profile(&encoded)
            && bytes.len() < size / 2
        {
            return Ok((KEY, encoded));
        }
    }
    Ok(("state", full))
}

pub(super) fn apply(before: &Value, delta: &Value) -> Result<Value> {
    fn edit(value: &mut Value, delta: &Value) -> Result<()> {
        match delta {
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
                        edit(value, delta)?;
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
    edit(&mut state, delta)?;
    if cbor(&state)?.len() > super::MAX_TRANSACTION {
        return Err("resource_exhausted: materialized WAL state too large".into());
    }
    Ok(state)
}

#[cfg(test)]
#[path = "journal_delta_tests.rs"]
mod tests;
