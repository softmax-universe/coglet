//! Offline recording adapter for the real WatchesLoop; never an action executor.
use coglet_fast_loop::watches::{Expr, Law, Rules, Step, Watch, WatchesLoop};
use coglet_fast_loop::{Budget, Command, Config, Controller, Exhausted};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{Read, Write};

const MAX_INPUT: usize = 1_048_576;
const MAX_RECORDS: usize = 256;
const MAX_RULES: usize = 32;
const MAX_PROGRAM: usize = 32;
const MAX_OUTPUT: usize = 8_388_608;
const MAX_STORAGE: usize = 4_194_304;
const ID: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const ROUTER: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const PATH: &str = "/data/law-replay.json";
const KIND: &str = "replay.observation";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recording {
    version: u8,
    trusted_rules: TrustedRules,
    records: Vec<Record>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustedRules {
    pinned_laws: Vec<Law>,
    pinned_watches: Vec<Watch>,
    writable_verbs: Vec<String>,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Record {
    Observe { observation: Value },
    Mutate { step: Step },
}

// No ordinary plan, fallback, inbox replies or provider integration. Only watches
// can request a plan; the Host records that request without sending it anywhere.
struct Idle;
impl Controller for Idle {
    type Plan = Value;
    type Obs = Value;
    fn observation_kind(&self) -> &str {
        KIND
    }
    fn parse_observation(&self, p: &Value) -> Option<Value> {
        Some(p.clone())
    }
    fn is_terminal(&self, _: &Value) -> bool {
        false
    }
    fn decide(
        &self,
        _: &Value,
        _: Option<&mut Value>,
        b: &mut Budget,
    ) -> Result<Option<Command>, Exhausted> {
        b.charge(1)?;
        Ok(None)
    }
    fn fallback(&self, _: &Value) -> Option<Command> {
        None
    }
    fn wants_plan(&self, _: &Value, _: Option<&Value>) -> bool {
        false
    }
    fn plan_request(&self, o: &Value) -> Map<String, Value> {
        Map::from_iter([("prompt".into(), serde_json::to_string(o).unwrap().into())])
    }
    fn parse_plan(&self, _: &Value) -> Option<Value> {
        None
    }
    fn plan_finished(&self, _: &Value, _: &Value) -> bool {
        false
    }
}

#[derive(Default)]
struct Recorder {
    files: BTreeMap<String, Vec<u8>>,
    calls: Vec<Value>,
    call_bytes: usize,
    index: usize,
    fault: Option<String>,
}
impl Recorder {
    fn fail(&mut self, message: &str) -> i32 {
        self.fault = Some(message.into());
        1
    }
}
impl Host for Recorder {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        let (schema, label) = match op {
            Operation::Emit => ("common::action", "proposed_action"),
            Operation::Llm => ("abi::llm-request", "model_request"),
            Operation::Log => ("abi::log-entry", "journal"),
            _ => return self.fail("unexpected host operation"),
        };
        if self.calls.len() >= 4096 || bytes.len() > MAX_OUTPUT - self.call_bytes {
            return self.fail("host recording limit exceeded");
        }
        let value: Value = match coglet_types::decode_typed(schema, bytes) {
            Ok(value) => value,
            Err(_) => return self.fail("invalid host record"),
        };
        // WatchesLoop journals evaluation failures rather than returning them.
        // Treat those as a failed replay, not as a successful partial report.
        if op == Operation::Log && value["fields"]["reason"] == "rules:error" {
            return self.fail("rule evaluation failed");
        }
        self.call_bytes += bytes.len();
        self.calls
            .push(json!({"record":self.index,"kind":label,"value":value}));
        0
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).cloned())
    }
    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        let offset = usize::try_from(offset).map_err(|_| HostError::InvalidArgument)?;
        Ok(self.files.get(path).map(|v| {
            v.get(offset..)
                .unwrap_or_default()
                .iter()
                .take(limit)
                .copied()
                .collect()
        }))
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        if path != PATH && path != format!("{PATH}.rules") {
            return Err(HostError::InvalidArgument);
        }
        let other: usize = self
            .files
            .iter()
            .filter(|(p, _)| p.as_str() != path)
            .map(|(_, b)| b.len())
            .sum();
        if bytes.len() > MAX_STORAGE - other {
            return Err(HostError::InvalidArgument);
        }
        self.files.insert(path.into(), bytes.into());
        Ok(())
    }
}

