//! Hosts a fixed set of coglets in one process and carries their messages.
//!
//! Each member is an ordinary coglet: its own Wasm, files, journal and list of
//! what it may do. It sends messages to other members with `router.send`, by path,
//! and only to the paths its [`Member`] names. Anything else it may do is a
//! capability that the embedding program answers through [`Host`]; this crate
//! gives a member no other way out.
//!
//! A graph lives as long as its [`Graph`] value. Its journals sit in a private
//! temporary folder and are deleted with it, because they hold what members read.
//! Only a killed process leaves them behind.
//!
//! What a member receives is limited in length, depth and number of values, and what
//! goes past a limit comes back to the sender as a failure. A message that finds a
//! queue full fails as retryable, and can then arrive after newer ones. A member that
//! traps ends the graph: with 16 MB of memory that happens when it keeps more than
//! about 2 MB, or sends more than about 1 MB in one step.
//!
//! After [`Graph::next`] has failed once the graph has stopped for good: an answer
//! to an old question could otherwise pass for the answer to a new one.
#[cfg(feature = "native-engine")]
use coglet_runtime::NativeEngine;
use coglet_runtime::{
    CheckpointChange, Engine, RuntimeService, TrustedExtensionCatalog, cbor, digest,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub type Result<T> = std::result::Result<T, String>;

/// The path that messages from and to the embedding program use.
pub const OUTSIDE: &str = "/";
const SEND: &str = "router.send";
/// The timer that gives a ready member its first step.
const START: &str = "00000000000000000000000000000001";
const MESSAGE: &str = "router.message";
/// Also holds a wake for each malformed call of one step, up to about 150.
const QUEUE: usize = 1024;
#[cfg(feature = "native-engine")]
const RUNTIME_BYTES: u32 = 8 * 1024 * 1024;
#[cfg(feature = "native-engine")]
const STACK_BYTES: u32 = 64 * 1024;
/// How often a waiting graph looks whether it was cancelled.
const LOOK: Duration = Duration::from_millis(50);
/// The longest message, and the longest answer to a call, as JSON. An event may have
/// 256 KiB. An answer is escaped once more in a line of at most 1 MiB, which can
/// double it.
const MAX_MESSAGE: usize = 240 * 1024;
const MAX_ANSWER: usize = 500_000;
/// The longest path, and the longest kind of a message.
const MAX_NAME: usize = 256;
/// Levels and values in one message or answer. More of them take too much of a
/// member's memory, or can't be read back from its files. An object counts as four.
const MAX_DEPTH: usize = 63;
const MAX_VALUES: usize = 50_000;
/// How much may wait for one member, or for the embedding program.
const MAX_WAITING: usize = 256;
/// A journal keeps each version of every file. After this many steps, or this much
/// input, a member goes on in a new one.
const JOURNAL_STEPS: u64 = 32;
const JOURNAL_BYTES: usize = 512 * 1024;

pub struct Member {
    pub path: String,
    pub wasm: Vec<u8>,
    /// JSON files under `/code/`, by name.
    pub files: BTreeMap<String, Value>,
    /// Capabilities it may use, such as `model.chat`. Each takes one text field,
    /// `request_json`, and answers with JSON.
    pub may: Vec<String>,
    /// Paths it may send messages to.
    pub knows: Vec<String>,
    /// Takes its first step while the graph opens. A member learns its own address from
    /// that step, and without it holds its first message or call back for one more. For
    /// members that send in every task, when the graph opens before it is needed.
    pub ready: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub from: String,
    pub kind: String,
    pub body: Value,
}

/// A failed call. `retryable` says that nothing happened, so trying again is safe.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}
impl Failure {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
        }
    }
}

/// Where the answer to one call goes. It can be sent later, from any thread.
/// Dropping it fails the call, so a member never waits for a lost answer.
pub struct Reply {
    to: Option<(usize, String)>,
    answers: Sender<Answer>,
}
type Answer = (usize, String, std::result::Result<Value, Failure>);
impl Reply {
    pub fn send(mut self, result: std::result::Result<Value, Failure>) {
        self.finish(result);
    }
    fn finish(&mut self, result: std::result::Result<Value, Failure>) {
        if let Some((member, action)) = self.to.take() {
            // A graph that is gone needs no answer.
            let _ = self.answers.send((member, action, result));
        }
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        self.finish(Err(Failure::new("internal", "the call was dropped")));
    }
}

