//! Opt-in, pure evaluation of the fast-loop watch JSON AST on supplied snapshots.
//! No watches/laws are installed and no Host, registry, I/O or ambient clock is used.
//! Kernels are explicitly trusted deterministic, bounded, read-only callbacks: they
//! must charge BEFORE work. This API cannot preempt callbacks or enforce purity.
//! Fixed limits match `sdk/surface-go/WATCH_EXPRESSIONS.md`; encoded sizes use
//! Rust's serde_json escaping (not Go's HTML escaping). Root depth is zero.
use serde_json::{Map, Value};
use std::io::Write;

pub const MAX_INPUT_BYTES: usize = 1 << 20;
pub const MAX_NODES: usize = 16_384;
pub const MAX_DEPTH: usize = 64;
pub const MAX_JSON_DEPTH: usize = 192;
pub const MAX_OUTPUT_BYTES: usize = 65_536;
pub const MAX_OPERATIONS: u64 = 1_000_000;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EvalError {
    #[error("watch expression: invalid")]
    Invalid,
    #[error("watch expression: exhausted")]
    Exhausted,
    #[error("watch expression: missing kernel: {0}")]
    MissingKernel(String),
}

/// Local operation allowance. Kernels must not retain it or mutate shared state.
pub struct Budget {
    remaining: u64,
}
impl Budget {
    pub fn charge(&mut self, n: u64) -> Result<(), EvalError> {
        self.remaining = self.remaining.checked_sub(n).ok_or(EvalError::Exhausted)?;
        Ok(())
    }
    pub fn remaining(&self) -> u64 {
        self.remaining
    }
}

/// Only explicitly supplied trusted kernels are called. Arguments are detached
/// owned values, and results are bounded and copied before use. Errors propagate.
pub trait Kernels {
    fn call(&self, name: &str, args: &[Value], budget: &mut Budget) -> Result<Value, EvalError>;
}
impl Kernels for () {
    fn call(&self, name: &str, _: &[Value], _: &mut Budget) -> Result<Value, EvalError> {
        Err(EvalError::MissingKernel(name.into()))
    }
}

/// Evaluate strict JSON bytes. `None` means no history; `Some(b"null")` is history.
/// All input decoding and structural validation precedes evaluation, independent
/// of the operation budget. Short-circuited expressions are not evaluated. Every
/// error returns no output. All results own their data; inputs are never mutated.
pub fn evaluate(
    expr: &[u8],
    current: &[u8],
    previous: Option<&[u8]>,
    kernels: &impl Kernels,
    operations: u64,
) -> Result<Value, EvalError> {
    if operations > MAX_OPERATIONS
        || expr
            .len()
            .saturating_add(current.len())
            .saturating_add(previous.map_or(0, <[u8]>::len))
            > MAX_INPUT_BYTES
    {
        return Err(EvalError::Exhausted);
    }
    let mut state = DecodeState::default();
    let ast = decode(expr, &mut state)?;
    validate(&ast, 0)?;
    let obs = decode(current, &mut state)?;
    let prev = previous.map(|raw| decode(raw, &mut state)).transpose()?;
    eval(
        &ast,
        &obs,
        prev.as_ref(),
        &Value::Null,
        kernels,
        &mut Budget {
            remaining: operations,
        },
    )
}

