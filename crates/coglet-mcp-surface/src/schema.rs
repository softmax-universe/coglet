//! Tool schema digests and a closed argument validator. A schema that uses a
//! keyword outside this subset is refused, never partly enforced.
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Compact JSON with object keys sorted, independent of serde_json features.
fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                canonical(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// The `schema_sha256` of a tool's `inputSchema`.
pub fn digest(schema: &Value) -> String {
    let mut text = String::new();
    canonical(schema, &mut text);
    hex::encode(Sha256::digest(text.as_bytes()))
}

fn is_type(value: &Value, name: &str) -> Result<bool, String> {
    Ok(match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64(),
        _ => return Err("unsupported schema type".into()),
    })
}

fn length(value: &Value) -> Option<(usize, &'static str, &'static str)> {
    match value {
        Value::String(s) => Some((s.chars().count(), "minLength", "maxLength")),
        Value::Array(a) => Some((a.len(), "minItems", "maxItems")),
        _ => None,
    }
}

/// Refuse any keyword or shape `validate` would not enforce.
pub fn check(schema: &Value, depth: usize) -> Result<(), String> {
    if schema.is_boolean() {
        return Ok(());
    }
    let object = schema.as_object().ok_or("schema is not an object")?;
    if depth > 32 {
        return Err("schema nesting".into());
    }
    for (key, rule) in object {
        let ok = match key.as_str() {
            "$schema" | "$comment" | "title" | "description" | "default" | "examples"
            | "format" | "enum" | "const" => true,
            "type" => match rule {
                Value::String(s) => is_type(&Value::Null, s).is_ok(),
                Value::Array(a) => a
                    .iter()
                    .all(|t| t.as_str().is_some_and(|s| is_type(&Value::Null, s).is_ok())),
                _ => false,
            },
            "properties" => match rule.as_object() {
                Some(properties) => {
                    for child in properties.values() {
                        check(child, depth + 1)?;
                    }
                    true
                }
                None => false,
            },
            "items" | "additionalProperties" => {
                check(rule, depth + 1)?;
                true
            }
            "required" => rule
                .as_array()
                .is_some_and(|a| a.iter().all(Value::is_string)),
            "minLength" | "maxLength" | "minItems" | "maxItems" => rule.is_u64(),
            "minimum" | "maximum" => rule.is_number(),
            _ => false,
        };
        if !ok {
            return Err(format!("unsupported schema keyword {key:?}"));
        }
    }
    Ok(())
}

/// Validate `value` against a schema that passed [`check`].
pub fn validate(value: &Value, schema: &Value) -> Result<(), String> {
    let Some(s) = schema.as_object() else {
        return if schema == &Value::Bool(true) {
            Ok(())
        } else {
            Err("value not allowed".into())
        };
    };
    if let Some(kind) = s.get("type") {
        let names = match kind {
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
            other => vec![other.as_str().unwrap_or_default()],
        };
        if !names.iter().any(|n| is_type(value, n) == Ok(true)) {
            return Err("wrong type".into());
        }
    }
    if s.get("const").is_some_and(|c| c != value)
        || s.get("enum")
            .is_some_and(|e| e.as_array().is_none_or(|a| !a.contains(value)))
    {
        return Err("value outside enum".into());
    }
    if let Some((len, min, max)) = length(value)
        && (s
            .get(min)
            .and_then(Value::as_u64)
            .is_some_and(|m| (len as u64) < m)
            || s.get(max)
                .and_then(Value::as_u64)
                .is_some_and(|m| len as u64 > m))
    {
        return Err("length out of bounds".into());
    }
    if let Some(n) = value.as_f64()
        && (s
            .get("minimum")
            .and_then(Value::as_f64)
            .is_some_and(|m| n < m)
            || s.get("maximum")
                .and_then(Value::as_f64)
                .is_some_and(|m| n > m))
    {
        return Err("number out of bounds".into());
    }
    if let Some(object) = value.as_object() {
        for key in s
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if !object.contains_key(key.as_str().unwrap_or_default()) {
                return Err(format!("missing property {key}"));
            }
        }
        for (key, child) in object {
            match s.get("properties").and_then(|p| p.get(key)) {
                Some(rule) => validate(child, rule)?,
                None => {
                    if let Some(rule) = s.get("additionalProperties") {
                        validate(child, rule)?;
                    }
                }
            }
        }
    }
    if let (Some(items), Some(rule)) = (value.as_array(), s.get("items")) {
        for item in items {
            validate(item, rule)?;
        }
    }
    Ok(())
}