/// What members may do outside the graph.
pub trait Host {
    /// Carries out one call by the member at `from`. A slow one should answer
    /// from another thread, so that other members can go on. A call that is under way
    /// when the graph is cancelled is not told; the program has to end it itself.
    fn call(&mut self, from: &str, capability: &str, request: Value, reply: Reply);
}

enum Work {
    Message(Message),
    Outcome(String, std::result::Result<Value, Failure>),
}

impl Work {
    /// Only says that a message has arrived.
    fn is_receipt(&self) -> bool {
        matches!(self, Self::Outcome(_, Ok(value)) if *value == receipt())
    }
}

fn receipt() -> Value {
    json!({"status": "delivered"})
}

struct Slot<E> {
    path: String,
    id: String,
    may: Vec<String>,
    knows: Vec<String>,
    budgets: Value,
    service: RuntimeService,
    engine: E,
    queue: VecDeque<Work>,
    /// Correlation ids of actions that wait for an outcome.
    open: BTreeMap<String, Value>,
    steps: u64,
    /// When its next timer is due.
    timer: Option<u64>,
    catalog: TrustedExtensionCatalog,
    journal: Journal,
}

/// The journal in use: its file, its number, and what went into it.
#[derive(Default)]
struct Journal {
    file: PathBuf,
    number: u64,
    steps: u64,
    bytes: usize,
}

impl<E> Slot<E> {
    /// Goes on in a new journal if this one has grown long.
    fn renew(&mut self) -> Result<()> {
        if self.journal.steps < JOURNAL_STEPS && self.journal.bytes < JOURNAL_BYTES {
            return Ok(());
        }
        let setup = self.service.checkpoint(CheckpointChange {
            forget: true,
            ..CheckpointChange::default()
        })?;
        let number = self.journal.number + 1;
        let file = self.journal.file.with_extension(format!("{number}.wal"));
        self.service =
            RuntimeService::open_with_catalog(&file, &setup, QUEUE, self.catalog.clone())?;
        // Best effort: the folder goes with the graph.
        let _ = std::fs::remove_file(&self.journal.file);
        self.journal = Journal {
            file,
            number,
            ..Journal::default()
        };
        Ok(())
    }
}

/// How a graph stands when no member has anything left to do right now.
pub enum Turn {
    /// A member sent this to [`OUTSIDE`].
    Message(Message),
    /// Calls are not answered yet, or a timer is due after this time.
    Waiting(Option<Duration>),
}

pub struct Graph<E> {
    slots: Vec<Slot<E>>,
    answers: (Sender<Answer>, Receiver<Answer>),
    /// Messages for the embedding program that it has not taken yet.
    out: VecDeque<Message>,
    count: u64,
    /// The member that had the last turn.
    last: usize,
    /// Wall clock time at the start. It goes on from there by itself, because a clock
    /// that is set back would hold up every timer. On a Mac it stands still in sleep, as
    /// does the work that a timeout waits for.
    began: (u64, Instant),
    now: u64,
    stopped: bool,
    #[cfg(feature = "native-engine")]
    _dir: Option<tempfile::TempDir>,
}

fn outcome_code(code: &str) -> &str {
    // The codes that an action outcome may carry.
    const CODES: [&str; 10] = [
        "invalid_argument",
        "permission_denied",
        "unsupported",
        "conflict",
        "resource_exhausted",
        "unavailable",
        "deadline_exceeded",
        "cancelled",
        "not_found",
        "internal",
    ];
    if CODES.contains(&code) {
        code
    } else {
        "internal"
    }
}

