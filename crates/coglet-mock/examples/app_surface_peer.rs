//! Runtime-side mock peer for the live `SoftmaxAppSurface` wire proof.
//!
//! `app_surface_peer <unix-socket-path>` connects to ONE private Unix socket, plays the
//! runtime side of surface 0.2 (hello_reply 0.1, then 0.2 frames), verifies the app's
//! capabilities and grants against the pinned catalog, and then executes JSON-line
//! commands from stdin. Every validated incoming frame is printed as one JSON line.
//! Any malformed frame/command, EOF, mismatch or silence over 3 s exits non-zero.
//! No reconnect, no other endpoint, no grant is ever invented: grants come from the app.
//!
//! stdin commands (<= 64 KiB, unknown and duplicate keys refused at every depth;
//! `operation` is the FULL catalog name, e.g. `softmax.app.navigate`; `id` is 32 lowercase hex):
//!   {"kind":"act","operation":..,"args":{..},"id":..}   {"kind":"read",..same..}
//!   {"kind":"retry","id":..} (re-sends the EXACT stored act bytes)   {"kind":"close"}
//!   {"kind":"wrong_epoch","id":..} fixed foundation set_focus, epoch+1; MUST be refused
//!   {"kind":"wrong_schema","id":..} fixed set_focus with one extra key; MUST be refused
//! `close` waits until every retained command is answered (accept+outcome / read_reply);
//! a command unanswered after 6 s local time fails the peer. stdout is drained by a bounded
//! writer thread: a stalled consumer fails the peer closed instead of stalling the socket loop.
//! Defaults to the unchanged nine-operation views/focus proof. Optional `controls`
//! adds ordinary invoke/control_changed. `settings_safety` adds the separate sensitive
//! entry and set_setting; its lease is absent unless `sensitive_resource` is explicit.
//! The peer checks exact inventories and rejects unexpected extra authority. Without
//! the sensitive lease, invoke_sensitive remains a refusal-only negative control.

use coglet_surface_rust::codec::to_profile;
use coglet_surface_rust::transport::{FrameDecoder, write_frame};
use coglet_types::Value;
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel};
use std::time::{Duration, Instant};

const CATALOG: &[u8] = include_bytes!("../../../apps/softmax-mac/Surface/catalog.v1.json");
const PIN: &str = "c8f4f18356dabc47996b520fff2d8a3190de2fb61fd02fea227b1f31cfdd4e5f";
const ENTRY: &str = "softmax.app";
const RESOURCE: &str = "softmax.app_control";
const SENSITIVE: &str = "softmax.app.invoke_sensitive";
const S01: &str = "surface::surface-message";
const S02: &str = "surface02::s02-surface-message";
/// The foundation subset of the pinned catalog: the ONLY operations this peer expects, grants or
/// sends. Everything else in the catalog is deferred (and kept pinned for grammar validation).
const FOUNDATION_EVENTS: [&str; 3] = [
    "softmax.app.focus_changed",
    "softmax.app.view_changed",
    "softmax.app.window_changed",
];
const FOUNDATION_READS: [&str; 2] = ["softmax.app.controls", "softmax.app.state"];
const FOUNDATION_ACTIONS: [&str; 4] = [
    "softmax.app.close_window",
    "softmax.app.navigate",
    "softmax.app.open_window",
    "softmax.app.set_focus",
];
const MAX_LINE: usize = 64 * 1024;
/// Test-peer lifetime cap on retained commands (acts are kept for exact replay, completed reads
/// are kept as evidence; nothing is ever evicted). 256 covers the native wire test's inventory
/// (>= 75 loop commands, ~95 expected, + readiness reads <= 64 + original ~20) with headroom and
/// stays small and fixed. This is a runtime-side TEST peer only, not a production runtime bound.
const MAX_RETAINED: usize = 256;
const MAX_QUEUE: usize = 128;
const DEADLINE_AHEAD_US: u64 = 5_000_000;
const HEALTH_EVERY: Duration = Duration::from_millis(500);
const SILENCE: Duration = Duration::from_secs(3);
const WRITE_STALL: Duration = Duration::from_secs(1);
const PENDING_WINDOW: Duration = Duration::from_secs(6);
const STDOUT_QUEUE: usize = 512;
const STDOUT_DRAIN: Duration = Duration::from_secs(2);

fn owner() -> String {
    format!("coglet:{}", "b".repeat(64))
}

// Use the workspace's existing SHA-256 implementation, not proof-local crypto.
fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(data))
}

// ------------------------------------------------------------------ JSON / CBOR bridge
/// Explicit conversion: integers only as u64 or i64, text keys only, no floats/bytes/tags.
fn to_json(v: &Value) -> Result<Json, String> {
    Ok(match v {
        Value::Null => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Text(t) => Json::String(t.clone()),
        Value::Integer(i) => {
            let n = i128::from(*i);
            if let Ok(u) = u64::try_from(n) {
                Json::Number(u.into())
            } else if let Ok(s) = i64::try_from(n) {
                Json::Number(s.into())
            } else {
                return Err("integer outside u64/i64".into());
            }
        }
        Value::Array(a) => Json::Array(a.iter().map(to_json).collect::<Result<_, _>>()?),
        Value::Map(m) => {
            let mut o = serde_json::Map::new();
            for (k, x) in m {
                let Value::Text(k) = k else {
                    return Err("non-text map key".into());
                };
                if o.insert(k.clone(), to_json(x)?).is_some() {
                    return Err("duplicate map key".into());
                }
            }
            Json::Object(o)
        }
        _ => return Err("unsupported CBOR value".into()),
    })
}

