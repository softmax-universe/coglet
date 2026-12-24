//! Opt-in, bounded offline trials of the existing FactoryRuntime annotated trace.
//!
//! Caller recordings are assertions, not authentic proof. Neither source nor trace
//! digests establish custody or signatures. This module has no Host, dispatch,
//! install, Candidate admission, I/O or model-call path. Operations and residuals
//! are returned as data only; nothing integrates them into the guest entry point.
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fmt};

const MAX_BYTES: usize = 65536;
type Checked<T> = Result<T, CapsuleError>;

/// Invalid, ungrounded, malformed or oversized input; no partial trial is returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("skill capsule: invalid or oversized data")]
pub struct CapsuleError;

/// Immutable compiled value. Only `compile` constructs one, after grounding every
/// region against recorded arguments and continuous before/after snapshots.
#[derive(Debug, Clone)]
pub struct SkillCapsule {
    trace: Value,
    trace_digest: String,
}

/// A description, never a dispatched action or grant.
#[derive(Debug, Clone, PartialEq)]
pub struct CapsuleAction {
    pub op: String,
    pub args: Value,
}

/// Explicit residual handoff data, not a request submitted to any executor.
#[derive(Debug, Clone, PartialEq)]
pub struct CapsuleResidual {
    pub op: String,
    pub instructions: String,
    pub source_skill: String,
    pub region: usize,
    pub reason: String,
    pub params: Value,
    pub state: Value,
}

/// Independent JSON snapshots. A failed region contributes no writes or actions;
/// earlier committed offline regions remain. State hash is canonical JSON content
/// identity, not a runtime /data tree hash.
#[derive(Debug, Clone, PartialEq)]
pub struct CapsuleResult {
    pub status: String,
    pub state: Value,
    pub state_hash: String,
    pub actions: Vec<CapsuleAction>,
    pub residual: Option<CapsuleResidual>,
}

impl SkillCapsule {
    /// Consume unchanged FactoryRuntime trace JSON: sourceSkill, parameters,
    /// bindings, steps [{region:{op,args,pre,post,writes}, recorded:{args,before,
    /// after}}], residual {op:"llm.complete",instructions}. All slots must be used.
    /// Expressions have one tag: param, state, literal or record.
    ///
    /// Bounds: 64 KiB per input/expanded JSON value; 2..64 regions; 1..32
    /// parameters, guards and writes; 1..16 path parts; expression depth 16;
    /// JSON depth at most 128; instructions at most 4000 UTF-16 units. Unknown
    /// structural fields, duplicate keys and invalid Unicode refuse. Caller bytes
    /// remain unchanged. Source digest syntax is checked, not its authenticity.
    pub fn compile(recorded: &[u8]) -> Checked<Self> {
        let trace = decode(recorded)?;
        keys(
            &trace,
            &["sourceSkill", "parameters", "bindings", "steps", "residual"],
        )?;
        let source = string(&trace["sourceSkill"])?;
        ensure(
            source.len() == 71
                && source.starts_with("sha256:")
                && source[7..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        )?;
        parameters(&trace["parameters"], &trace["bindings"])?;
        let steps = list(&trace["steps"], 2, 64)?;
        keys(&trace["residual"], &["op", "instructions"])?;
        ensure(trace["residual"]["op"] == "llm.complete")?;
        let instructions = string(&trace["residual"]["instructions"])?;
        ensure(!instructions.trim().is_empty() && instructions.encode_utf16().count() <= 4000)?;
        let mut used = BTreeSet::new();
        let mut previous = None;
        for step in steps {
            keys(step, &["region", "recorded"])?;
            region(&step["region"], &trace["parameters"], &mut used)?;
            let recorded = &step["recorded"];
            keys(recorded, &["args", "before", "after"])?;
            object(&recorded["before"])?;
            object(&recorded["after"])?;
            if let Some(last) = previous {
                ensure(equal(last, &recorded["before"]))?;
            }
            let (next, args) = advance(&step["region"], &trace["bindings"], &recorded["before"])
                .map_err(|_| CapsuleError)?;
            ensure(equal(&args, &recorded["args"]) && equal(&next, &recorded["after"]))?;
            previous = Some(&recorded["after"]);
        }
        ensure(used.len() == object(&trace["parameters"])?.len())?;
        Ok(Self {
            trace_digest: digest(&trace),
            trace,
        })
    }

    /// Content identity of the supplied trace, not authority.
    pub fn trace_digest(&self) -> &str {
        &self.trace_digest
    }

    /// Strictly decode and type-check one invocation: (params, object state).
    pub fn inputs(&self, params: &[u8], state: &[u8]) -> Checked<(Value, Value)> {
        let params = decode(params)?;
        parameters(&self.trace["parameters"], &params)?;
        let state = decode(state)?;
        object(&state)?;
        Ok((params, state))
    }

    /// The action region `index` would take from `state`, for an executor that
    /// advances one region per observed outcome. `None` once every region is
    /// done. A tripped guard or binding yields the residual reason instead.
    pub fn action(
        &self,
        index: usize,
        params: &Value,
        state: &Value,
    ) -> Option<Result<CapsuleAction, &'static str>> {
        let region = &self.trace["steps"].as_array()?.get(index)?["region"];
        Some(advance(region, params, state).and_then(|(_, args)| {
            Ok(CapsuleAction {
                op: string(&region["op"]).map_err(|_| "state binding")?.into(),
                args,
            })
        }))
    }