/// One catalog per namespace. Every operation takes and gives text fields.
fn catalog(capabilities: &BTreeSet<&str>) -> Result<TrustedExtensionCatalog> {
    let mut spaces = BTreeMap::<&str, Vec<(&str, &str, &[&str])>>::new();
    let router = "router";
    let send: &[&str] = &["target_path", "kind", "payload_json", "correlation_id"];
    let message: &[&str] = &["sender_coglet_id", "sender_path", "kind", "payload_json"];
    spaces.insert(
        router,
        vec![(SEND, "action", send), (MESSAGE, "event", message)],
    );
    for capability in capabilities {
        let (space, _) = capability
            .split_once('.')
            .filter(|(space, _)| *space != router)
            .ok_or_else(|| format!("invalid capability {capability}"))?;
        spaces
            .entry(space)
            .or_default()
            .push((capability, "action", &["request_json"]));
    }
    let record = |fields: &[&str]| {
        let fields: Vec<_> = fields
            .iter()
            .map(|name| json!({"name": name, "optional": false, "type": {"op": "primitive", "name": "tstr"}}))
            .collect();
        json!({"op": "record", "fields": fields})
    };
    let units = spaces.into_iter().map(|(space, list)| {
        let uri = |rule: &str| format!("https://softmax.invalid/graph/{space}/1#{rule}");
        let mut rules = Map::from_iter([("outcome".into(), record(&["status", "payload_json"]))]);
        let mut schemas = Map::from_iter([(uri("outcome"), json!("outcome"))]);
        let mut operations = Map::new();
        for (name, direction, fields) in list {
            rules.insert(name.into(), record(fields));
            schemas.insert(uri(name), json!(name));
            let mut operation = json!({"entry": format!("{space}.graph"), "direction": direction,
                "input": uri(name), "resources": [], "single_owner": true});
            if direction == "action" {
                operation["output"] = json!(uri("outcome"));
            }
            operations.insert(name.into(), operation);
        }
        let raw =
            json!({"version": 1, "namespace": space, "entries": {format!("{space}.graph"): []},
            "schemas": schemas, "operations": operations, "rules": rules})
            .to_string();
        TrustedExtensionCatalog::from_pinned_bytes(raw.as_bytes(), &digest(raw.as_bytes()))
    });
    TrustedExtensionCatalog::compose(units.collect::<Result<Vec<_>>>()?)
}

fn wall_clock() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

#[cfg(feature = "native-engine")]
impl Graph<NativeEngine> {
    pub fn open(members: Vec<Member>) -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("coglet-graph-")
            .tempdir()
            .map_err(|_| "no folder for the journals")?;
        let mode = "wamr-2.4.3-fast-cumulative-v1";
        let mut graph = Self::open_with(dir.path(), mode, members, |wasm, budgets| {
            NativeEngine::new(wasm, budgets, RUNTIME_BYTES, STACK_BYTES)
        })?;
        graph._dir = Some(dir);
        Ok(graph)
    }
}

impl<E: Engine> Graph<E> {
    /// Opens the members on any engine. `dir` is an empty folder for the journals,
    /// which are of no use later. `compute_mode` names how the engine counts work.
    pub fn open_with(
        dir: &Path,
        compute_mode: &str,
        members: Vec<Member>,
        mut engine: impl FnMut(Vec<u8>, &Value) -> Result<E>,
    ) -> Result<Self> {
        let paths: BTreeSet<String> = members.iter().map(|m| m.path.clone()).collect();
        if paths.len() != members.len() || paths.contains(OUTSIDE) {
            return Err("every member needs its own path".into());
        }
        if let Some(path) = members
            .iter()
            .flat_map(|m| &m.knows)
            .find(|path| *path != OUTSIDE && !paths.contains(*path))
        {
            return Err(format!("no member at {path}"));
        }
        if paths.iter().any(|path| path.len() > MAX_NAME) {
            return Err("a path is too long".into());
        }
        let slots = members
            .into_iter()
            .enumerate()
            .map(|(n, member)| {
                let path = member.path.clone();
                open_member(
                    member,
                    &dir.join(format!("{n}.wal")),
                    compute_mode,
                    &mut engine,
                )
                .map_err(|error| format!("{path} can't start: {error}"))
            })
            .collect::<Result<_>>()?;
        let now = wall_clock();
        let mut graph = Self {
            slots,
            answers: channel(),
            out: VecDeque::new(),
            count: 0,
            last: 0,
            began: (now, Instant::now()),
            now,
            stopped: false,
            #[cfg(feature = "native-engine")]
            _dir: None,
        };
        graph.start()?;
        Ok(graph)
    }

    /// Gives each ready member its first step.
    fn start(&mut self) -> Result<()> {
        /// A first step only takes the timer, so there is nothing to call.
        struct Nobody;
        impl Host for Nobody {
            fn call(&mut self, _: &str, _: &str, _: Value, _: Reply) {}
        }
        for n in 0..self.slots.len() {
            let slot = &mut self.slots[n];
            if slot.timer.take().is_some() {
                slot.service.queue_due_timers(self.now)?;
                self.step(n, &mut Nobody)?;
            }
        }
        Ok(())
    }

