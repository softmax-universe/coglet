//! Internal, lossless state deltas. Never an ABI journal encoding.
//!
//! A singleton array replaces a value (including null, arrays and objects).
//! A map edits an existing object recursively; [] removes an existing key.
//! Paths are literal map keys, not JSON pointers. Arrays are replaced atomically.
use crate::Result;
use serde_json::{Map, Value};

pub(super) const KEY: &str = "state_delta_v1";
// Small frames retain the historical layout, which external readers of raw
// journals depend on; a host can lower the bound for its own store. A state only
// uses a delta that saves at least half its bytes, so metadata never amplifies it.
pub(super) const MIN_DELTA: usize = 1024 * 1024;

#[cfg(test)]
pub(super) fn difference(before: &Value, after: &Value) -> Value {
    diff(before, after, false)
}
pub(super) fn compact_difference(before: &Value, after: &Value) -> Value {
    diff(before, after, true)
}
/// The edit from `before` to `after`, or none if they are equal. An object is
/// equal exactly if it needs no edit, so its contents are compared once, not
/// again at every level above them: they include all installed code.
fn changed(before: &Value, after: &Value, compact: bool) -> Option<Value> {
    if before.is_object() && after.is_object() {
        let edits = diff(before, after, compact);
        return edits
            .as_object()
            .is_some_and(|e| !e.is_empty())
            .then_some(edits);
    }
    (before != after).then(|| diff(before, after, compact))
}
/// As [`compact_difference`], or none if there is no difference.
pub(super) fn compact_change(before: &Value, after: &Value) -> Option<Value> {
    changed(before, after, true)
}
fn diff(before: &Value, after: &Value, compact: bool) -> Value {
    if compact && let (Some(old), Some(new)) = (before.as_array(), after.as_array()) {
        let edits: Map<String, Value> = new
            .iter()
            .enumerate()
            .filter_map(|(i, v)| {
                let edit = match old.get(i) {
                    Some(prior) => changed(prior, v, true)?,
                    None => serde_json::json!([v]),
                };
                Some((i.to_string(), edit))
            })
            .collect();
        return serde_json::json!(["array", new.len(), edits]);
    }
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
                Some(old) => {
                    if let Some(edit) = changed(old, value, compact) {
                        edits.insert(key.clone(), edit);
                    }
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

// v3 also factors each boundary change against the change before it to the same
// file. A batch of n admissions is n changes to the inbox, and in v2 each of them
// repeats what all earlier ones appended. Written only where
// it says less, and only if the host allows it.
pub(super) const CHAINED_KEY: &str = "state_delta_v3";

/// What the before/after of a boundary change is a difference to.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Basis {
    /// The file in this frame's runtime (v2).
    Files,
    /// What the change before left in that file; for the first, the runtime's (v3).
    Chain,
}

// Boundary audits carry cumulative before/after files. Factor those fields
// against this frame's runtime files just like the ABI snapshot pair.
pub(crate) fn boundary_fields(
    changes: &mut Value,
    files: &Value,
    unpack: bool,
    against: Basis,
) -> Result<()> {
    let Some(changes) = changes.as_array_mut() else {
        return Ok(());
    };
    let mut left = std::collections::HashMap::<String, Value>::new();
    for change in changes {
        let path = change.get("path").and_then(Value::as_str).unwrap_or("");
        let path = path.to_owned();
        let mut chained = left.remove(&path);
        for key in ["before", "after"] {
            if let Some(value) = change.get_mut(key) {
                let basis = chained.as_ref().or_else(|| files.get(&path));
                let basis = basis.unwrap_or(&Value::Null);
                let other = if unpack {
                    apply_compact(basis, value)?
                } else {
                    compact_difference(basis, value)
                };
                let factored = std::mem::replace(value, other);
                if against == Basis::Chain {
                    chained = Some(if unpack { value.clone() } else { factored });
                }
            }
        }
        if let Some(value) = chained {
            left.insert(path, value);
        }
    }
    Ok(())
}

/// Whether several of the changes are to the same file. Otherwise v3 is v2.
pub(super) fn repeats(changes: Option<&Value>) -> bool {
    let changes = changes.and_then(Value::as_array);
    let mut seen = std::collections::HashSet::new();
    let mut paths = changes.into_iter().flatten().map(|c| c.get("path"));
    !paths.all(|path| seen.insert(path.and_then(Value::as_str)))
}

const CHANGES: [&str; 2] = [
    "/staged_boundary/changes",
    "/runtime/unresolved_attempt/boundary",
];

fn packed(state: &Value, against: Basis) -> std::borrow::Cow<'_, Value> {
    // Ordinary retained steps have no staged runtime or boundary audit to
    // factor. Borrow their immutable state instead of copying installed code
    // and cumulative files merely to compare them with the next state.
    let staged = state.get("staged_boundary").and_then(Value::as_object);
    let has_runtime = staged.is_some_and(|s| s.contains_key("runtime"));
    let has_changes = staged
        .and_then(|s| s.get("changes"))
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    let has_boundary = state
        .pointer("/runtime/unresolved_attempt/boundary")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    if !has_runtime && !has_changes && !has_boundary {
        return std::borrow::Cow::Borrowed(state);
    }
    let mut state = state.clone();
    if let Some(staged) = state.get("staged_boundary").and_then(Value::as_object)
        && let Some(runtime) = staged.get("runtime")
        && let Some(basis) = state.get("runtime")
    {
        let delta = compact_difference(basis, runtime);
        state["staged_boundary"]["runtime"] = delta;
    }
    let files = state["runtime"]["files"].clone();
    for at in CHANGES {
        if let Some(changes) = state.pointer_mut(at) {
            boundary_fields(changes, &files, false, against).expect("packing is infallible");
        }
    }
    std::borrow::Cow::Owned(state)
}