fn encode_msg(rule: &str, msg: &Json) -> Result<Vec<u8>, String> {
    coglet_types::encode(rule, &to_profile(msg)?)
}
fn get<'a>(j: &'a Json, k: &str) -> Result<&'a Json, String> {
    j.get(k).ok_or_else(|| format!("missing `{k}`"))
}
fn text<'a>(j: &'a Json, k: &str) -> Result<&'a str, String> {
    get(j, k)?
        .as_str()
        .ok_or_else(|| format!("`{k}` is not text"))
}
fn uint(j: &Json, k: &str) -> Result<u64, String> {
    get(j, k)?
        .as_u64()
        .ok_or_else(|| format!("`{k}` is not a u64"))
}
fn is_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

// ------------------------------------------------------------------ pinned catalog
struct Op {
    direction: String,
    entry: String,
    input: String,
    output: Option<String>,
    resources: Vec<String>,
}
struct Catalog {
    profile: String,
    sensitive_resource: bool,
    ops: BTreeMap<String, Op>,
    rules: String,
    schemas: BTreeMap<String, String>,
}
impl Catalog {
    fn load() -> Result<Self, String> {
        if sha256_hex(CATALOG) != PIN {
            return Err("catalog sha256 does not match the pin".into());
        }
        let j: Json = serde_json::from_slice(CATALOG).map_err(|e| e.to_string())?;
        let strings = |v: &Json| -> Result<Vec<String>, String> {
            v.as_array()
                .ok_or("not an array")?
                .iter()
                .map(|s| s.as_str().map(str::to_owned).ok_or("not text".to_owned()))
                .collect()
        };
        let mut ops = BTreeMap::new();
        for (name, o) in j["operations"].as_object().ok_or("catalog operations")? {
            ops.insert(
                name.clone(),
                Op {
                    direction: text(o, "direction")?.into(),
                    entry: text(o, "entry")?.into(),
                    input: text(o, "input")?.into(),
                    output: o.get("output").and_then(Json::as_str).map(str::to_owned),
                    resources: strings(get(o, "resources")?)?,
                },
            );
        }
        let schemas: BTreeMap<String, String> = j["schemas"]
            .as_object()
            .ok_or("catalog schemas")?
            .iter()
            .map(|(k, v)| Ok((k.clone(), v.as_str().ok_or("schema rule")?.to_owned())))
            .collect::<Result<_, String>>()?;
        let c = Catalog {
            profile: "views_focus".into(),
            sensitive_resource: false,
            ops,
            rules: serde_json::to_string(&j["rules"]).map_err(|e| e.to_string())?,
            schemas,
        };
        for o in c.ops.values() {
            for uri in std::iter::once(&o.input).chain(o.output.iter()) {
                if !c.schemas.contains_key(uri) {
                    return Err(format!("catalog schema URI {uri} has no rule"));
                }
            }
        }
        Ok(c)
    }
    /// Validate a JSON value (integer profile enforced) against a catalog schema URI.
    fn check(&self, uri: &str, v: &Json) -> Result<(), String> {
        let rule = self.schemas.get(uri).ok_or("unknown schema URI")?;
        coglet_types::validate_with_schema(&self.rules, rule, &to_profile(v)?)
    }
    /// Foundation operations of the `softmax.app` entry with a direction (sorted). Selected from the
    /// fixed foundation lists; each must exist in the pinned catalog with that direction.
    fn ordinary(&self, direction: &str) -> Vec<String> {
        let sel: &[&str] = match direction {
            "event" => &FOUNDATION_EVENTS,
            "read" => &FOUNDATION_READS,
            "action" => &FOUNDATION_ACTIONS,
            _ => &[],
        };
        let mut selected = sel.to_vec();
        if self.profile != "views_focus" {
            if direction == "event" {
                selected.push("softmax.app.control_changed");
            }
            if direction == "action" {
                selected.push("softmax.app.invoke");
            }
        }
        if self.profile == "settings_safety" && direction == "action" {
            selected.push("softmax.app.set_setting");
        }
        let mut v: Vec<String> = selected
            .iter()
            .filter(|n| {
                self.ops
                    .get(**n)
                    .is_some_and(|o| o.entry == ENTRY && o.direction == direction)
            })
            .map(|n| n.to_string())
            .collect();
        v.sort();
        v
    }
    fn is_foundation(&self, name: &str) -> bool {
        ["event", "read", "action"]
            .iter()
            .any(|d| self.ordinary(d).iter().any(|n| n == name))
    }
    fn configure(mut self, profile: &str, sensitive_resource: bool) -> Result<Self, String> {
        if !["views_focus", "controls", "settings_safety"].contains(&profile)
            || (sensitive_resource && profile != "settings_safety")
        {
            return Err("invalid proof profile/resource combination".into());
        }
        self.profile = profile.into();
        self.sensitive_resource = sensitive_resource;
        Ok(self)
    }
    fn granted_operations(&self) -> BTreeSet<String> {
        let mut names: BTreeSet<String> = ["event", "read", "action"]
            .iter()
            .flat_map(|d| self.ordinary(d))
            .collect();
        if self.profile == "settings_safety" {
            names.insert(SENSITIVE.into());
        }
        names
    }
    fn expected_capabilities(&self) -> Json {
        let mut entries = vec![self.expected_caps_entry()];
        if self.profile == "settings_safety" {
            entries.push(
                json!({"name": "softmax.app_sensitive", "events": [], "reads": [],
                "actions": [SENSITIVE], "exclusive": ["softmax.app_sensitive_control"],
                "schemas": {SENSITIVE: self.schema_uri(SENSITIVE)}}),
            );
        }
        json!(entries)
    }
    fn schema_uri(&self, op: &str) -> &str {
        let o = &self.ops[op];
        if o.direction == "read" {
            o.output.as_deref().unwrap_or(&o.input)
        } else {
            &o.input
        }
    }
    fn expected_caps_entry(&self) -> Json {
        let all: Vec<String> = ["event", "read", "action"]
            .iter()
            .flat_map(|d| self.ordinary(d))
            .collect();
        let exclusive: BTreeSet<&String> =
            all.iter().flat_map(|n| &self.ops[n].resources).collect();
        let schemas: serde_json::Map<String, Json> = all
            .iter()
            .map(|n| (n.clone(), json!(self.schema_uri(n))))
            .collect();
        json!({"name": ENTRY, "events": self.ordinary("event"), "reads": self.ordinary("read"),
               "actions": self.ordinary("action"), "exclusive": exclusive, "schemas": schemas})
    }
    fn resolve(&self, name: &str) -> Result<String, String> {
        // Full catalog names only: the command log must be exact.
        if self.ops.contains_key(name) {
            Ok(name.to_owned())
        } else {
            Err(format!("unknown operation `{name}`"))
        }
    }
}