// Validate the entire caller recording before constructing a loop. Limits are
// example-local, not changes to guest ABI or the trusted SDK's rule semantics.
fn check_json(v: &Value, depth: usize, nodes: &mut usize) -> Result<(), String> {
    *nodes += 1;
    if depth > 32 || *nodes > 32768 {
        return Err("JSON depth/node limit exceeded".into());
    }
    match v {
        Value::String(s) if s.len() > 4096 => return Err("string limit exceeded".into()),
        Value::Number(n) if !n.is_i64() && !n.is_u64() => return Err("integers only".into()),
        Value::Array(a) => {
            if a.len() > 1024 {
                return Err("array limit exceeded".into());
            }
            for v in a {
                check_json(v, depth + 1, nodes)?;
            }
        }
        Value::Object(m) => {
            if m.len() > 128 || m.keys().any(|k| k.len() > 256) {
                return Err("object limit exceeded".into());
            }
            for v in m.values() {
                check_json(v, depth + 1, nodes)?;
            }
        }
        _ => (),
    }
    Ok(())
}
fn name(s: &str) -> Result<(), String> {
    if s.is_empty() || s.len() > 64 || s.chars().any(char::is_control) {
        Err("invalid rule name".into())
    } else {
        Ok(())
    }
}
fn expr(e: &Expr) -> Result<(), String> {
    match e {
        Expr::Call { .. } => return Err("this replay has no host kernels".into()),
        Expr::Read { pointer } | Expr::Item { pointer } => {
            if !pointer.is_empty() && !pointer.starts_with('/') {
                return Err("invalid JSON pointer".into());
            }
        }
        Expr::Not { expr: e } | Expr::Count { list: e } | Expr::Changed { expr: e } => expr(e)?,
        Expr::All { exprs } | Expr::Any { exprs } => {
            for e in exprs {
                expr(e)?;
            }
        }
        Expr::Eq { left, right } | Expr::Lt { left, right } => {
            expr(left)?;
            expr(right)?;
        }
        Expr::Some { list, predicate } | Expr::Filter { list, predicate } => {
            expr(list)?;
            expr(predicate)?;
        }
        Expr::MinBy { list, key } => {
            expr(list)?;
            expr(key)?;
        }
        _ => (),
    }
    Ok(())
}
fn watch(w: &Watch) -> Result<(), String> {
    name(&w.name)?;
    if w.every == 0 || w.every > 1_000_000 || w.epsilon > 1000 {
        return Err("invalid watch interval/epsilon".into());
    }
    expr(&w.expr)
}
fn law(l: &Law) -> Result<(), String> {
    name(&l.name)?;
    expr(&l.watch)?;
    if let Some(e) = &l.until {
        expr(e)?;
    }
    if l.program.is_empty() || l.program.len() > MAX_PROGRAM {
        return Err("law program limit exceeded".into());
    }
    for s in &l.program {
        step(s)?;
    }
    Ok(())
}
fn step(s: &Step) -> Result<(), String> {
    match s {
        Step::Act { capability, .. } => {
            // Same capability-name grammar as spec/conventions.md, no grants implied.
            let parts: Vec<_> = capability.split('.').collect();
            if parts.len() != 2
                || parts.iter().any(|p| {
                    p.is_empty()
                        || p.len() > 32
                        || !p.as_bytes()[0].is_ascii_lowercase()
                        || !p
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                })
            {
                return Err("invalid action capability".into());
            }
            Ok(())
        }
        Step::Watch { watch: w } => watch(w),
        Step::Law { law: l } => law(l),
        Step::Unwatch { name: n } | Step::Unlaw { name: n } => name(n),
    }
}
fn validate(r: &Recording) -> Result<(), String> {
    if r.version != 1 || r.records.is_empty() || r.records.len() > MAX_RECORDS {
        return Err("invalid version or record count".into());
    }
    let t = &r.trusted_rules;
    if t.pinned_laws.len() + t.pinned_watches.len() > MAX_RULES {
        return Err("pinned rule limit exceeded".into());
    }
    let mut names = BTreeSet::new();
    for l in &t.pinned_laws {
        law(l)?;
        if !names.insert(("law", &l.name)) {
            return Err("duplicate pinned law".into());
        }
    }
    for w in &t.pinned_watches {
        watch(w)?;
        if !names.insert(("watch", &w.name)) {
            return Err("duplicate pinned watch".into());
        }
    }
    let mut verbs = BTreeSet::new();
    for v in &t.writable_verbs {
        if !matches!(v.as_str(), "watch" | "unwatch" | "law" | "unlaw") || !verbs.insert(v) {
            return Err("invalid/duplicate writable verb".into());
        }
    }
    for record in &r.records {
        match record {
            Record::Observe { observation } if !observation.is_object() => {
                return Err("observation must be an object".into());
            }
            Record::Mutate {
                step: Step::Act { .. },
            } => return Err("recorded mutation must be a rule change".into()),
            Record::Mutate { step: s } => step(s)?,
            _ => (),
        }
    }
    Ok(())
}
// Recursively sort even when a downstream crate enables serde_json/preserve_order.
fn canonical(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.into_iter()
                .map(|(k, v)| (k, canonical(v)))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.into_iter().map(canonical).collect()),
        v => v,
    }
}
// Parse without losing duplicate-key evidence (including open observation/args maps).
struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct JsonVisitor;
        impl<'de> Visitor<'de> for JsonVisitor {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("unique-key JSON")
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Unique, E> {
                Err(E::custom("integers only"))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
                let mut values = Vec::new();
                while let Some(Unique(v)) = a.next_element()? {
                    values.push(v);
                }
                Ok(Unique(Value::Array(values)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
                let mut values = Map::new();
                while let Some(key) = a.next_key::<String>()? {
                    if values.contains_key(&key) {
                        return Err(de::Error::custom("duplicate JSON key"));
                    }
                    let Unique(v) = a.next_value()?;
                    values.insert(key, v);
                }
                Ok(Unique(Value::Object(values)))
            }
        }
        d.deserialize_any(JsonVisitor)
    }
}
fn object(v: &Value) -> Result<(), String> {
    if v.is_object() {
        Ok(())
    } else {
        Err("named JSON object required".into())
    }
}
fn declaration_shapes(v: &Value) -> Result<(), String> {
    object(v)?;
    // Law and Watch structs support serde positional sequences internally; the
    // recording format intentionally admits named objects only, at every nesting.
    if let Some(program) = v.get("program").and_then(Value::as_array) {
        for s in program {
            mutation_shapes(s)?;
        }
    }
    Ok(())
}
fn mutation_shapes(v: &Value) -> Result<(), String> {
    object(v)?;
    for key in ["law", "watch"] {
        if let Some(d) = v.get(key) {
            declaration_shapes(d)?;
        }
    }
    Ok(())
}
fn recording_shapes(v: &Value) -> Result<(), String> {
    object(v)?;
    object(&v["trusted_rules"])?;
    for key in ["pinned_laws", "pinned_watches"] {
        if let Some(a) = v["trusted_rules"][key].as_array() {
            for d in a {
                declaration_shapes(d)?;
            }
        }
    }
    if let Some(a) = v["records"].as_array() {
        for r in a {
            object(r)?;
            if let Some(s) = r.get("step") {
                mutation_shapes(s)?;
            }
        }
    }
    Ok(())
}
fn replay(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() > MAX_INPUT {
        return Err("input byte limit exceeded".into());
    }
    let Unique(raw) = serde_json::from_slice(bytes).map_err(|e| format!("invalid JSON: {e}"))?;
    check_json(&raw, 0, &mut 0)?;
    recording_shapes(&raw)?;
    let recording: Recording =
        serde_json::from_value(raw).map_err(|e| format!("invalid recording: {e}"))?;
    validate(&recording)?;
    let driver = WatchesLoop {
        controller: Idle,
        config: Config {
            coglet: ID.into(),
            llm_sender: ROUTER.into(),
            route: "offline-recording".into(),
            tick_budget: 100_000,
            plan_ttl_ticks: 100,
            plan_timeout_ticks: 100,
            backoff_ticks: 0,
            action_deadline_us: 1000,
            state_path: PATH.into(),
        },
        rules: Rules {
            pinned_laws: recording.trusted_rules.pinned_laws,
            pinned_watches: recording.trusted_rules.pinned_watches,
            writable_verbs: recording.trusted_rules.writable_verbs,
        },
        kernels: (),
    };
    let mut host = Recorder::default();
    let mut mutations = Vec::new();
    for (i, record) in recording.records.iter().enumerate() {
        host.index = i;
        let n = i as u64 + 1;
        let mut ctx = Context::new(&mut host, n, n, 7);
        match record {
            Record::Observe { observation } => {
                let event: Event = serde_json::from_value(json!({
                    "source":ID,"kind":KIND,"seq":n,"logical_time":n,
                    "correlation_id":"0123456789abcdef0123456789abcdef", "payload":observation
                }))
                .map_err(|e| format!("invalid observation: {e}"))?;
                driver
                    .wake(&mut ctx, &[event])
                    .map_err(|e| format!("wake: {e:?}"))?;
            }
            Record::Mutate { step } => {
                let result = driver
                    .apply_step(&mut ctx, step)
                    .map_err(|e| format!("mutation: {e:?}"))?;
                mutations.push(json!({"record":i,"step":step,"accepted":result.is_ok(),"refusal":result.err()}));
            }
        }
        if let Some(error) = &host.fault {
            return Err(error.clone());
        }
    }
    let n = recording.records.len() as u64 + 1;
    let state = driver
        .load(&mut Context::new(&mut host, n, n, 7))
        .map_err(|e| format!("load: {e:?}"))?;
    let digest = state.digest().map_err(|e| format!("digest: {e:?}"))?;
    let report = canonical(json!({
        "version":1,"mode":"offline_proposals_only","records":recording.records.len(),
        "host_records":host.calls,"mutations":mutations,
        "final_digest":digest,"final_state":state
    }));
    let mut out = serde_json::to_vec(&report).map_err(|e| e.to_string())?;
    if out.len() >= MAX_OUTPUT {
        return Err("report byte limit exceeded".into());
    }
    out.push(b'\n');
    Ok(out)
}
fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("usage: law_replay RECORDING.json")?;
    if args.next().is_some() {
        return Err("usage: law_replay RECORDING.json".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| format!("open: {e}"))?
        .take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("read: {e}"))?;
    // Do not write even a header until all validation, execution and encoding succeed.
    let report = replay(&bytes)?;
    std::io::stdout()
        .lock()
        .write_all(&report)
        .map_err(|e| format!("stdout: {e}"))
}
fn main() {
    if let Err(error) = run() {
        eprintln!("law_replay: {error}");
        std::process::exit(1);
    }
}