    /// Accept an observed state only if it satisfies region `index`'s postconditions.
    pub fn observe(&self, index: usize, params: &Value, observed: &[u8]) -> Checked<Value> {
        let observed = decode(observed)?;
        object(&observed)?;
        let steps = self.trace["steps"].as_array().ok_or(CapsuleError)?;
        let region = &steps.get(index).ok_or(CapsuleError)?["region"];
        matches(&region["post"], params, &observed)?;
        Ok(observed)
    }

    /// The single handoff to the residual step and pinned source skill.
    pub fn residual(
        &self,
        index: usize,
        reason: &str,
        params: &Value,
        state: &Value,
    ) -> CapsuleResidual {
        // Both strings were validated by `compile`.
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        CapsuleResidual {
            op: "llm.complete".into(),
            instructions: text(&self.trace["residual"]["instructions"]),
            source_skill: text(&self.trace["sourceSkill"]),
            region: index,
            reason: reason.into(),
            params: params.clone(),
            state: state.clone(),
        }
    }

    /// Pure replay using new typed parameters and an object snapshot. Invalid
    /// inputs return an error; tripped guards/bindings yield an explicit residual.
    /// All RHS expressions see the region entry state (parallel assignment).
    pub fn replay(&self, params: &[u8], initial_state: &[u8]) -> Checked<CapsuleResult> {
        let params = decode(params)?;
        parameters(&self.trace["parameters"], &params)?;
        let mut state = decode(initial_state)?;
        object(&state)?;
        let mut actions = Vec::new();
        let mut residual = None;
        for (i, step) in self.trace["steps"]
            .as_array()
            .ok_or(CapsuleError)?
            .iter()
            .enumerate()
        {
            let region = &step["region"];
            match advance(region, &params, &state) {
                Ok((next, args)) => {
                    state = next;
                    actions.push(CapsuleAction {
                        op: string(&region["op"])?.to_owned(),
                        args,
                    });
                }
                Err(reason) => {
                    residual = Some(CapsuleResidual {
                        op: "llm.complete".into(),
                        instructions: string(&self.trace["residual"]["instructions"])?.into(),
                        source_skill: string(&self.trace["sourceSkill"])?.into(),
                        region: i,
                        reason: reason.into(),
                        params: params.clone(),
                        state: state.clone(),
                    });
                    break;
                }
            }
        }
        Ok(CapsuleResult {
            status: if residual.is_some() {
                "residual"
            } else {
                "completed"
            }
            .into(),
            state_hash: digest(&state),
            state,
            actions,
            residual,
        })
    }
}