#[derive(Default)]
struct DecodeState {
    nodes: usize,
}
// Parse containers ourselves so duplicate keys cannot disappear into Value's
// map. Strings use serde's Unicode validation; numeric tokens are validated
// and decoded locally without enabling workspace-wide serde feature changes.
struct Parser<'a, 'b> {
    raw: &'a [u8],
    pos: usize,
    state: &'b mut DecodeState,
}
impl Parser<'_, '_> {
    fn ws(&mut self) {
        while self
            .raw
            .get(self.pos)
            .is_some_and(|c| matches!(c, b' ' | b'\n' | b'\r' | b'\t'))
        {
            self.pos += 1;
        }
    }
    fn string(&mut self) -> Result<String, EvalError> {
        let start = self.pos;
        if self.raw.get(self.pos) != Some(&b'"') {
            return Err(EvalError::Invalid);
        }
        self.pos += 1;
        while let Some(c) = self.raw.get(self.pos) {
            self.pos += 1;
            match c {
                b'\\' => {
                    self.pos += 1;
                }
                b'"' => {
                    return serde_json::from_slice(&self.raw[start..self.pos])
                        .map_err(|_| EvalError::Invalid);
                }
                _ => (),
            }
        }
        Err(EvalError::Invalid)
    }
    fn value(&mut self, depth: usize) -> Result<Value, EvalError> {
        self.ws();
        if depth > MAX_JSON_DEPTH || self.state.nodes >= MAX_NODES {
            return Err(EvalError::Exhausted);
        }
        self.state.nodes += 1;
        let c = *self.raw.get(self.pos).ok_or(EvalError::Invalid)?;
        if c == b'"' {
            return self.string().map(Value::String);
        }
        if c == b'[' || c == b'{' {
            self.pos += 1;
            let close = if c == b'[' { b']' } else { b'}' };
            let mut a = Vec::new();
            let mut m = Map::new();
            self.ws();
            if self.raw.get(self.pos) != Some(&close) {
                loop {
                    if c == b'[' {
                        a.push(self.value(depth + 1)?);
                    } else {
                        self.ws();
                        let key = self.string()?;
                        if m.contains_key(&key) {
                            return Err(EvalError::Invalid);
                        }
                        self.ws();
                        if self.raw.get(self.pos) != Some(&b':') {
                            return Err(EvalError::Invalid);
                        }
                        self.pos += 1;
                        m.insert(key, self.value(depth + 1)?);
                    }
                    self.ws();
                    if self.raw.get(self.pos) != Some(&b',') {
                        break;
                    }
                    self.pos += 1;
                }
            }
            if self.raw.get(self.pos) != Some(&close) {
                return Err(EvalError::Invalid);
            }
            self.pos += 1;
            return Ok(if c == b'[' {
                Value::Array(a)
            } else {
                Value::Object(m)
            });
        }
        let start = self.pos;
        while self
            .raw
            .get(self.pos)
            .is_some_and(|c| !matches!(c, b' ' | b'\n' | b'\r' | b'\t' | b',' | b']' | b'}'))
        {
            self.pos += 1;
        }
        let raw = &self.raw[start..self.pos];
        match raw {
            b"null" => Ok(Value::Null),
            b"true" => Ok(Value::Bool(true)),
            b"false" => Ok(Value::Bool(false)),
            // Validate JSON number syntax, then parse integer tokens directly.
            // Do not enable arbitrary_precision globally: feature unification
            // changes generic serde bridges in unrelated guest wire consumers.
            // Fractions/exponents remain non-integer values and fail on copy.
            _ => {
                validate_number(raw)?;
                let token = std::str::from_utf8(raw).map_err(|_| EvalError::Invalid)?;
                let integer =
                    if token == "-0" || raw.iter().any(|c| matches!(c, b'.' | b'e' | b'E')) {
                        None
                    } else if token.starts_with('-') {
                        token.parse::<i64>().ok().map(Value::from)
                    } else {
                        token.parse::<u64>().ok().map(Value::from)
                    };
                // Invalid numeric values may sit in unselected branches/paths.
                // A private non-integer sentinel preserves deferred refusal;
                // it is never exposed because copy rejects non-integers.
                Ok(integer.unwrap_or_else(|| Value::from(0.5)))
            }
        }
    }
}
// JSON's number grammar without converting through floating point, including
// syntactically valid out-of-range exponents in unused snapshot paths.
fn validate_number(raw: &[u8]) -> Result<(), EvalError> {
    let mut i = usize::from(raw.first() == Some(&b'-'));
    match raw.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => {
            i += 1;
            while raw.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        _ => return Err(EvalError::Invalid),
    }
    if raw.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        while raw.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return Err(EvalError::Invalid);
        }
    }
    if matches!(raw.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(raw.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let start = i;
        while raw.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return Err(EvalError::Invalid);
        }
    }
    if i != raw.len() {
        return Err(EvalError::Invalid);
    }
    Ok(())
}
fn decode(raw: &[u8], state: &mut DecodeState) -> Result<Value, EvalError> {
    let mut p = Parser { raw, pos: 0, state };
    let v = p.value(0)?;
    p.ws();
    if p.pos != raw.len() {
        return Err(EvalError::Invalid);
    }
    Ok(v)
}

