//! Caller-owned, read-only evaluation of the shared `watches::Expr` JSON AST.
//! No scheduler, actions, host, implicit kernels or source-code evaluation.
//!
//! ```
//! use coglet_surface_rust::watch_expr::evaluate_watch_expr;
//! let result = evaluate_watch_expr(
//!     br#"{"op":"Lt","left":{"op":"Read","pointer":"/me/hunger"},"right":{"op":"Literal","value":3}}"#,
//!     br#"{"me":{"hunger":2}}"#, None, &(), 1000)?;
//! assert_eq!(result, b"true");
//! # Ok::<(), coglet_surface_rust::watch_expr::Error>(())
//! ```
use serde::{
    Deserialize,
    de::{self, MapAccess, Visitor},
};
use serde_json::{Map, Value, value::RawValue};
use std::fmt;

pub const MAX_INPUT_BYTES: usize = 1 << 20;
pub const MAX_DEPTH: usize = 64;
pub const MAX_NODES: usize = 16384;
pub const MAX_OUTPUT_BYTES: usize = 65536;
pub const MAX_OPERATIONS: u64 = 1000000;
const JSON_DEPTH: usize = 192;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Exhausted,
    MissingKernel(String),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "watch expression: {self:?}")
    }
}
impl std::error::Error for Error {}

/// Local to one evaluation. Trusted kernels must charge BEFORE work and must
/// not retain this budget. The evaluator cannot preempt or enforce callback purity.
pub struct Budget {
    limit: u64,
    used: u64,
}
impl Budget {
    pub fn charge(&mut self, n: u64) -> Result<(), Error> {
        if n > self.remaining() {
            return Err(Error::Exhausted);
        }
        self.used += n;
        Ok(())
    }
    pub fn used(&self) -> u64 {
        self.used
    }
    pub fn remaining(&self) -> u64 {
        self.limit - self.used
    }
}

/// Explicitly trusted deterministic, synchronous, read-only caller code. No host
/// is attached. Arguments are detached copies; return a value, not an expression.
pub trait Kernels {
    fn call(&self, name: &str, args: &[Value], budget: &mut Budget) -> Result<Value, Error>;
}
impl Kernels for () {
    fn call(&self, name: &str, _: &[Value], _: &mut Budget) -> Result<Value, Error> {
        Err(Error::MissingKernel(name.into()))
    }
}

/// Evaluate supplied JSON bytes without mutating inputs or returning partial
/// output. `None` means no history; `Some(b"null")` is a supplied snapshot.
/// Zero operations permits no work; limits above MAX_OPERATIONS are refused.
/// Numbers materialized into results must be i64/u64 integers; Lt/MinBy require
/// i64 keys. Predicates require booleans. All/Any/Some short-circuit; MinBy keeps
/// the first tie and returns null for an empty list. Item outside a list is null.
/// Copy charges are one per value node plus UTF-8 string/key bytes. Evaluation
/// charges one per expression plus pointer/kernel-name bytes (Filter adds one
/// for its output array). Input validation has separate fixed byte/node bounds.
pub fn evaluate_watch_expr(
    expr: &[u8],
    current: &[u8],
    previous: Option<&[u8]>,
    kernels: &impl Kernels,
    operations: u64,
) -> Result<Vec<u8>, Error> {
    if operations > MAX_OPERATIONS
        || expr
            .len()
            .saturating_add(current.len())
            .saturating_add(previous.map_or(0, |v| v.len()))
            > MAX_INPUT_BYTES
    {
        return Err(Error::Exhausted);
    }
    let mut nodes = 0;
    let source = decode(expr, &mut nodes, 0)?;
    let ast = Ast::parse(&source, 0)?;
    let obs = decode(current, &mut nodes, 0)?;
    let old = previous.map(|raw| decode(raw, &mut nodes, 0)).transpose()?;
    let mut budget = Budget {
        limit: operations,
        used: 0,
    };
    let value = ast.eval(&obs, old.as_ref(), &Value::Null, kernels, &mut budget, 0)?;
    let out = encode(&value)?;
    if out.len() > MAX_OUTPUT_BYTES {
        return Err(Error::Exhausted);
    }
    Ok(out)
}