fn ensure(ok: bool) -> Checked<()> {
    if ok { Ok(()) } else { Err(CapsuleError) }
}
fn object(v: &Value) -> Checked<&Map<String, Value>> {
    v.as_object().ok_or(CapsuleError)
}
fn string(v: &Value) -> Checked<&str> {
    v.as_str().ok_or(CapsuleError)
}
fn keys(v: &Value, expected: &[&str]) -> Checked<()> {
    let m = object(v)?;
    ensure(m.len() == expected.len() && expected.iter().all(|k| m.contains_key(*k)))
}
fn list(v: &Value, min: usize, max: usize) -> Checked<&Vec<Value>> {
    let a = v.as_array().ok_or(CapsuleError)?;
    ensure((min..=max).contains(&a.len()))?;
    Ok(a)
}
fn name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_alphabetic()
        && b.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        && !["constructor", "prototype", "__proto__"].contains(&s)
}
fn path(v: &Value) -> Checked<Vec<&str>> {
    list(v, 1, 16)?
        .iter()
        .map(|v| {
            let s = string(v)?;
            ensure(name(s))?;
            Ok(s)
        })
        .collect()
}
fn parameters(schema: &Value, params: &Value) -> Checked<()> {
    let schema = object(schema)?;
    let params = object(params)?;
    ensure((1..=32).contains(&schema.len()) && schema.len() == params.len())?;
    for (k, t) in schema {
        let v = params.get(k).ok_or(CapsuleError)?;
        ensure(
            name(k)
                && match t.as_str() {
                    Some("string") => v.is_string(),
                    Some("boolean") => v.is_boolean(),
                    Some("integer") => v
                        .as_f64()
                        .is_some_and(|n| n.fract() == 0.0 && n.abs() <= 9007199254740991.0),
                    _ => false,
                },
        )?;
    }
    Ok(())
}
fn expression(v: &Value, schema: &Value, used: &mut BTreeSet<String>, depth: usize) -> Checked<()> {
    let e = object(v)?;
    ensure(e.len() == 1 && depth <= 16)?;
    let (tag, value) = e.iter().next().ok_or(CapsuleError)?;
    match tag.as_str() {
        "param" => {
            let s = string(value)?;
            ensure(name(s) && object(schema)?.contains_key(s))?;
            used.insert(s.into());
        }
        "state" => {
            path(value)?;
        }
        "literal" => {}
        "record" => {
            for (k, v) in object(value)? {
                ensure(name(k))?;
                expression(v, schema, used, depth + 1)?;
            }
        }
        _ => return Err(CapsuleError),
    }
    Ok(())
}
fn region(r: &Value, schema: &Value, used: &mut BTreeSet<String>) -> Checked<()> {
    keys(r, &["op", "args", "pre", "post", "writes"])?;
    let op = string(&r["op"])?;
    let parts: Vec<_> = op.split('.').collect();
    ensure(
        parts.len() == 2
            && parts.iter().all(|p| {
                let b = p.as_bytes();
                !b.is_empty()
                    && b[0].is_ascii_lowercase()
                    && b.iter()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
            })
            && !["manage", "factory", "llm"].contains(&parts[0]),
    )?;
    expression(&r["args"], schema, used, 0)?;
    for key in ["pre", "post", "writes"] {
        let field = if key == "writes" { "value" } else { "equals" };
        for g in list(&r[key], 1, 32)? {
            keys(g, &["path", field])?;
            path(&g["path"])?;
            expression(&g[field], schema, used, 0)?;
        }
    }
    Ok(())
}
fn read<'a>(mut state: &'a Value, path: &[&str]) -> Checked<&'a Value> {
    for k in path {
        state = object(state)?.get(*k).ok_or(CapsuleError)?;
    }
    Ok(state)
}
fn evaluate(e: &Value, params: &Value, state: &Value) -> Checked<Value> {
    let e = object(e)?;
    let result = if let Some(p) = e.get("param") {
        object(params)?.get(string(p)?).ok_or(CapsuleError)?.clone()
    } else if let Some(p) = e.get("state") {
        read(state, &path(p)?)?.clone()
    } else if let Some(v) = e.get("literal") {
        v.clone()
    } else {
        let mut result = Map::new();
        let mut bytes = 2; // braces; reject expansion before retaining all fields
        for (k, v) in object(e.get("record").ok_or(CapsuleError)?)? {
            let value = evaluate(v, params, state)?;
            bytes += quote(k).len() + 1 + canonical(&value).len() + usize::from(!result.is_empty());
            ensure(bytes <= MAX_BYTES)?;
            result.insert(k.clone(), value);
        }
        Value::Object(result)
    };
    bounded(&result, 0)?;
    Ok(result)
}
fn matches(guards: &Value, params: &Value, state: &Value) -> Checked<()> {
    for g in guards.as_array().ok_or(CapsuleError)? {
        ensure(equal(
            read(state, &path(&g["path"])?)?,
            &evaluate(&g["equals"], params, state)?,
        ))?;
    }
    Ok(())
}
fn advance(r: &Value, params: &Value, state: &Value) -> Result<(Value, Value), &'static str> {
    matches(&r["pre"], params, state).map_err(|_| "precondition")?;
    let mut next = state.clone();
    let write = || -> Checked<Value> {
        for w in r["writes"].as_array().ok_or(CapsuleError)? {
            let p = path(&w["path"])?;
            let mut parent = &mut next;
            for k in &p[..p.len() - 1] {
                parent = parent
                    .as_object_mut()
                    .and_then(|m| m.get_mut(*k))
                    .ok_or(CapsuleError)?;
            }
            parent
                .as_object_mut()
                .ok_or(CapsuleError)?
                .insert(p[p.len() - 1].into(), evaluate(&w["value"], params, state)?);
        }
        bounded(&next, 0)?;
        Ok(next)
    };
    let next = write().map_err(|_| "state binding")?;
    matches(&r["post"], params, &next).map_err(|_| "postcondition")?;
    let args = evaluate(&r["args"], params, state).map_err(|_| "state binding")?;
    Ok((next, args))
}