    /// Queues a message from the embedding program.
    pub fn send(&mut self, to: &str, kind: &str, body: Value) -> Result<()> {
        let slot = self.slots.iter_mut().find(|s| s.path == to);
        let slot = slot.ok_or_else(|| format!("no member at {to}"))?;
        if kind.len() > MAX_NAME || written(&body, MAX_MESSAGE).is_none() {
            return Err("the message is too large".into());
        }
        if slot.queue.len() >= MAX_WAITING {
            return Err(format!("too much is waiting for {to}"));
        }
        slot.queue.push_back(Work::Message(Message {
            from: OUTSIDE.into(),
            kind: kind.into(),
            body,
        }));
        Ok(())
    }

    /// Runs until a member sends a message to [`OUTSIDE`], and returns it. Fails
    /// when `active` turns false, when a member's step fails, or when nothing is left
    /// that could lead to a message.
    pub fn next(&mut self, host: &mut dyn Host, active: &dyn Fn() -> bool) -> Result<Message> {
        loop {
            if !active() {
                self.stopped = true;
                return Err("cancelled".into());
            }
            if let Turn::Message(message) = self.turn(host, Some(active))? {
                return Ok(message);
            }
            // It never fails: the graph holds a sender too.
            if let Ok(answer) = self.answers.1.recv_timeout(LOOK) {
                self.answered(answer);
            }
        }
    }

    /// Runs what can run now, without waiting. For a program that must not block. It calls
    /// this again after each answer, and when the time in [`Turn::Waiting`] is over.
    pub fn poll(&mut self, host: &mut dyn Host) -> Result<Turn> {
        self.turn(host, None)
    }

    fn turn(&mut self, host: &mut dyn Host, active: Option<&dyn Fn() -> bool>) -> Result<Turn> {
        if self.stopped {
            return Err("the graph has stopped".into());
        }
        let result = self.run(host, active);
        self.stopped = result.is_err();
        result
    }

    fn run(&mut self, host: &mut dyn Host, active: Option<&dyn Fn() -> bool>) -> Result<Turn> {
        loop {
            if active.is_some_and(|active| !active()) {
                return Err("cancelled".into());
            }
            if let Some(message) = self.out.pop_front() {
                return Ok(Turn::Message(message));
            }
            while let Ok(answer) = self.answers.1.try_recv() {
                self.answered(answer);
            }
            // Also while members are busy, or a timeout would never come.
            let now = self.clock();
            for slot in &mut self.slots {
                if slot.timer.is_some_and(|at| at <= now) {
                    self.now = now;
                    slot.service.queue_due_timers(now)?;
                    // The step that takes the timer finds the next one.
                    slot.timer = None;
                }
            }
            // The members take turns.
            let count = self.slots.len();
            let turns = || (1..=count).map(|n| (self.last + n) % count);
            let ready = |n: &usize| {
                let slot = &self.slots[*n];
                !slot.queue.is_empty() || slot.service.queued() > 0
            };
            // To hear that a message has arrived rarely leads to anything, so a member with
            // only that to do lets the others go first.
            let pressing = |n: &usize| {
                let slot = &self.slots[*n];
                slot.service.queued() > 0 || slot.queue.iter().any(|work| !work.is_receipt())
            };
            let ready = turns().find(pressing).or_else(|| turns().find(ready));
            if let Some(n) = ready {
                self.last = n;
                self.step(n, host)?;
                continue;
            }
            let timer = self.slots.iter().filter_map(|s| s.timer).min();
            if timer.is_none() && self.slots.iter().all(|s| s.open.is_empty()) {
                return Err("nothing left to do".into());
            }
            // An answer that came at once is taken first.
            match self.answers.1.try_recv() {
                Ok(answer) => self.answered(answer),
                Err(_) => {
                    let left = timer.map(|at| Duration::from_micros(at.saturating_sub(now)));
                    return Ok(Turn::Waiting(left));
                }
            }
        }
    }

    fn clock(&self) -> u64 {
        let (start, began) = self.began;
        let passed = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.now.max(start.saturating_add(passed))
    }

    fn answered(&mut self, (member, action, result): Answer) {
        self.slots[member]
            .queue
            .push_back(Work::Outcome(action, result));
    }