fn validate(e: &Value, depth: usize) -> Result<(), EvalError> {
    if depth > MAX_DEPTH {
        return Err(EvalError::Invalid);
    }
    let m = e.as_object().ok_or(EvalError::Invalid)?;
    let op = e["op"].as_str().ok_or(EvalError::Invalid)?;
    let fields: &[&str] = match op {
        "Literal" => &["value"],
        "Read" | "Item" => &["pointer"],
        "Not" | "Changed" => &["expr"],
        "Count" => &["list"],
        "All" | "Any" => &["exprs"],
        "Eq" | "Lt" => &["left", "right"],
        "Some" | "Filter" => &["list", "predicate"],
        "MinBy" => &["list", "key"],
        "Call" => &["name", "args"],
        _ => return Err(EvalError::Invalid),
    };
    if m.len() != fields.len() + 1 || fields.iter().any(|f| !m.contains_key(*f)) {
        return Err(EvalError::Invalid);
    }
    match op {
        "Literal" => (),
        "Read" | "Item" => {
            e["pointer"].as_str().ok_or(EvalError::Invalid)?;
        }
        "All" | "Any" | "Call" => {
            if op == "Call" {
                e["name"].as_str().ok_or(EvalError::Invalid)?;
            }
            for child in e[if op == "Call" { "args" } else { "exprs" }]
                .as_array()
                .ok_or(EvalError::Invalid)?
            {
                validate(child, depth + 1)?;
            }
        }
        _ => {
            for f in fields {
                validate(&e[*f], depth + 1)?;
            }
        }
    }
    Ok(())
}