pub(super) fn apply_staged(before: &Value, delta: &Value, against: Basis) -> Result<Value> {
    let mut state = apply_compact(&packed(before, against), delta)?;
    if let Some(staged) = state.get("staged_boundary").and_then(Value::as_object)
        && let Some(delta) = staged.get("runtime")
    {
        let runtime = apply_compact(
            state.get("runtime").ok_or("missing staged WAL basis")?,
            delta,
        )?;
        state["staged_boundary"]["runtime"] = runtime;
    }
    let files = state["runtime"]["files"].clone();
    for at in CHANGES {
        if let Some(changes) = state.pointer_mut(at) {
            boundary_fields(changes, &files, true, against)?;
        }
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
    min_delta: usize,
    chain: bool,
) -> Result<(&'static str, coglet_types::Value)> {
    // Retain the full materialized-state budget and profile/depth validation,
    // even when the physical frame is small. Deltas are not a budget escape.
    let size = crate::cbor_size(after)?;
    if size > super::MAX_TRANSACTION {
        return Err("resource_exhausted: materialized WAL state too large".into());
    }
    if size >= min_delta
        && let Some(before) = before
    {
        let staged = before.get("staged_boundary").is_some_and(Value::is_object)
            || after.get("staged_boundary").is_some_and(Value::is_object);
        let states = [before, after];
        let chained = chain
            && states
                .iter()
                .any(|state| CHANGES.iter().any(|at| repeats(state.pointer(at))));
        let (key, against) = match chained {
            true => (CHAINED_KEY, Basis::Chain),
            false => (STAGED_KEY, Basis::Files),
        };
        let delta = compact_difference(&packed(before, against), &packed(after, against));
        // A replacement wrapper can exceed the profile depth at its limit;
        // use the already validated full state in that case.
        if let Ok(encoded) = crate::profile_value(&delta, 1)
            && let Ok(bytes) = coglet_types::encode_profile(&encoded)
            && (staged || bytes.len() < size / 2)
        {
            return Ok((key, encoded));
        }
    }
    Ok(("state", crate::profile_value(after, 0)?))
}

pub(super) fn apply(before: &Value, delta: &Value) -> Result<Value> {
    apply_inner(before, delta, false)
}
pub(crate) fn apply_compact(before: &Value, delta: &Value) -> Result<Value> {
    apply_inner(before, delta, true)
}
fn apply_inner(before: &Value, delta: &Value, compact: bool) -> Result<Value> {
    fn edit(value: &mut Value, delta: &Value, compact: bool) -> Result<()> {
        match delta {
            Value::Array(values) if compact && values.len() == 3 && values[0] == "array" => {
                let array = value
                    .as_array_mut()
                    .ok_or("WAL array delta requires array")?;
                let len = values[1]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid WAL array length")?;
                let edits = values[2].as_object().ok_or("invalid WAL array edits")?;
                // Growth must supply every new element; never allocate a claimed
                // length before checking it against the bounded physical edits.
                if len > array.len().saturating_add(edits.len()) {
                    return Err("missing WAL array entries".into());
                }
                let old_len = array.len();
                for (key, delta) in edits {
                    let i: usize = key.parse().map_err(|_| "invalid WAL array index")?;
                    if i >= len || key != &i.to_string() {
                        return Err("invalid WAL array index".into());
                    }
                    if i < old_len {
                        edit(&mut array[i], delta, true)?;
                    } else if !delta.as_array().is_some_and(|v| v.len() == 1) {
                        return Err("invalid new WAL array element".into());
                    }
                }
                for i in old_len..len {
                    let delta = edits.get(&i.to_string()).ok_or("missing WAL array entry")?;
                    array.push(delta[0].clone());
                }
                array.truncate(len);
            }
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