    fn step(&mut self, n: usize, host: &mut dyn Host) -> Result<()> {
        self.now = self.clock().max(self.now + 1);
        self.count += 1;
        let (now, count) = (self.now, self.count);
        let slot = &mut self.slots[n];
        slot.renew()?;
        slot.steps += 1;
        slot.journal.steps += 1;
        // Wakes that already wait in the service go first.
        let work = (slot.service.queued() == 0)
            .then(|| slot.queue.pop_front())
            .flatten();
        match work {
            Some(Work::Message(message)) => {
                let body = message.body.to_string();
                slot.journal.bytes += body.len();
                let source = digest(format!("coglet-hosted-surface-v1:{}", slot.id).as_bytes());
                slot.service.deliver_event(&json!({
                    "source": format!("surface:{source}"), "kind": MESSAGE, "seq": now, "logical_time": now,
                    "payload": {"sender_coglet_id": address(&message.from), "sender_path": message.from,
                        "kind": message.kind, "payload_json": body},
                    "correlation_id": format!("{count:032x}"),
                }))?;
            }
            Some(Work::Outcome(id, result)) => {
                let correlation = slot.open.remove(&id).ok_or("an answer to no call")?;
                let mut outcome = json!({"id": id, "correlation_id": correlation});
                let result = result.and_then(|value| {
                    let value = written(&value, MAX_ANSWER).ok_or_else(|| {
                        Failure::new("resource_exhausted", "the answer is too large")
                    })?;
                    slot.journal.bytes += value.len();
                    Ok(value)
                });
                match result {
                    Ok(value) => {
                        outcome["status"] = json!("succeeded");
                        outcome["result"] = json!({"status": "ok", "payload_json": value});
                    }
                    Err(failure) => {
                        let code = outcome_code(&failure.code);
                        // An empty message is not allowed there.
                        let message = match failure.message.as_str() {
                            "" => code,
                            message => clip(message, 1024),
                        };
                        outcome["status"] = json!("failed");
                        outcome["error"] = json!({"code": code, "message": message,
                            "retryable": failure.retryable});
                    }
                }
                slot.service.deliver_outcome(&outcome, now)?;
            }
            None => {}
        }
        let seed = digest(format!("{}:{}", slot.id, slot.steps).as_bytes());
        let trace = digest(format!("{}/{}", slot.id, slot.journal.number).as_bytes());
        let mut grants = slot.may.clone();
        grants.push(SEND.into());
        let context = json!({"trace_id": &trace[..32], "logical_time": now, "boundary": [],
            "seed": u64::from_str_radix(&seed[..15], 16).map_err(|e| e.to_string())?,
            "budgets": slot.budgets, "grants": grants});
        let Some(record) = slot.service.step_hosted(&context, &mut slot.engine)? else {
            return Ok(());
        };
        if record["journal"]["status"] != "committed" {
            return Err(format!(
                "{} failed: {}",
                slot.path, record["journal"]["failure"]
            ));
        }
        let timers = slot.service.state_snapshot().pending_timers;
        slot.timer = timers.iter().filter_map(|t| t["at"].as_u64()).min();
        for dispatch in self.slots[n].service.take_dispatches(now)? {
            let slot = &mut self.slots[n];
            let action = &dispatch.action;
            slot.open
                .insert(dispatch.id.clone(), action["correlation_id"].clone());
            let args = &action["args"];
            let reply = Reply {
                to: Some((n, dispatch.id)),
                answers: self.answers.0.clone(),
            };
            if dispatch.operation != SEND {
                if !slot.may.contains(&dispatch.operation) {
                    reply.send(Err(Failure::new("permission_denied", "not granted")));
                    continue;
                }
                match serde_json::from_str(text(args, "request_json")) {
                    Ok(request) => host.call(&slot.path, &dispatch.operation, request, reply),
                    Err(_) => reply.send(Err(Failure::new("invalid_argument", "not JSON"))),
                }
                continue;
            }
            let to = text(args, "target_path").to_owned();
            if !slot.knows.contains(&to) {
                reply.send(Err(Failure::new("permission_denied", "not a known path")));
                continue;
            }
            let Ok(body) = serde_json::from_str(text(args, "payload_json")) else {
                reply.send(Err(Failure::new("invalid_argument", "not JSON")));
                continue;
            };
            // Numbers can get longer when they are written again, so that is measured.
            if text(args, "kind").len() > MAX_NAME || written(&body, MAX_MESSAGE).is_none() {
                let large = Failure::new("resource_exhausted", "the message is too large");
                reply.send(Err(large));
                continue;
            }
            let message = Message {
                from: slot.path.clone(),
                kind: text(args, "kind").into(),
                body,
            };
            let other = self.slots.iter_mut().find(|s| s.path == to);
            let waiting = other.as_ref().map_or(self.out.len(), |s| s.queue.len());
            if waiting >= MAX_WAITING {
                let mut full = Failure::new("unavailable", "too much is waiting there");
                full.retryable = true;
                reply.send(Err(full));
                continue;
            }
            match other {
                Some(other) => other.queue.push_back(Work::Message(message)),
                None => self.out.push_back(message),
            }
            reply.send(Ok(receipt()));
        }
        Ok(())
    }
}