// Count encoded bytes before cloning payload. This writer never allocates.
struct Size(usize);
impl Write for Size {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .filter(|n| *n <= MAX_OUTPUT_BYTES)
            .ok_or_else(|| std::io::Error::other("output limit"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn add(size: &mut Size, n: usize) -> Result<(), EvalError> {
    size.0 = size
        .0
        .checked_add(n)
        .filter(|n| *n <= MAX_OUTPUT_BYTES)
        .ok_or(EvalError::Exhausted)?;
    Ok(())
}
fn copy(v: &Value, b: &mut Budget) -> Result<Value, EvalError> {
    fn cp(v: &Value, b: &mut Budget, depth: usize, size: &mut Size) -> Result<Value, EvalError> {
        if depth > MAX_DEPTH {
            return Err(EvalError::Invalid);
        }
        b.charge(1)?;
        Ok(match v {
            Value::Array(a) => {
                add(size, 2 + a.len().saturating_sub(1))?;
                Value::Array(
                    a.iter()
                        .map(|v| cp(v, b, depth + 1, size))
                        .collect::<Result<_, _>>()?,
                )
            }
            Value::Object(m) => {
                add(size, 2 + m.len().saturating_sub(1))?;
                let mut out = Map::new();
                for (k, v) in m {
                    b.charge(k.len() as u64)?;
                    serde_json::to_writer(&mut *size, k).map_err(|_| EvalError::Exhausted)?;
                    add(size, 1)?;
                    out.insert(k.clone(), cp(v, b, depth + 1, size)?);
                }
                Value::Object(out)
            }
            Value::Number(n) if n.to_string() == "-0" || (!n.is_i64() && !n.is_u64()) => {
                return Err(EvalError::Invalid);
            }
            _ => {
                if let Value::String(s) = v {
                    b.charge(s.len() as u64)?;
                }
                serde_json::to_writer(size, v).map_err(|_| EvalError::Exhausted)?;
                v.clone()
            }
        })
    }
    cp(v, b, 0, &mut Size(0))
}
fn boolean(v: Value) -> Result<bool, EvalError> {
    v.as_bool().ok_or(EvalError::Invalid)
}
fn signed(v: Value) -> Result<i64, EvalError> {
    v.as_i64().ok_or(EvalError::Invalid)
}

// The tree was fully validated, including unselected branches, before entry.
fn eval(
    e: &Value,
    obs: &Value,
    prev: Option<&Value>,
    item: &Value,
    k: &impl Kernels,
    b: &mut Budget,
) -> Result<Value, EvalError> {
    b.charge(1)?;
    let op = e["op"].as_str().unwrap();
    let child = |field: &str, b: &mut Budget| eval(&e[field], obs, prev, item, k, b);
    Ok(match op {
        "Literal" => copy(&e["value"], b)?,
        "Read" | "Item" => {
            let pointer = e["pointer"].as_str().unwrap();
            b.charge(pointer.len() as u64)?;
            copy(
                (if op == "Read" { obs } else { item })
                    .pointer(pointer)
                    .ok_or(EvalError::Invalid)?,
                b,
            )?
        }
        "Not" => (!boolean(child("expr", b)?)?).into(),
        "All" | "Any" => {
            let all = op == "All";
            let mut result = all;
            for e in e["exprs"].as_array().unwrap() {
                let yes = boolean(eval(e, obs, prev, item, k, b)?)?;
                if yes != all {
                    result = yes;
                    break;
                }
            }
            result.into()
        }
        "Eq" => (child("left", b)? == child("right", b)?).into(),
        "Lt" => (signed(child("left", b)?)? < signed(child("right", b)?)?).into(),
        "Changed" => match prev {
            None => false.into(),
            Some(old) => (child("expr", b)? != eval(&e["expr"], old, None, item, k, b)?).into(),
        },
        "Call" => {
            let name = e["name"].as_str().unwrap();
            b.charge(name.len() as u64)?;
            let args = e["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| eval(a, obs, prev, item, k, b))
                .collect::<Result<Vec<_>, _>>()?;
            copy(&k.call(name, &args, b)?, b)?
        }
        "Count" | "Some" | "Filter" | "MinBy" => {
            let values = child("list", b)?;
            if op == "Filter" {
                b.charge(1)?;
            }
            let list = values.as_array().ok_or(EvalError::Invalid)?;
            if op == "Count" {
                return Ok(list.len().into());
            }
            let mut out = Vec::new();
            let mut size = Size(2);
            let mut best: Option<(i64, &Value)> = None;
            for v in list {
                let p = eval(
                    &e[if op == "MinBy" { "key" } else { "predicate" }],
                    obs,
                    prev,
                    v,
                    k,
                    b,
                )?;
                if op == "MinBy" {
                    let n = signed(p)?;
                    if best.is_none_or(|(old, _)| n < old) {
                        best = Some((n, v));
                    }
                } else if boolean(p)? {
                    if op == "Some" {
                        return Ok(true.into());
                    }
                    let c = copy(v, b)?;
                    if !out.is_empty() {
                        add(&mut size, 1)?;
                    }
                    serde_json::to_writer(&mut size, &c).map_err(|_| EvalError::Exhausted)?;
                    out.push(c);
                }
            }
            match op {
                "Some" => false.into(),
                "MinBy" => copy(best.map_or(&Value::Null, |(_, v)| v), b)?,
                _ => Value::Array(out),
            }
        }
        _ => unreachable!("validated AST"),
    })
}