// ------------------------------------------------------------------ commands
#[derive(Debug, PartialEq)]
enum Cmd {
    Act { op: String, args: Json, id: String },
    Read { op: String, args: Json, id: String },
    Retry { id: String },
    WrongEpoch { id: String },
    WrongSchema { id: String },
    Close,
}

/// Validation-only deserializer that refuses a repeated object key at any depth. It parses
/// independently of `serde_json::Value`, so arbitrary-precision numbers (a private one-key
/// map in serde_json) just visit as a map with a single key.
struct NoDup;
struct NoDupVisitor;
impl<'de> serde::Deserialize<'de> for NoDup {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(NoDupVisitor)
    }
}
impl<'de> serde::de::Visitor<'de> for NoDupVisitor {
    type Value = NoDup;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("any JSON value")
    }
    fn visit_bool<E>(self, _: bool) -> Result<NoDup, E> {
        Ok(NoDup)
    }
    fn visit_i64<E>(self, _: i64) -> Result<NoDup, E> {
        Ok(NoDup)
    }
    fn visit_u64<E>(self, _: u64) -> Result<NoDup, E> {
        Ok(NoDup)
    }
    fn visit_f64<E>(self, _: f64) -> Result<NoDup, E> {
        Ok(NoDup)
    }
    fn visit_str<E>(self, _: &str) -> Result<NoDup, E> {
        Ok(NoDup)
    }
    fn visit_unit<E>(self) -> Result<NoDup, E> {
        Ok(NoDup)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut a: A) -> Result<NoDup, A::Error> {
        while a.next_element::<NoDup>()?.is_some() {}
        Ok(NoDup)
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut a: A) -> Result<NoDup, A::Error> {
        let mut seen = BTreeSet::new();
        while let Some(k) = a.next_key::<String>()? {
            if !seen.insert(k.clone()) {
                return Err(serde::de::Error::custom(format!("duplicate key `{k}`")));
            }
            a.next_value::<NoDup>()?;
        }
        Ok(NoDup)
    }
}