// Node-compatible canonical JSON: UTF-16 key order, JSON.stringify number spelling.
// Values are finite IEEE-754 JSON numbers, matching the recorded Node contract.
fn canonical(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<_> = m.keys().collect();
            keys.sort_by_cached_key(|k| k.encode_utf16().collect::<Vec<_>>());
            format!(
                "{{{}}}",
                keys.iter()
                    .map(|k| format!("{}:{}", quote(k), canonical(&m[*k])))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        Value::String(s) => quote(s),
        Value::Number(n) => number(n.as_f64().expect("finite JSON number")),
        _ => v.to_string(),
    }
}
fn quote(s: &str) -> String {
    serde_json::to_string(s).expect("JSON string")
}
fn number(n: f64) -> String {
    if n == 0.0 {
        return "0".into();
    }
    let raw = serde_json::to_string(&n.abs()).expect("finite JSON number");
    let (mantissa, exponent) = raw.split_once('e').unwrap_or((&raw, "0"));
    let exponent: i32 = exponent.parse().expect("JSON exponent");
    let point = mantissa.find('.').unwrap_or(mantissa.len()) as i32 + exponent;
    let mut digits = mantissa.replace('.', "");
    while digits.ends_with('0') {
        digits.pop();
    }
    let body = if n.abs() >= 1e-6 && n.abs() < 1e21 {
        if point <= 0 {
            format!("0.{}{}", "0".repeat((-point) as usize), digits)
        } else if point as usize >= digits.len() {
            format!("{}{}", digits, "0".repeat(point as usize - digits.len()))
        } else {
            format!(
                "{}.{}",
                &digits[..point as usize],
                &digits[point as usize..]
            )
        }
    } else {
        let exp = point - 1;
        let fraction = if digits.len() > 1 {
            format!(".{}", &digits[1..])
        } else {
            String::new()
        };
        format!(
            "{}{}e{}{exp}",
            &digits[..1],
            fraction,
            if exp >= 0 { "+" } else { "" }
        )
    };
    format!("{}{body}", if n < 0.0 { "-" } else { "" })
}
fn equal(a: &Value, b: &Value) -> bool {
    canonical(a) == canonical(b)
}
fn digest(v: &Value) -> String {
    format!("sha256:{:x}", Sha256::digest(canonical(v)))
}
fn bounded(v: &Value, depth: usize) -> Checked<()> {
    ensure(depth <= 128)?;
    match v {
        Value::Object(m) => {
            for v in m.values() {
                bounded_depth(v, depth + 1)?;
            }
        }
        Value::Array(a) => {
            for v in a {
                bounded_depth(v, depth + 1)?;
            }
        }
        _ => {}
    }
    ensure(canonical(v).len() <= MAX_BYTES)
}
fn bounded_depth(v: &Value, depth: usize) -> Checked<()> {
    ensure(depth <= 128)?;
    match v {
        Value::Object(m) => {
            for v in m.values() {
                bounded_depth(v, depth + 1)?;
            }
        }
        Value::Array(a) => {
            for v in a {
                bounded_depth(v, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

// Deserialize before maps erase duplicate keys, including escaped-key aliases.
// serde_json rejects invalid UTF-8, unpaired surrogates, nonfinite numbers and
// trailing tokens. This seed adds a fixed recursive depth refusal.
struct Strict(usize);
impl<'de> DeserializeSeed<'de> for Strict {
    type Value = Value;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        if self.0 > 128 {
            return Err(de::Error::custom("JSON depth"));
        }
        // Read the lexical token, not serde's feature-dependent private Number
        // map. Real objects with that key remain objects, never numeric tags.
        let raw = <Box<serde_json::value::RawValue> as serde::Deserialize>::deserialize(d)?;
        let text = raw.get();
        if matches!(text.as_bytes().first(), Some(b'-' | b'0'..=b'9')) {
            let n = text.parse::<f64>().map_err(de::Error::custom)?;
            return self.visit_f64(n);
        }
        let mut d = serde_json::Deserializer::from_str(text);
        d.disable_recursion_limit();
        serde::Deserializer::deserialize_any(&mut d, self).map_err(de::Error::custom)
    }
}
impl<'de> Visitor<'de> for Strict {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("bounded strict JSON")
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E: de::Error>(self, b: bool) -> Result<Value, E> {
        Ok(b.into())
    }
    fn visit_str<E: de::Error>(self, s: &str) -> Result<Value, E> {
        Ok(s.into())
    }
    fn visit_string<E: de::Error>(self, s: String) -> Result<Value, E> {
        Ok(s.into())
    }
    fn visit_i64<E: de::Error>(self, n: i64) -> Result<Value, E> {
        self.visit_f64(n as f64)
    }
    fn visit_u64<E: de::Error>(self, n: u64) -> Result<Value, E> {
        self.visit_f64(n as f64)
    }
    fn visit_f64<E: de::Error>(self, n: f64) -> Result<Value, E> {
        serde_json::Number::from_f64(n)
            .map(Value::Number)
            .ok_or_else(|| de::Error::custom("finite number"))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Value, A::Error> {
        let mut result = Vec::new();
        while let Some(v) = a.next_element_seed(Strict(self.0 + 1))? {
            result.push(v);
        }
        Ok(Value::Array(result))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Value, A::Error> {
        let mut result = Map::new();
        while let Some(k) = a.next_key::<String>()? {
            if result.contains_key(&k) {
                return Err(de::Error::custom("duplicate key"));
            }
            result.insert(k, a.next_value_seed(Strict(self.0 + 1))?);
        }
        Ok(Value::Object(result))
    }
}
fn decode(bytes: &[u8]) -> Checked<Value> {
    ensure(bytes.len() <= MAX_BYTES)?;
    let mut d = serde_json::Deserializer::from_slice(bytes);
    // Strict checks value depth before descent. serde_json's container-count
    // limit otherwise rejects a valid depth-128 leaf one level too early.
    d.disable_recursion_limit();
    let v = Strict(0).deserialize(&mut d).map_err(|_| CapsuleError)?;
    d.end().map_err(|_| CapsuleError)?;
    bounded(&v, 0)?;
    Ok(v)
}