// Deserialize only one container level at a time using RawValue. This permits
// the existing AST's wrapper depth while bounding our own recursion and nodes,
// and rejects duplicate keys before constructing a Value map.
struct Fields(Vec<(String, Box<RawValue>)>);
impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Fields;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> Result<Fields, M::Error> {
                let mut out = Vec::new();
                let mut keys = std::collections::BTreeSet::new();
                while let Some(k) = m.next_key::<String>()? {
                    if !keys.insert(k.clone()) {
                        return Err(de::Error::custom("duplicate field"));
                    }
                    if out.len() >= MAX_NODES {
                        return Err(de::Error::custom("node limit"));
                    }
                    out.push((k, m.next_value()?));
                }
                Ok(Fields(out))
            }
        }
        d.deserialize_map(V)
    }
}
fn decode(raw: &[u8], nodes: &mut usize, depth: usize) -> Result<Value, Error> {
    if depth > JSON_DEPTH || *nodes >= MAX_NODES {
        return Err(Error::Exhausted);
    }
    *nodes += 1;
    let raw: Box<RawValue> = serde_json::from_slice(raw).map_err(|_| Error::Invalid)?;
    let text = raw.get();
    match text.as_bytes()[0] {
        b'{' => {
            let Fields(fields) = serde_json::from_str(text).map_err(|_| Error::Invalid)?;
            let mut out = Map::new();
            for (k, v) in fields {
                out.insert(k, decode(v.get().as_bytes(), nodes, depth + 1)?);
            }
            Ok(Value::Object(out))
        }
        b'[' => {
            let values: Vec<Box<RawValue>> =
                serde_json::from_str(text).map_err(|_| Error::Invalid)?;
            values
                .into_iter()
                .map(|v| decode(v.get().as_bytes(), nodes, depth + 1))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array)
        }
        _ => serde_json::from_str(text).map_err(|_| Error::Invalid),
    }
}