fn parse_cmd(line: &[u8]) -> Result<Cmd, String> {
    if line.len() > MAX_LINE {
        return Err("command line over 64 KiB".into());
    }
    let mut de = serde_json::Deserializer::from_slice(line);
    serde::Deserialize::deserialize(&mut de)
        .map(|_: NoDup| ())
        .map_err(|e| format!("bad command JSON: {e}"))?;
    de.end().map_err(|e| format!("bad command JSON: {e}"))?;
    let j: Json = serde_json::from_slice(line).map_err(|e| format!("bad command JSON: {e}"))?;
    let obj = j.as_object().ok_or("command must be an object")?;
    let allowed: &[&str] = match text(&j, "kind")? {
        "act" | "read" => &["kind", "operation", "args", "id"],
        "retry" | "wrong_epoch" | "wrong_schema" => &["kind", "id"],
        "close" => &["kind"],
        k => return Err(format!("unknown command kind `{k}`")),
    };
    if let Some(k) = obj.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!("unknown command key `{k}`"));
    }
    if obj.len() != allowed.len() {
        return Err("command has missing keys".into());
    }
    let kind = text(&j, "kind")?;
    if kind == "close" {
        return Ok(Cmd::Close);
    }
    let id = text(&j, "id")?.to_owned();
    if !is_id(&id) {
        return Err("id must be 32 lowercase hex".into());
    }
    if kind == "retry" {
        return Ok(Cmd::Retry { id });
    }
    if kind == "wrong_epoch" {
        return Ok(Cmd::WrongEpoch { id });
    }
    if kind == "wrong_schema" {
        return Ok(Cmd::WrongSchema { id });
    }
    let (op, args) = (text(&j, "operation")?.to_owned(), get(&j, "args")?.clone());
    if !args.is_object() {
        return Err("args must be an object".into());
    }
    Ok(if kind == "act" {
        Cmd::Act { op, args, id }
    } else {
        Cmd::Read { op, args, id }
    })
}

/// Reads commands (one JSON line each) until `close`, EOF or error; never blocks the socket loop.
fn read_commands(mut input: impl BufRead, tx: SyncSender<Result<Cmd, String>>) {
    loop {
        let mut line = Vec::new();
        let n = (&mut input)
            .take(MAX_LINE as u64 + 2)
            .read_until(b'\n', &mut line);
        let res = match n {
            Err(e) => Err(format!("stdin: {e}")),
            Ok(0) => Err("stdin EOF without close".into()),
            Ok(_) if line.last() != Some(&b'\n') => Err(if line.len() > MAX_LINE {
                "command line over 64 KiB"
            } else {
                "stdin EOF inside command"
            }
            .into()),
            Ok(_) => parse_cmd(&line[..line.len() - 1]),
        };
        let stop = !matches!(
            res,
            Ok(Cmd::Act { .. }
                | Cmd::Read { .. }
                | Cmd::Retry { .. }
                | Cmd::WrongEpoch { .. }
                | Cmd::WrongSchema { .. })
        );
        if tx.send(res).is_err() || stop {
            return;
        }
    }
}

// ------------------------------------------------------------------ peer state machine
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    AwaitHello,
    AwaitCaps,
    AwaitGrants,
    Ready,
}
struct Retained {
    op: String,
    is_read: bool,
    negative: bool,
    raw: Vec<u8>,
    retries: u32,
    accepts: u32,
    finals: u32,
    required_finals: u32,
    sent_at: Instant,
    accepted: Option<bool>,
    accept_body: Option<Json>,
    first_final: Option<Json>,
}
impl Retained {
    /// Pending duplicate actions repeat acceptance but share one eventual outcome.
    /// Only a retry issued after observing completion requires a replayed outcome.
    fn answered(&self) -> bool {
        let sends = self.retries + 1;
        if self.is_read {
            return self.finals >= 1;
        }
        self.accepts >= sends
            && (self.accepted == Some(false) || self.finals >= self.required_finals)
    }
}
struct Incoming {
    json: Json,
    out: Vec<Vec<u8>>,
    fatal: Option<String>,
}
struct Peer {
    cat: Catalog,
    phase: Phase,
    surface: String,
    hello_corr: String,
    hello_clock: u64,
    clock: u64,
    epoch: u64,
    expires: u64,
    granted: BTreeSet<String>,
    retained: BTreeMap<String, Retained>,
    last_seq: Option<u64>,
    last_logical: u64,
    last_revision: u64,
    pending_window: Duration,
    health_clock: u64,
    health_n: u64,
}

impl Peer {
    fn new(cat: Catalog, pending_window: Duration) -> Self {
        Peer {
            cat,
            phase: Phase::AwaitHello,
            surface: String::new(),
            hello_corr: String::new(),
            hello_clock: 0,
            clock: 0,
            epoch: 0,
            expires: 0,
            granted: BTreeSet::new(),
            retained: BTreeMap::new(),
            last_seq: None,
            last_logical: 0,
            last_revision: 0,
            pending_window,
            health_clock: 0,
            health_n: 0,
        }
    }
    fn ready(&self) -> bool {
        self.phase == Phase::Ready
    }
    fn advance_clock(&mut self, c: u64) -> Result<(), String> {
        if c < self.clock {
            return Err("surface clock went backwards".into());
        }
        self.clock = c;
        Ok(())
    }