/// The value as JSON, unless it has more bytes, levels or values than a member can take.
fn written(value: &Value, most: usize) -> Option<String> {
    fn fits(value: &Value, depth: usize, left: &mut usize) -> bool {
        if depth > MAX_DEPTH || *left == 0 {
            return false;
        }
        *left = left.saturating_sub(if value.is_object() { 4 } else { 1 });
        match value {
            Value::Array(list) => list.iter().all(|v| fits(v, depth + 1, left)),
            Value::Object(map) => map.values().all(|v| fits(v, depth + 1, left)),
            _ => true,
        }
    }
    let text = fits(value, 0, &mut MAX_VALUES.clone()).then(|| value.to_string())?;
    (text.len() <= most).then_some(text)
}

fn clip(text: &str, bytes: usize) -> &str {
    let mut end = bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn address(path: &str) -> String {
    format!("coglet:{}", digest(path.as_bytes()))
}

fn open_member<E: Engine>(
    member: Member,
    wal: &Path,
    compute_mode: &str,
    engine: &mut dyn FnMut(Vec<u8>, &Value) -> Result<E>,
) -> Result<Slot<E>> {
    let id = address(&member.path);
    let budgets = json!({"compute": 500_000_000, "compute_mode": compute_mode,
        "memory_pages": 256, "wall_time_us": 5_000_000, "max_events": 16, "host_bytes": 16_000_000});
    let capabilities: BTreeSet<&str> = member.may.iter().map(String::as_str).collect();
    let mut required = member.may.clone();
    required.push(SEND.into());
    let manifest = json!({"version": "1.0", "id": id, "exclusive_outputs": [], "budgets": budgets,
        "subscriptions": [MESSAGE, "runtime.timer", "runtime.inbox"], "required_capabilities": required});
    let (unknown, code) = ("0".repeat(64), digest(&member.wasm));
    let provenance = json!({"version": "2.0", "source_tree": unknown, "recipe_sha256": unknown,
        "policy_sha256": unknown, "transform_sha256": unknown, "original_sha256": code, "rewritten_sha256": code});
    let mut files = Map::from_iter([
        (
            "/code/bin/step.wasm".into(),
            json!(hex::encode(&member.wasm)),
        ),
        (
            "/code/build/provenance.cbor".into(),
            json!(hex::encode(cbor(&provenance)?)),
        ),
    ]);
    for (name, value) in member.files {
        files.insert(
            format!("/code/{name}"),
            json!(hex::encode(value.to_string())),
        );
    }
    let (ids, timers) = match member.ready {
        true => (json!([START]), json!([{"id": START, "at": 0}])),
        false => (json!([]), json!([])),
    };
    let setup = json!({"manifest": manifest, "initial_files": files,
        "initial_effect_ids": {"actions": [], "timers": ids, "llm_requests": []},
        "initial_inbox_wakes": [], "initial_timers": timers, "initial_llm_requests": []});
    let catalog = catalog(&capabilities)?;
    let service = RuntimeService::open_with_catalog(wal, &setup, QUEUE, catalog.clone())?;
    let engine = engine(member.wasm, &budgets)?;
    Ok(Slot {
        path: member.path,
        id,
        may: member.may,
        knows: member.knows,
        budgets,
        service,
        engine,
        queue: VecDeque::new(),
        open: BTreeMap::new(),
        steps: 0,
        timer: member.ready.then_some(0),
        catalog,
        journal: Journal {
            file: wal.into(),
            ..Journal::default()
        },
    })
}