struct Ast<'a> {
    op: &'a str,
    text: &'a str,
    value: &'a Value,
    children: Vec<Ast<'a>>,
}
impl<'a> Ast<'a> {
    fn parse(v: &'a Value, depth: usize) -> Result<Self, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Invalid);
        }
        let m = v.as_object().ok_or(Error::Invalid)?;
        let op = m.get("op").and_then(Value::as_str).ok_or(Error::Invalid)?;
        let fields: &[&str] = match op {
            "Literal" => &["value"],
            "Read" | "Item" => &["pointer"],
            "Not" | "Changed" => &["expr"],
            "Count" => &["list"],
            "Eq" | "Lt" => &["left", "right"],
            "Some" | "Filter" => &["list", "predicate"],
            "MinBy" => &["list", "key"],
            "All" | "Any" => &["exprs"],
            "Call" => &["name", "args"],
            _ => return Err(Error::Invalid),
        };
        if m.len() != fields.len() + 1 || fields.iter().any(|f| !m.contains_key(*f)) {
            return Err(Error::Invalid);
        }
        let mut ast = Self {
            op,
            text: "",
            value: &Value::Null,
            children: Vec::new(),
        };
        match op {
            "Literal" => ast.value = &m["value"],
            "Read" | "Item" => ast.text = m["pointer"].as_str().ok_or(Error::Invalid)?,
            _ => {
                let values: Vec<&Value> = if matches!(op, "All" | "Any" | "Call") {
                    if op == "Call" {
                        ast.text = m["name"].as_str().ok_or(Error::Invalid)?;
                    }
                    m[*fields.last().unwrap()]
                        .as_array()
                        .ok_or(Error::Invalid)?
                        .iter()
                        .collect()
                } else {
                    fields.iter().map(|f| &m[*f]).collect()
                };
                ast.children = values
                    .into_iter()
                    .map(|v| Self::parse(v, depth + 1))
                    .collect::<Result<_, _>>()?;
            }
        }
        Ok(ast)
    }
    fn eval(
        &self,
        obs: &Value,
        prev: Option<&Value>,
        item: &Value,
        k: &impl Kernels,
        b: &mut Budget,
        depth: usize,
    ) -> Result<Value, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Invalid);
        }
        b.charge(1)?;
        let child =
            |i: usize, b: &mut Budget| self.children[i].eval(obs, prev, item, k, b, depth + 1);
        Ok(match self.op {
            "Literal" => copy(self.value, b)?,
            "Read" | "Item" => {
                b.charge(self.text.len() as u64)?;
                let root = if self.op == "Read" { obs } else { item };
                copy(root.pointer(self.text).ok_or(Error::Invalid)?, b)?
            }
            "Not" => Value::Bool(!boolean(&child(0, b)?)?),
            "All" | "Any" => {
                let all = self.op == "All";
                let mut result = all;
                for i in 0..self.children.len() {
                    let yes = boolean(&child(i, b)?)?;
                    if yes != all {
                        result = yes;
                        break;
                    }
                }
                Value::Bool(result)
            }
            "Eq" => Value::Bool(child(0, b)? == child(1, b)?),
            "Lt" => {
                let left = child(0, b)?.as_i64().ok_or(Error::Invalid)?;
                Value::Bool(left < child(1, b)?.as_i64().ok_or(Error::Invalid)?)
            }
            "Changed" => match prev {
                None => Value::Bool(false),
                Some(old) => Value::Bool(
                    child(0, b)? != self.children[0].eval(old, None, item, k, b, depth + 1)?,
                ),
            },
            "Call" => {
                b.charge(self.text.len() as u64)?;
                let args = (0..self.children.len())
                    .map(|i| child(i, b))
                    .collect::<Result<Vec<_>, _>>()?;
                let value = k.call(self.text, &args, b)?;
                // Go validates each callback result as an independent bounded JSON
                // document before copying. Typed Rust values need the same limit.
                validate_result(&value, &mut 0, 0)?;
                copy(&value, b)?
            }
            "Count" | "Some" | "Filter" | "MinBy" => {
                let values = child(0, b)?;
                if self.op == "Filter" {
                    b.charge(1)?;
                }
                let values = values.as_array().ok_or(Error::Invalid)?;
                if self.op == "Count" {
                    return Ok(Value::from(values.len()));
                }
                let mut out = Vec::new();
                let mut size = 2;
                let mut best: Option<(i64, &Value)> = None;
                for v in values {
                    let p = self.children[1].eval(obs, prev, v, k, b, depth + 1)?;
                    if self.op == "MinBy" {
                        let key = p.as_i64().ok_or(Error::Invalid)?;
                        if best.is_none_or(|(old, _)| key < old) {
                            best = Some((key, v));
                        }
                    } else if boolean(&p)? {
                        if self.op == "Some" {
                            return Ok(Value::Bool(true));
                        }
                        let v = copy(v, b)?;
                        add_size(&mut size, encoded_len(&v)? + usize::from(!out.is_empty()))?;
                        out.push(v);
                    }
                }
                match self.op {
                    "Some" => Value::Bool(false),
                    "MinBy" => copy(best.map_or(&Value::Null, |(_, v)| v), b)?,
                    _ => Value::Array(out),
                }
            }
            _ => return Err(Error::Invalid),
        })
    }
}
fn boolean(v: &Value) -> Result<bool, Error> {
    v.as_bool().ok_or(Error::Invalid)
}
// Match encoding/json's HTML-safe spelling so encoded byte ceilings and
// returned bytes agree across SDKs (including U+2028 and U+2029).
fn encode(v: &impl serde::Serialize) -> Result<Vec<u8>, Error> {
    let text = serde_json::to_string(v).map_err(|_| Error::Invalid)?;
    let text = text
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    Ok(text.into_bytes())
}
fn encoded_len(v: &impl serde::Serialize) -> Result<usize, Error> {
    encode(v).map(|v| v.len())
}
fn validate_result(v: &Value, nodes: &mut usize, depth: usize) -> Result<(), Error> {
    if depth > JSON_DEPTH || *nodes >= MAX_NODES {
        return Err(Error::Exhausted);
    }
    *nodes += 1;
    match v {
        Value::Array(a) => {
            for v in a {
                validate_result(v, nodes, depth + 1)?;
            }
        }
        Value::Object(m) => {
            for v in m.values() {
                validate_result(v, nodes, depth + 1)?;
            }
        }
        _ => (),
    }
    Ok(())
}
fn add_size(size: &mut usize, n: usize) -> Result<(), Error> {
    if n > MAX_OUTPUT_BYTES - *size {
        return Err(Error::Exhausted);
    }
    *size += n;
    Ok(())
}
fn copy(v: &Value, b: &mut Budget) -> Result<Value, Error> {
    fn walk(v: &Value, b: &mut Budget, depth: usize, size: &mut usize) -> Result<Value, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Invalid);
        }
        b.charge(1)?;
        Ok(match v {
            Value::Array(a) => {
                add_size(size, 2)?;
                let mut out = Vec::new();
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        add_size(size, 1)?;
                    }
                    out.push(walk(v, b, depth + 1, size)?);
                }
                Value::Array(out)
            }
            Value::Object(m) => {
                add_size(size, 2)?;
                let mut out = Map::new();
                // Explicit sort keeps metering stable even under feature unification.
                let mut keys: Vec<_> = m.keys().collect();
                keys.sort();
                for (i, key) in keys.into_iter().enumerate() {
                    b.charge(key.len() as u64)?;
                    add_size(size, encoded_len(key)? + 1 + usize::from(i > 0))?;
                    out.insert(key.clone(), walk(&m[key], b, depth + 1, size)?);
                }
                Value::Object(out)
            }
            _ => {
                match v {
                    Value::String(s) => b.charge(s.len() as u64)?,
                    // With arbitrary_precision unified by another workspace crate,
                    // serde_json retains -0 as an integer instead of a float.
                    // Refuse its spelling too, matching Go's watchInteger.
                    Value::Number(n) if (!n.is_i64() && !n.is_u64()) || n.to_string() == "-0" => {
                        return Err(Error::Invalid);
                    }
                    _ => (),
                }
                add_size(size, encoded_len(v)?)?;
                v.clone()
            }
        })
    }
    walk(v, b, 0, &mut 0)
}