    /// Validate one incoming frame; returns the line to print and frames to send.
    fn on_frame(&mut self, raw: &[u8]) -> Result<Incoming, String> {
        let rule = if self.phase == Phase::AwaitHello {
            S01
        } else {
            S02
        };
        let msg = to_json(&coglet_types::decode(rule, raw)?)?;
        let (ty, b) = (text(&msg, "type")?.to_owned(), get(&msg, "body")?.clone());
        let (mut out, mut fatal) = (Vec::new(), None);
        match (self.phase, ty.as_str()) {
            (Phase::AwaitHello, "hello") => {
                out.push(self.hello(&b)?);
                self.phase = Phase::AwaitCaps;
            }
            (Phase::AwaitHello, t) => return Err(format!("first frame must be hello, got {t}")),
            (_, "health") => self.advance_clock(uint(&b, "clock")?)?,
            (_, "error") => fatal = Some(format!("surface sent error: {b}")),
            (Phase::AwaitCaps, "capabilities") => {
                self.caps(&b)?;
                self.phase = Phase::AwaitGrants;
            }
            (Phase::AwaitGrants, "grants") => {
                self.grants(&b)?;
                self.phase = Phase::Ready;
            }
            (Phase::Ready, "event") => self.event(&b)?,
            (Phase::Ready, "accept") => self.accept(&b)?,
            (Phase::Ready, "read_reply") => self.read_reply(&b)?,
            (p, t) => return Err(format!("{t} is invalid in phase {p:?}")),
        }
        Ok(Incoming {
            json: msg,
            out,
            fatal,
        })
    }

    fn hello(&mut self, b: &Json) -> Result<Vec<u8>, String> {
        let offered = get(get(b, "offer")?, "versions")?
            .as_array()
            .ok_or("versions")?;
        if !offered.iter().any(|v| v == "0.2") {
            return Err("surface did not offer 0.2".into());
        }
        self.surface = text(b, "surface")?.into();
        self.hello_corr = text(b, "correlation_id")?.into();
        self.hello_clock = uint(b, "clock")?;
        self.clock = self.hello_clock;
        self.health_clock = self.hello_clock;
        // The hello_reply is still decoded by the surface under the 0.1 profile.
        encode_msg(
            S01,
            &json!({"type": "hello_reply", "body": {"selection": {"version": "0.2"}, "correlation_id": self.hello_corr}}),
        )
    }

    fn caps(&mut self, b: &Json) -> Result<(), String> {
        self.advance_clock(uint(b, "clock")?)?;
        if get(b, "entries")? != &self.cat.expected_capabilities() {
            return Err(format!(
                "capabilities differ from the foundation operations: {}",
                get(b, "entries")?
            ));
        }
        Ok(())
    }

    fn grants(&mut self, b: &Json) -> Result<(), String> {
        let entries = get(b, "entries")?.as_array().ok_or("entries")?;
        let [g] = entries.as_slice() else {
            return Err("grants must hold exactly one entry".into());
        };
        if text(g, "coglet")? != owner() {
            return Err("grant owner mismatch".into());
        }
        let mut resources = vec![RESOURCE];
        if self.cat.sensitive_resource {
            resources.push("softmax.app_sensitive_control");
        }
        if get(g, "resources")? != &json!(resources) {
            return Err("grant resources must be exactly [softmax.app_control]".into());
        }
        let ops: Vec<&str> = get(g, "operations")?
            .as_array()
            .ok_or("operations")?
            .iter()
            .map(|o| o.as_str().ok_or("op"))
            .collect::<Result<_, _>>()?;
        let set: BTreeSet<String> = ops.iter().map(|s| s.to_string()).collect();
        let ordinary = self.cat.granted_operations();
        if set.len() != ops.len() || set != ordinary {
            return Err("grant operations are not exactly the foundation operations".into());
        }
        let expires = uint(g, "expires")?;
        if expires <= self.clock {
            return Err("grant already expired".into());
        }
        (self.epoch, self.expires, self.granted) = (uint(b, "epoch")?, expires, set);
        Ok(())
    }

    fn event(&mut self, b: &Json) -> Result<(), String> {
        if text(b, "source")? != self.surface {
            return Err("event source is not the surface".into());
        }
        let seq = uint(b, "seq")?;
        if self.last_seq.is_some_and(|l| seq <= l) {
            return Err("event seq not increasing".into());
        }
        let logical = uint(b, "logical_time")?;
        if logical < self.last_logical {
            return Err("event logical_time went backwards".into());
        }
        self.last_seq = Some(seq);
        self.last_logical = logical;
        let (kind, p) = (text(b, "kind")?, get(b, "payload")?);
        if kind == "action.outcome" {
            return self.outcome(p, text(b, "correlation_id")?);
        }
        match self.cat.ops.get(kind) {
            Some(o)
                if o.direction == "event" && o.entry == ENTRY && self.cat.is_foundation(kind) =>
            {
                self.cat.check(&o.input, p)?;
                if let Some(rev) = p.get("revision").and_then(Json::as_u64) {
                    if rev < self.last_revision {
                        return Err("event revision went backwards".into());
                    }
                    self.last_revision = rev;
                }
                Ok(())
            }
            _ => Err(format!("unexpected event kind `{kind}`")),
        }
    }

