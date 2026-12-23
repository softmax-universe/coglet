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
//! After [`Graph::next`] has failed once the graph has stopped for good: an answer
//! to an old question could otherwise pass for the answer to a new one.
use coglet_runtime::{
    CheckpointChange, NativeEngine, RuntimeService, TrustedExtensionCatalog, cbor, digest,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub type Result<T> = std::result::Result<T, String>;

/// The path that messages from and to the embedding program use.
pub const OUTSIDE: &str = "/";
const SEND: &str = "router.send";
const MESSAGE: &str = "router.message";
const QUEUE: usize = 64;
const RUNTIME_BYTES: u32 = 8 * 1024 * 1024;
const STACK_BYTES: u32 = 64 * 1024;
/// How often a waiting graph looks whether it was cancelled.
const LOOK: Duration = Duration::from_millis(50);
/// The longest message, and the longest answer to a call, as JSON. The runtime
/// takes no longer ones.
const MAX_MESSAGE: usize = 240 * 1024;
const MAX_ANSWER: usize = 512 * 1024;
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
    /// from another thread, so that other members can go on.
    fn call(&mut self, from: &str, capability: &str, request: Value, reply: Reply);
}

enum Work {
    Message(Message),
    Outcome(String, std::result::Result<Value, Failure>),
}

struct Slot {
    path: String,
    id: String,
    may: Vec<String>,
    knows: Vec<String>,
    budgets: Value,
    service: RuntimeService,
    engine: NativeEngine,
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

impl Slot {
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

pub struct Graph {
    slots: Vec<Slot>,
    answers: (Sender<Answer>, Receiver<Answer>),
    /// Messages for the embedding program that it has not taken yet.
    out: VecDeque<Message>,
    count: u64,
    now: u64,
    stopped: bool,
    _dir: tempfile::TempDir,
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

impl Graph {
    pub fn open(members: Vec<Member>) -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("coglet-graph-")
            .tempdir()
            .map_err(|_| "no folder for the journals")?;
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
        let slots = members
            .into_iter()
            .enumerate()
            .map(|(n, member)| open_member(member, &dir.path().join(format!("{n}.wal"))))
            .collect::<Result<_>>()?;
        Ok(Self {
            slots,
            answers: channel(),
            out: VecDeque::new(),
            count: 0,
            now: wall_clock(),
            stopped: false,
            _dir: dir,
        })
    }

    /// Queues a message from the embedding program.
    pub fn send(&mut self, to: &str, kind: &str, body: Value) -> Result<()> {
        let slot = self.slots.iter_mut().find(|s| s.path == to);
        let slot = slot.ok_or_else(|| format!("no member at {to}"))?;
        if body.to_string().len() > MAX_MESSAGE {
            return Err("the message is too long".into());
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
        if self.stopped {
            return Err("the graph has stopped".into());
        }
        let result = self.run(host, active);
        self.stopped = result.is_err();
        result
    }

    fn run(&mut self, host: &mut dyn Host, active: &dyn Fn() -> bool) -> Result<Message> {
        loop {
            if !active() {
                return Err("cancelled".into());
            }
            if let Some(message) = self.out.pop_front() {
                return Ok(message);
            }
            while let Ok(answer) = self.answers.1.try_recv() {
                self.answered(answer);
            }
            // Also while members are busy, or a timeout would never come.
            let now = self.now.max(wall_clock());
            for slot in &mut self.slots {
                if slot.timer.is_some_and(|at| at <= now) {
                    self.now = now;
                    slot.service.queue_due_timers(now)?;
                    // The step that takes the timer finds the next one.
                    slot.timer = None;
                }
            }
            // Between two steps other members get a turn: take the least worked one.
            let ready = (0..self.slots.len())
                .filter(|n| {
                    let slot = &self.slots[*n];
                    !slot.queue.is_empty() || slot.service.queued() > 0
                })
                .min_by_key(|n| self.slots[*n].steps);
            if let Some(n) = ready {
                self.step(n, host)?;
                continue;
            }
            let mut slots = self.slots.iter();
            if !slots.any(|s| !s.open.is_empty() || s.timer.is_some()) {
                return Err("nothing left to do".into());
            }
            match self.answers.1.recv_timeout(LOOK) {
                Ok(answer) => self.answered(answer),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err("no answers".into()),
            }
        }
    }

    fn answered(&mut self, (member, action, result): Answer) {
        self.slots[member]
            .queue
            .push_back(Work::Outcome(action, result));
    }

    fn step(&mut self, n: usize, host: &mut dyn Host) -> Result<()> {
        self.now = (self.now + 1).max(wall_clock());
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
                    let value = value.to_string();
                    if value.len() > MAX_ANSWER {
                        return Err(Failure::new("resource_exhausted", "the answer is too long"));
                    }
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
            let body = text(args, "payload_json");
            if body.len() > MAX_MESSAGE {
                let long = Failure::new("resource_exhausted", "the message is too long");
                reply.send(Err(long));
                continue;
            }
            let Ok(body) = serde_json::from_str(body) else {
                reply.send(Err(Failure::new("invalid_argument", "not JSON")));
                continue;
            };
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
            reply.send(Ok(json!({"status": "delivered"})));
        }
        Ok(())
    }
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

fn open_member(member: Member, wal: &std::path::Path) -> Result<Slot> {
    let id = address(&member.path);
    let budgets = json!({"compute": 500_000_000, "compute_mode": "wamr-2.4.3-fast-cumulative-v1",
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
    let setup = json!({"manifest": manifest, "initial_files": files,
        "initial_effect_ids": {"actions": [], "timers": [], "llm_requests": []},
        "initial_inbox_wakes": [], "initial_timers": [], "initial_llm_requests": []});
    let catalog = catalog(&capabilities)?;
    let service = RuntimeService::open_with_catalog(wal, &setup, QUEUE, catalog.clone())?;
    let engine = NativeEngine::new(member.wasm, &budgets, RUNTIME_BYTES, STACK_BYTES)?;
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
        timer: None,
        catalog,
        journal: Journal {
            file: wal.into(),
            ..Journal::default()
        },
    })
}
