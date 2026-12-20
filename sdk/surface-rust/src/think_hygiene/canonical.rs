//! Argument bounds and canonical `[tool,args]` key encoding.

use serde_json::Value;

use super::limits::{MAX_CALL_BYTES, MAX_DEPTH, MAX_INTEGER, MAX_NODES, MIN_INTEGER};
use super::outcome::Refusal;

fn integer_of(number: &serde_json::Number) -> Option<i128> {
    number
        .as_i64()
        .map(i128::from)
        .or_else(|| number.as_u64().map(i128::from))
}

struct Bounds {
    nodes: usize,
    raw_bytes: usize,
}

impl Bounds {
    fn text(&mut self, text: &str) -> Result<(), Refusal> {
        if text.len() > MAX_CALL_BYTES {
            return Err(Refusal::Limit);
        }
        self.raw_bytes += text.len();
        Ok(())
    }

    fn visit(&mut self, value: &Value, depth: usize) -> Result<(), Refusal> {
        self.nodes += 1;
        if depth > MAX_DEPTH || self.nodes > MAX_NODES {
            return Err(Refusal::Limit);
        }
        match value {
            Value::String(text) => self.text(text)?,
            Value::Number(number) => match integer_of(number) {
                Some(n) if (MIN_INTEGER..=MAX_INTEGER).contains(&n) => {}
                _ => return Err(Refusal::InvalidCall),
            },
            Value::Null | Value::Bool(_) => {}
            Value::Array(items) => {
                if items.len() > MAX_NODES {
                    return Err(Refusal::Limit);
                }
                for item in items {
                    self.visit(item, depth + 1)?;
                }
            }
            Value::Object(fields) => {
                if fields.len() > MAX_NODES {
                    return Err(Refusal::Limit);
                }
                for (key, item) in fields {
                    self.text(key)?;
                    if self.raw_bytes > MAX_CALL_BYTES {
                        return Err(Refusal::Limit);
                    }
                    self.visit(item, depth + 1)?;
                }
            }
        }
        if self.raw_bytes > MAX_CALL_BYTES {
            return Err(Refusal::Limit);
        }
        Ok(())
    }
}

fn push_string(out: &mut Vec<u8>, text: &str) {
    out.push(b'"');
    for ch in text.chars() {
        match ch {
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\r' => out.extend_from_slice(b"\\r"),
            '\t' => out.extend_from_slice(b"\\t"),
            '\u{8}' => out.extend_from_slice(b"\\b"),
            '\u{c}' => out.extend_from_slice(b"\\f"),
            c if (c as u32) < 0x20 => {
                out.extend_from_slice(format!("\\u{:04x}", c as u32).as_bytes())
            }
            c => {
                let mut buffer = [0; 4];
                out.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
            }
        }
    }
    out.push(b'"');
}

fn push_value(out: &mut Vec<u8>, value: &Value) -> Result<(), Refusal> {
    if out.len() > MAX_CALL_BYTES {
        return Err(Refusal::Limit);
    }
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::Number(number) => {
            let n = integer_of(number).ok_or(Refusal::InvalidCall)?;
            out.extend_from_slice(n.to_string().as_bytes());
        }
        Value::String(text) => push_string(out, text),
        Value::Array(items) => {
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                push_value(out, item)?;
            }
            out.push(b']');
        }
        Value::Object(fields) => {
            let mut sorted: Vec<(&String, &Value)> = fields.iter().collect();
            sorted.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            out.push(b'{');
            for (index, (key, item)) in sorted.into_iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                push_string(out, key);
                out.push(b':');
                push_value(out, item)?;
            }
            out.push(b'}');
        }
    }
    Ok(())
}

/// Compact canonical `[tool,args]` UTF-8 JSON; validation precedes allocation.
pub(super) fn canonical_key(tool: &str, args: &Value) -> Result<Vec<u8>, Refusal> {
    if tool.len() > MAX_CALL_BYTES {
        return Err(Refusal::Limit);
    }
    if tool.is_empty() {
        return Err(Refusal::InvalidCall);
    }
    let mut bounds = Bounds {
        nodes: 0,
        raw_bytes: tool.len(),
    };
    bounds.visit(args, 0)?;
    let mut key = Vec::with_capacity(64);
    key.push(b'[');
    push_string(&mut key, tool);
    key.push(b',');
    push_value(&mut key, args)?;
    key.push(b']');
    if key.len() > MAX_CALL_BYTES {
        return Err(Refusal::Limit);
    }
    Ok(key)
}