    fn outcome(&mut self, p: &Json, event_corr: &str) -> Result<(), String> {
        coglet_types::validate("common::action-outcome", &to_profile(p)?)?;
        let id = text(p, "id")?;
        if text(p, "correlation_id")? != id || event_corr != id {
            return Err("outcome correlation differs from the action".into());
        }
        let r = self
            .retained
            .get_mut(id)
            .filter(|r| !r.is_read)
            .ok_or("outcome for an unknown action")?;
        let status = text(p, "status")?;
        if r.accepted != Some(true) {
            return Err("outcome without a prior accept{accepted:true}".into());
        }
        if r.finals + 1 > r.retries + 1 || r.first_final.as_ref().is_some_and(|f| f != p) {
            return Err("unexpected repeated or changed outcome".into());
        }
        if status == "succeeded" {
            if r.negative {
                return Err("negative authority control unexpectedly succeeded".into());
            }
            let uri = self.cat.ops[&r.op]
                .output
                .as_deref()
                .ok_or("no output schema")?;
            self.cat.check(uri, get(p, "result")?)?;
        }
        r.finals += 1;
        r.first_final.get_or_insert_with(|| p.clone());
        Ok(())
    }

    fn accept(&mut self, b: &Json) -> Result<(), String> {
        let id = text(b, "id")?;
        let r = self
            .retained
            .get_mut(id)
            .filter(|r| !r.is_read)
            .ok_or("accept for an unknown action")?;
        let next = r.accepts + 1;
        if text(b, "correlation_id")? != id || next > r.retries + 1 {
            return Err("accept correlation or count mismatch".into());
        }
        let accepted = get(b, "accepted")?
            .as_bool()
            .ok_or("`accepted` is not a bool")?;
        if r.negative && accepted {
            return Err("negative authority control unexpectedly accepted".into());
        }
        if r.accept_body.as_ref().is_some_and(|prev| prev != b) {
            return Err("repeated accept differs from the first accept".into());
        }
        r.accepts = next;
        r.accepted = Some(accepted);
        r.accept_body.get_or_insert_with(|| b.clone());
        r.sent_at = Instant::now();
        Ok(())
    }

    fn read_reply(&mut self, b: &Json) -> Result<(), String> {
        let id = text(b, "correlation_id")?;
        let r = self
            .retained
            .get_mut(id)
            .filter(|r| r.is_read)
            .ok_or("read_reply for an unknown read")?;
        if r.finals > 0 {
            return Err("duplicate read_reply".into());
        }
        if get(b, "ok")? == &json!(true) {
            let uri = self.cat.ops[&r.op]
                .output
                .as_deref()
                .ok_or("no output schema")?;
            self.cat.check(uri, get(b, "value")?)?;
        }
        r.finals = 1;
        Ok(())
    }

    /// Build the act/read frame (or exact retry bytes) for a stdin command.
    fn command(&mut self, cmd: Cmd) -> Result<Vec<u8>, String> {
        if !self.ready() {
            return Err("commands are refused before capabilities and grants are verified".into());
        }
        let wrong_epoch = matches!(&cmd, Cmd::WrongEpoch { .. });
        let wrong_schema = matches!(&cmd, Cmd::WrongSchema { .. });
        let (op, args, id, is_read) = match cmd {
            Cmd::Retry { id } => {
                let r = self
                    .retained
                    .get_mut(&id)
                    .filter(|r| !r.is_read)
                    .ok_or("retry of an unknown act")?;
                r.retries += 1;
                if r.first_final.is_some() {
                    r.required_finals += 1;
                }
                r.sent_at = Instant::now();
                return Ok(r.raw.clone());
            }
            Cmd::Close => return Err("close is handled by the loop".into()),
            Cmd::Act { op, args, id } => (op, args, id, false),
            Cmd::Read { op, args, id } => (op, args, id, true),
            Cmd::WrongEpoch { id } => (
                "softmax.app.set_focus".to_owned(),
                json!({"window":"settings", "control":"settings.shortcuts.open"}),
                id,
                false,
            ),
            Cmd::WrongSchema { id } => (
                "softmax.app.set_focus".to_owned(),
                json!({"window":"settings", "control":"settings.search", "unexpected":true}),
                id,
                false,
            ),
        };
        if self.retained.len() >= MAX_RETAINED {
            return Err("retained command limit reached".into());
        }
        if self.retained.contains_key(&id) {
            return Err("id already used by a retained command".into());
        }
        let op = self.cat.resolve(&op)?;
        let want = if is_read { "read" } else { "action" };
        if self.cat.ops[&op].direction != want {
            return Err(format!("{op} is not a {want}"));
        }
        let negative = wrong_epoch
            || wrong_schema
            || (!is_read && op == SENSITIVE && !self.cat.sensitive_resource);
        // Deferred operations (invoke, set_setting, control_changed) are refused locally; only the
        // explicit ungranted invoke_sensitive negative control may bypass the grant check.
        if op != SENSITIVE && !self.cat.is_foundation(&op) {
            return Err(format!(
                "{op} is deferred (not a foundation operation); refusing locally"
            ));
        }
        if op != SENSITIVE && (!self.granted.contains(&op) || self.clock >= self.expires) {
            return Err(format!(
                "{op} is not granted (or the grant expired); refusing locally"
            ));
        }
        // Exactly one closed negative case may carry invalid operation args;
        // callers cannot supply its operation, payload or epoch. Normal act/read
        // commands still validate locally and cannot use this as a schema escape.
        if !wrong_schema {
            self.cat.check(&self.cat.ops[&op].input, &args)?;
        }
        let deadline = self
            .clock
            .checked_add(DEADLINE_AHEAD_US)
            .ok_or("deadline overflows u64")?;
        let epoch = if wrong_epoch {
            self.epoch.checked_add(1).ok_or("epoch overflows u64")?
        } else {
            self.epoch
        };
        let body = if is_read {
            json!({"coglet": owner(), "capability": op, "args": args, "grant_epoch": self.epoch,
                   "deadline": deadline, "correlation_id": id})
        } else {
            json!({"grant_epoch": epoch, "action": {"id": id, "coglet": owner(), "capability": op,
                   "args": args, "deadline": deadline, "correlation_id": id}})
        };
        let raw = encode_msg(
            S02,
            &json!({"type": if is_read { "read" } else { "act" }, "body": body}),
        )?;
        self.retained.insert(
            id,
            Retained {
                op,
                is_read,
                negative,
                raw: raw.clone(),
                retries: 0,
                accepts: 0,
                finals: 0,
                required_finals: 1,
                sent_at: Instant::now(),
                accepted: None,
                accept_body: None,
                first_final: None,
            },
        );
        Ok(raw)
    }

    fn unanswered(&self) -> Vec<&str> {
        self.retained
            .iter()
            .filter(|(_, r)| !r.answered())
            .map(|(id, _)| id.as_str())
            .collect()
    }
    /// Fails if any command has had no answer for longer than the pending window.
    fn check_pending(&self, now: Instant) -> Result<(), String> {
        for (id, r) in &self.retained {
            if !r.answered() && now.saturating_duration_since(r.sent_at) > self.pending_window {
                return Err(format!(
                    "no answer to command {id} within {:?}",
                    self.pending_window
                ));
            }
        }
        Ok(())
    }

    /// Health clock: surface hello clock + local elapsed, never decreasing.
    fn health(&mut self, elapsed_us: u64) -> Result<Vec<u8>, String> {
        if self.phase == Phase::AwaitHello {
            return Err("health before hello".into());
        }
        let c = self
            .hello_clock
            .checked_add(elapsed_us)
            .ok_or("health clock overflows u64")?;
        self.health_clock = self.health_clock.max(c);
        self.health_n += 1;
        let corr = format!("ffff{:028x}", self.health_n);
        encode_msg(
            S02,
            &json!({"type": "health", "body": {"state": "ready", "clock": self.health_clock, "pending": 0, "correlation_id": corr}}),
        )
    }
}

// ------------------------------------------------------------------ socket loop
fn enqueue(q: &mut VecDeque<Vec<u8>>, body: &[u8]) -> Result<(), String> {
    if q.len() >= MAX_QUEUE {
        return Err("outgoing queue full".into());
    }
    let mut framed = Vec::new();
    write_frame(&mut framed, body).map_err(|e| e.to_string())?;
    q.push_back(framed);
    Ok(())
}

fn emit(tx: &SyncSender<String>, line: String) -> Result<(), String> {
    tx.try_send(line).map_err(|e| match e {
        TrySendError::Full(_) => "stdout consumer stalled (output queue full)".to_owned(),
        TrySendError::Disconnected(_) => "stdout writer stopped".to_owned(),
    })
}

/// Stdout is owned by a writer thread behind a bounded queue, so a blocked consumer can
/// never stall the socket loop. Clean exit waits (bounded) for the queue to drain; a failure
/// exit waits only briefly and never joins a thread that may be blocked in `write`.
#[cfg(test)]
fn run(
    s: UnixStream,
    cmds: Receiver<Result<Cmd, String>>,
    out: impl Write + Send + 'static,
    pending: Duration,
) -> Result<(), String> {
    run_with_catalog(s, cmds, out, pending, Catalog::load()?)
}

fn run_with_catalog(
    s: UnixStream,
    cmds: Receiver<Result<Cmd, String>>,
    out: impl Write + Send + 'static,
    pending: Duration,
    catalog: Catalog,
) -> Result<(), String> {
    let (tx, rx) = sync_channel::<String>(STDOUT_QUEUE);
    let (done_tx, done_rx) = sync_channel::<Result<(), String>>(1);
    std::thread::spawn(move || {
        let mut out = out;
        let res = rx
            .iter()
            .try_for_each(|l| out.write_all(l.as_bytes()).and_then(|()| out.flush()))
            .map_err(|e| format!("stdout: {e}"));
        let _ = done_tx.send(res);
    });
    let result = run_loop(s, cmds, &tx, pending, catalog);
    drop(tx);
    match result {
        Ok(()) => done_rx
            .recv_timeout(STDOUT_DRAIN)
            .map_err(|_| "stdout consumer stalled at close".to_owned())?,
        Err(m) => {
            let _ = done_rx.recv_timeout(Duration::from_millis(300));
            Err(m)
        }
    }
}

/// Single-owner nonblocking loop: partial writes stay queued, health runs regardless of stdin.
fn run_loop(
    mut s: UnixStream,
    cmds: Receiver<Result<Cmd, String>>,
    out: &SyncSender<String>,
    pending: Duration,
    catalog: Catalog,
) -> Result<(), String> {
    let e = |e: io::Error| e.to_string();
    s.set_nonblocking(true).map_err(e)?;
    let mut peer = Peer::new(catalog, pending);
    let (mut dec, mut q, mut off) = (FrameDecoder::default(), VecDeque::<Vec<u8>>::new(), 0usize);
    let (mut hello_at, mut last_health, mut last_rx) =
        (None::<Instant>, Instant::now(), Instant::now());
    let (mut stalled, mut closing) = (None::<Instant>, false);
    let mut drain_started = None::<Instant>;
    loop {
        if drain_started.is_some_and(|at| at.elapsed() > SILENCE) {
            return Err("close drain timeout: surface did not send EOF".into());
        }
        let mut busy = false;
        let mut buf = [0u8; 16384];
        match s.read(&mut buf) {
            Ok(0) => {
                dec.finish().map_err(e)?;
                if drain_started.is_some() {
                    return Ok(());
                }
                return Err("surface closed the connection".into());
            }
            Ok(n) => {
                busy = true;
                for f in dec.push(&buf[..n]).map_err(e)? {
                    let inc = peer.on_frame(&f)?;
                    emit(
                        out,
                        serde_json::to_string(&inc.json).map_err(|x| x.to_string())? + "\n",
                    )?;
                    if let Some(m) = inc.fatal {
                        return Err(m);
                    }
                    for b in &inc.out {
                        enqueue(&mut q, b)?;
                        hello_at.get_or_insert(Instant::now());
                    }
                    last_rx = Instant::now();
                }
            }
            Err(x)
                if matches!(
                    x.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(x) => return Err(x.to_string()),
        }
        if drain_started.is_none() && last_rx.elapsed() > SILENCE {
            return Err("health timeout: surface silent for 3 s".into());
        }
        peer.check_pending(Instant::now())?;
        if peer.ready() && q.len() < MAX_QUEUE / 2 && !closing {
            match cmds.try_recv() {
                Ok(Ok(Cmd::Close)) => closing = true,
                Ok(Ok(c)) => {
                    enqueue(&mut q, &peer.command(c)?)?;
                    busy = true;
                }
                Ok(Err(m)) => return Err(m),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => return Err("command reader stopped".into()),
            }
        }
        if let Some(t) =
            hello_at.filter(|_| drain_started.is_none() && last_health.elapsed() >= HEALTH_EVERY)
        {
            let micros = u64::try_from(t.elapsed().as_micros()).map_err(|_| "elapsed overflow")?;
            enqueue(&mut q, &peer.health(micros)?)?;
            last_health = Instant::now();
        }
        while let Some(front) = q.front() {
            match s.write(&front[off..]) {
                Ok(0) => return Err("socket write returned 0".into()),
                Ok(n) => {
                    (busy, stalled, off) = (true, None, off + n);
                    if off == front.len() {
                        q.pop_front();
                        off = 0;
                    }
                }
                Err(x) if x.kind() == io::ErrorKind::WouldBlock => {
                    if stalled.get_or_insert_with(Instant::now).elapsed() > WRITE_STALL {
                        return Err("socket write stalled for 1 s".into());
                    }
                    break;
                }
                Err(x) if x.kind() == io::ErrorKind::Interrupted => {}
                Err(x) => return Err(x.to_string()),
            }
        }
        if q.is_empty() {
            stalled = None;
            if closing && peer.unanswered().is_empty() && drain_started.is_none() {
                // Preserve receive custody for SDK frames already queued before EOF.
                // Finish validates any partial final frame; the fixed deadline also
                // refuses a peer that keeps sending valid health without closing.
                s.shutdown(std::net::Shutdown::Write).map_err(e)?;
                drain_started = Some(Instant::now());
            }
        }
        if !busy {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if !(2..=4).contains(&args.len()) {
        eprintln!(
            "usage: app_surface_peer <unix-socket-path> [views_focus|controls|settings_safety] [sensitive_resource]"
        );
        return ExitCode::from(2);
    }
    let path = &args[1];
    let result = (|| {
        if args.get(3).is_some_and(|s| s != "sensitive_resource") {
            return Err("invalid resource selector".into());
        }
        let catalog = Catalog::load()?.configure(
            args.get(2).map(String::as_str).unwrap_or("views_focus"),
            args.len() == 4,
        )?;
        let meta = std::fs::symlink_metadata(path).map_err(|e| format!("{path}: {e}"))?;
        if !meta.file_type().is_socket() {
            return Err(format!("{path} is not a Unix socket"));
        }
        let stream = UnixStream::connect(path).map_err(|e| format!("connect {path}: {e}"))?;
        let (tx, rx) = sync_channel(8);
        std::thread::spawn(move || read_commands(io::stdin().lock(), tx));
        run_with_catalog(stream, rx, io::stdout(), PENDING_WINDOW, catalog)
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(m) => {
            eprintln!("app_surface_peer: {m}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "../tests/support/app_surface_peer.rs"]
mod tests;
