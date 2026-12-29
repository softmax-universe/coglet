//! The base every coglet type is written against.
//!
//! The host hands a coglet a batch of events and throws the instance away after
//! each wake. [`run`] turns that into: load the saved state, handle one
//! [`Input`] at a time, then save the state and stage every effect in the same
//! commit. A handler that fails or traps leaves neither state nor effects.
//!
//! The saved state is one file, [`STATE_PATH`], which every wake rewrites. A coglet
//! whose state is large and changes a little at a time can keep it in several files
//! instead: see [`Split`] and [`run_split`].
use crate::contract::Failure;
use crate::manage::{FAULTED, Fault, Manage};
use crate::panel::{PANEL_PATH, Panel};
use coglet_guest_rust::chat::json_to_cbor;
use coglet_guest_rust::{Action, Context, Event, Host, HostError, LogEntry};
use coglet_types::Value as Profile;
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const STATE_PATH: &str = "/data/state.json";
/// Where the files of a [`Split`] state are.
pub const SPLIT_DIR: &str = "/data/state/";
const INBOX_PATH: &str = "/data/inbox.jsonl";
const MAX_ROW_BYTES: usize = 1024 * 1024;
const CHUNK: usize = 64 * 1024;
pub const SECOND: u64 = 1_000_000;
/// Longest a staged action may wait for its host before it is refused.
const ACTION_DEADLINE: u64 = 3600 * SECOND;
/// A message that certainly was not delivered is sent again after 1 s, then 2 s,
/// up to 64 s apart, for about a day.
const TRIES: u32 = 1400;
/// A timer this late does not come any more: whoever watches this coglet had it go on
/// without the event.
const LOST_AFTER: u64 = 60 * SECOND;
/// Most bytes and messages of a queue that go out in one step, below what a step may send:
/// Cogora takes 64 messages from one.
const BATCH: usize = 512 * 1024;
const BATCH_LEN: usize = 50;
/// Bytes that are enough for one message.
const ONE: usize = 1;
/// Deepest message body taken in. The saved state wraps bodies in more levels,
/// and a state too deep to parse would end the coglet for good.
const MAX_DEPTH: usize = 64;

/// Asks any coglet built on [`run`] whether it still takes steps.
pub const PING: &str = "health.ping";
pub const PONG: &str = "health.pong";

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// Path of the sender, as the host attests it.
    pub from: String,
    pub from_id: String,
    pub kind: String,
    pub body: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Message(Message),
    /// A timer set with [`Cx::timer`].
    Timer(String),
    /// The answer to [`Cx::call`] or [`Cx::manage`] with this tag.
    Outcome {
        tag: String,
        result: Result<Value, Failure>,
    },
    /// A message that could not be delivered, or may not have been.
    Undelivered {
        to: String,
        kind: String,
        body: Value,
        failure: Failure,
    },
    Fault(Fault),
    /// An event of any other kind the manifest subscribes to, such as
    /// `webhook.received` from an adapter. The host checks who may send it; the
    /// source is not passed on. Replies such as `llm.reply` also arrive this way.
    Event {
        kind: String,
        payload: Value,
    },
}

/// Returns a file of the code tree, or `None`.
pub type ReadCode<'a> = dyn FnMut(&str) -> Result<Option<Vec<u8>>, HostError> + 'a;

/// One coglet's behaviour. Built again for every wake from its code tree, so
/// settings kept in `/code` change together with the code.
pub trait Coglet: Sized {
    type State: Default + Serialize + DeserializeOwned;
    fn open(read: &mut ReadCode<'_>) -> Result<Self, HostError>;
    fn handle(&self, state: &mut Self::State, input: Input, cx: &mut Cx) -> Result<(), HostError>;
    /// What to show of this coglet to whoever may read it, asked for after every
    /// wake. `now` is the logical time in microseconds.
    fn panel(&self, _state: &Self::State, _now: u64) -> Option<Panel> {
        None
    }
}

/// A [`Coglet`] that can keep its state in files of its own, so that a small change does
/// not rewrite all of a large state. Take its wakes with [`run_split`].
///
/// The files are written in the same commit as the state file and the effects: a wake
/// that fails or traps, also in [`Split::save`], leaves all of them as they were.
///
/// The state file then holds [`Split::Index`] under `split` and no `state`. A state
/// saved whole, by [`run`] or while [`Split::splits`] said no, is read as before, so
/// nothing has to be migrated by hand: the first save that splits writes all of it.
/// Code that uses [`run`] cannot read a split state and fails every wake, which changes
/// nothing. Before enabling splitting, roll out code using `run_split` whose `splits`
/// says no. Keep that as the rollback version. Only then enable splitting in `/code`.
pub trait Split: Coglet {
    /// What stays in the state file: what [`Split::load`] needs to find the files. It is
    /// rewritten on every wake, so keep it small.
    type Index: Serialize + DeserializeOwned;
    /// Whether this wake saves the state split. If not, it is saved whole.
    fn splits(&self) -> bool;
    /// Writes the state to files and returns what finds them again. [`Files::put`] skips
    /// a file that has not changed, so it may be called for every file.
    fn save(&self, state: &Self::State, files: &mut Files) -> Result<Self::Index, HostError>;
    /// Puts the state back together. An error fails the wake and changes nothing. Read
    /// only files that the index names: others may be left over from earlier.
    fn load(&self, index: Self::Index, files: &mut Files) -> Result<Self::State, HostError>;
}

trait Disk {
    fn read(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError>;
    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError>;
    fn remove(&mut self, path: &str) -> Result<(), HostError>;
}

impl<H: Host> Disk for Context<'_, H> {
    fn read(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        self.read_file(path)
    }
    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.write_file(path, bytes)
    }
    fn remove(&mut self, path: &str) -> Result<(), HostError> {
        self.remove_file(path)
    }
}

/// The files of a [`Split`] state. A name is a relative path below [`SPLIT_DIR`], such
/// as `jobs/17.json`. The host refuses one with `.`, `..` or `.git` in it, and nothing
/// lists them, so the index has to say which there are.
pub struct Files<'a> {
    disk: &'a mut dyn Disk,
    /// Digests of what this wake read or wrote, to skip unchanged writes.
    seen: &'a mut BTreeMap<String, [u8; 32]>,
}

fn file_path(name: &str) -> Result<String, HostError> {
    if name.split('/').any(|p| {
        p.is_empty()
            || p == "."
            || p == ".."
            || p.eq_ignore_ascii_case(".git")
            || p.chars()
                .any(|c| c <= '\u{1f}' || c == '\u{7f}' || c == '\\')
    }) {
        return Err(HostError::InvalidArgument);
    }
    Ok(format!("{SPLIT_DIR}{name}"))
}

impl Files<'_> {
    /// The files this wake has read or written so far. At the start of [`Split::save`]
    /// these are the ones [`Split::load`] read, so those the state has no use for any
    /// more can be removed.
    pub fn names(&self) -> Vec<String> {
        self.seen.keys().cloned().collect()
    }
    pub fn get(&mut self, name: &str) -> Result<Option<Vec<u8>>, HostError> {
        let bytes = self.disk.read(&file_path(name)?)?;
        if let Some(bytes) = &bytes {
            self.seen.insert(name.into(), Sha256::digest(bytes).into());
        }
        Ok(bytes)
    }
    /// Writes the file, unless it holds these bytes already.
    pub fn put(&mut self, name: &str, bytes: &[u8]) -> Result<(), HostError> {
        if !self.seen.contains_key(name) {
            self.get(name)?;
        }
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        if self.seen.get(name) != Some(&digest) {
            self.disk.write(&file_path(name)?, bytes)?;
            self.seen.insert(name.into(), digest);
        }
        Ok(())
    }
    /// Removes the file. One that is not there is no error.
    pub fn remove(&mut self, name: &str) -> Result<(), HostError> {
        self.seen.remove(name);
        self.disk.remove(&file_path(name)?)
    }
}

/// Reads and parses a JSON file of the code tree.
pub fn code_json<T: DeserializeOwned>(read: &mut ReadCode<'_>, path: &str) -> Result<T, HostError> {
    let bytes = read(path)?.ok_or_else(|| HostError::FileSystem(format!("{path} is missing")))?;
    serde_json::from_slice(&bytes).map_err(|e| HostError::FileSystem(format!("{path}: {e}")))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Send {
    pub to: String,
    pub kind: String,
    pub body: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Send(Send),
    Call {
        tag: String,
        capability: String,
        args: Value,
    },
    Timer {
        name: String,
        at: u64,
    },
    Log(String),
}

/// Collects what a handler wants done. Nothing leaves before the step commits.
#[derive(Debug, Default)]
pub struct Cx {
    /// Logical time in microseconds.
    pub now: u64,
    pub effects: Vec<Effect>,
}

impl Cx {
    pub fn at(now: u64) -> Self {
        Self {
            now,
            effects: Vec::new(),
        }
    }
    /// Sends a contract message, such as `contract::Worker::Done`.
    pub fn tell<M: Serialize>(&mut self, to: &str, message: &M) -> Result<(), HostError> {
        let mut message = serde_json::to_value(message).map_err(encoding)?;
        let kind = message["kind"]
            .as_str()
            .ok_or(HostError::InvalidArgument)?
            .to_owned();
        self.send(to, &kind, message["body"].take());
        Ok(())
    }
    pub fn send(&mut self, to: &str, kind: &str, body: Value) {
        self.effects.push(Effect::Send(Send {
            to: to.into(),
            kind: kind.into(),
            body,
        }));
    }
    /// Asks the host or an adapter for something; answers as [`Input::Outcome`].
    pub fn call(&mut self, tag: impl Into<String>, capability: &str, args: Value) {
        self.effects.push(Effect::Call {
            tag: tag.into(),
            capability: capability.into(),
            args,
        });
    }
    pub fn manage(&mut self, tag: impl Into<String>, request: Manage) {
        self.call(tag, request.capability(), request.args());
    }
    /// Replaces a pending timer of the same name.
    pub fn timer(&mut self, name: impl Into<String>, after: u64) {
        self.effects.push(Effect::Timer {
            name: name.into(),
            at: self.now.saturating_add(after),
        });
    }
    pub fn log(&mut self, message: impl Into<String>) {
        self.effects.push(Effect::Log(message.into()));
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Pending {
    Call {
        tag: String,
    },
    /// With its place in the order of everything sent.
    Send(u64, Send),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Alarm {
    Named(String),
    /// Time to send what waits for this path.
    Resend(String),
    /// Only there to learn this coglet's id.
    Wake,
}

/// Messages held back so that they reach a path in the order they were sent.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Blocked {
    tries: u32,
    /// When they are sent again.
    #[serde(default)]
    due: u64,
    /// The one of them that is on its way, to see whether the path is open again. All
    /// others would only fail with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    probe: Option<u64>,
    waiting: BTreeMap<u64, Send>,
}

/// An action staged before the coglet knew its own id.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Held {
    capability: String,
    args: Value,
    correlation: String,
    pending: Pending,
}

/// How far the inbox was read.
#[derive(Default, Serialize, Deserialize)]
struct Cursor {
    /// Next unread row, and where it starts.
    inbox_index: u64,
    inbox_offset: u64,
    /// Where the row before it starts, and its id. Empty in older states.
    #[serde(default)]
    inbox_last: (u64, String),
}

/// The state file. It has either `state` or `split`.
#[derive(Serialize, Deserialize)]
#[serde(bound(deserialize = "S: Deserialize<'de>, I: Deserialize<'de>"))]
struct Saved<S, I> {
    me: String,
    held: Vec<Held>,
    sent: u64,
    blocked: BTreeMap<String, Blocked>,
    #[serde(flatten)]
    inbox: Cursor,
    /// Actions without an outcome and timers that have not fired, by host id.
    pending: BTreeMap<String, Pending>,
    alarms: BTreeMap<String, Alarm>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    state: Option<S>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    split: Option<I>,
}

/// A field that is there, also if it says `null`.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(de: D) -> Result<Option<T>, D::Error> {
    T::deserialize(de).map(Some)
}

impl<S, I> Saved<S, I> {
    /// What the state file says, or what a new coglet starts with.
    fn read<H: Host>(ctx: &mut Context<'_, H>) -> Result<Self, HostError>
    where
        S: DeserializeOwned,
        I: DeserializeOwned,
    {
        let Some(bytes) = ctx.read_file(STATE_PATH)? else {
            return Ok(Self {
                me: String::new(),
                held: Vec::new(),
                sent: 0,
                blocked: BTreeMap::new(),
                inbox: Cursor::default(),
                pending: BTreeMap::new(),
                alarms: BTreeMap::new(),
                state: None,
                split: None,
            });
        };
        let saved: Self = serde_json::from_slice(&bytes).map_err(encoding)?;
        if saved.state.is_some() == saved.split.is_some() {
            return Err(encoding("the state file needs one of `state` and `split`"));
        }
        Ok(saved)
    }

    fn write<H: Host>(&self, ctx: &mut Context<'_, H>) -> Result<(), HostError>
    where
        S: Serialize,
        I: Serialize,
    {
        let bytes = serde_json::to_vec(self).map_err(encoding)?;
        ctx.write_file(STATE_PATH, &bytes)
    }
}

fn encoding(e: impl std::fmt::Display) -> HostError {
    HostError::Encoding(e.to_string())
}

fn json_of(event: &Event) -> Result<Value, HostError> {
    Profile::serialized(event)
        .and_then(|v| v.deserialized())
        .map_err(encoding)
}

fn text(value: &Value, field: &str) -> Result<String, HostError> {
    value[field]
        .as_str()
        .map(str::to_owned)
        .ok_or(HostError::InvalidArgument)
}

/// Takes one wake of coglet `C`. Call it from the `#[coglet]` entry point.
pub fn run<C: Coglet, H: Host>(
    ctx: &mut Context<'_, H>,
    events: &[Event],
) -> Result<(), HostError> {
    let coglet = C::open(&mut |path| ctx.read_file(path))?;
    let mut saved = Saved::<C::State, Value>::read(ctx)?;
    if saved.split.is_some() {
        return Err(encoding("the state is split: run_split reads it"));
    }
    let mut state = saved.state.take().unwrap_or_default();
    take(&coglet, ctx, events, &mut saved, &mut state)?;
    saved.state = Some(state);
    saved.write(ctx)
}

/// [`run`] for a coglet that can keep its state in several files.
pub fn run_split<C: Split, H: Host>(
    ctx: &mut Context<'_, H>,
    events: &[Event],
) -> Result<(), HostError> {
    let coglet = C::open(&mut |path| ctx.read_file(path))?;
    let mut saved = Saved::<C::State, C::Index>::read(ctx)?;
    let mut seen = BTreeMap::new();
    let mut state = match saved.split.take() {
        Some(index) => {
            let mut files = Files {
                disk: ctx,
                seen: &mut seen,
            };
            coglet.load(index, &mut files)?
        }
        None => saved.state.take().unwrap_or_default(),
    };
    take(&coglet, ctx, events, &mut saved, &mut state)?;
    if coglet.splits() {
        let mut files = Files {
            disk: ctx,
            seen: &mut seen,
        };
        saved.split = Some(coglet.save(&state, &mut files)?);
    } else {
        saved.state = Some(state);
    }
    saved.write(ctx)
}

/// Handles the events of a wake and writes the panel.
fn take<C: Coglet, H: Host, I>(
    coglet: &C,
    ctx: &mut Context<'_, H>,
    events: &[Event],
    saved: &mut Saved<C::State, I>,
    state: &mut C::State,
) -> Result<(), HostError> {
    for event in events {
        let value = json_of(event)?;
        let deliveries = if event.kind == "runtime.inbox" {
            let upto = value["payload"]["index"]
                .as_u64()
                .ok_or(HostError::InvalidArgument)?;
            read_inbox(ctx, &mut saved.inbox, upto)?
        } else {
            vec![value]
        };
        let known = identity(&saved.me, &event.source);
        if let Some(me) = &known {
            saved.me.clone_from(me);
        }
        let mut desk = Desk {
            ctx,
            me: known,
            correlation: event.correlation_id.clone(),
            held: &mut saved.held,
            sent: &mut saved.sent,
            blocked: &mut saved.blocked,
            pending: &mut saved.pending,
            alarms: &mut saved.alarms,
        };
        desk.release()?;
        desk.overdue()?;
        for value in deliveries {
            if let Some(input) = desk.receive(&value)? {
                let mut cx = Cx::at(desk.ctx.logical_time);
                coglet.handle(state, input, &mut cx)?;
                for effect in cx.effects {
                    desk.perform(effect)?;
                }
            }
        }
    }
    match coglet.panel(state, ctx.logical_time) {
        Some(panel) => {
            let bytes = serde_json::to_vec(&panel).map_err(encoding)?;
            ctx.write_file(PANEL_PATH, &bytes)?;
        }
        // An empty file is no panel: the code before this may have had one.
        None if ctx.read_file(PANEL_PATH)?.is_some_and(|p| !p.is_empty()) => {
            ctx.write_file(PANEL_PATH, &[])?;
        }
        None => {}
    }
    Ok(())
}

/// An action must carry the id of the coglet that stages it, but the ABI never
/// tells a guest its id. Events from the runtime itself carry it as `source`;
/// events from the host carry a digest of it, which is enough to notice that a
/// saved id belongs to the coglet this one was copied from.
fn identity(saved: &str, source: &str) -> Option<String> {
    if source.starts_with("coglet:") {
        return Some(source.into());
    }
    let digest = Sha256::digest(format!("coglet-hosted-surface-v1:{saved}"));
    let digest: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    (source.strip_prefix("surface:") == Some(&digest)).then(|| saved.into())
}

/// Rows up to and including `upto` that no earlier wake has read.
///
/// The host may remove rows it no longer needs and number the rest from zero.
/// Then the last row read is not where it was, and all that are there are new.
fn read_inbox<H: Host>(
    ctx: &mut Context<'_, H>,
    at: &mut Cursor,
    upto: u64,
) -> Result<Vec<Value>, HostError> {
    let (last, id) = &at.inbox_last;
    let starts_anew = if id.is_empty() {
        upto < at.inbox_index
    } else {
        // Another row may start elsewhere, so this can be the middle of one.
        let row = read_row(ctx, *last)?;
        row.is_none_or(|(line, _)| {
            serde_json::from_slice::<Value>(&line).map_or(true, |row| row["id"] != id.as_str())
        })
    };
    if starts_anew {
        *at = Cursor::default();
    }
    let mut rows = Vec::new();
    while at.inbox_index <= upto {
        let start = at.inbox_offset;
        let (line, end) = read_row(ctx, start)?.ok_or(HostError::InvalidArgument)?;
        let mut row: Value = serde_json::from_slice(&line).map_err(encoding)?;
        if row["index"].as_u64() != Some(at.inbox_index) {
            return Err(HostError::InvalidArgument);
        }
        at.inbox_index += 1;
        at.inbox_offset = end;
        at.inbox_last = (start, text(&row, "id")?);
        rows.push(row["event"].take());
    }
    Ok(rows)
}

/// The inbox line that starts at `start`, and where the next one does. `None` if
/// no whole line is there.
fn read_row<H: Host>(
    ctx: &mut Context<'_, H>,
    start: u64,
) -> Result<Option<(Vec<u8>, u64)>, HostError> {
    let mut line = Vec::new();
    loop {
        let at = start + line.len() as u64;
        let chunk = ctx.read_file_range(INBOX_PATH, at, CHUNK)?;
        let Some(chunk) = chunk.filter(|c| !c.is_empty()) else {
            return Ok(None);
        };
        let end = chunk.iter().position(|b| *b == b'\n');
        line.extend_from_slice(&chunk[..end.unwrap_or(chunk.len())]);
        if line.len() > MAX_ROW_BYTES {
            return Err(HostError::ResourceExhausted);
        }
        if end.is_some() {
            let next = start + line.len() as u64 + 1;
            return Ok(Some((line, next)));
        }
    }
}

fn shallow(value: &Value, levels: usize) -> bool {
    match value {
        Value::Array(items) => levels > 0 && items.iter().all(|v| shallow(v, levels - 1)),
        Value::Object(items) => levels > 0 && items.values().all(|v| shallow(v, levels - 1)),
        _ => true,
    }
}

/// Turns events into inputs and effects into host calls, and remembers which
/// outcome or timer belongs to which of them.
struct Desk<'d, 'c, H: Host> {
    ctx: &'d mut Context<'c, H>,
    me: Option<String>,
    correlation: String,
    held: &'d mut Vec<Held>,
    sent: &'d mut u64,
    blocked: &'d mut BTreeMap<String, Blocked>,
    pending: &'d mut BTreeMap<String, Pending>,
    alarms: &'d mut BTreeMap<String, Alarm>,
}

impl<H: Host> Desk<'_, '_, H> {
    /// What an event means to the handler; `None` when nothing is left for it.
    fn receive(&mut self, event: &Value) -> Result<Option<Input>, HostError> {
        let payload = &event["payload"];
        let result = match event["kind"].as_str().unwrap_or_default() {
            "runtime.timer" => {
                return Ok(match self.alarms.remove(&text(payload, "id")?) {
                    Some(Alarm::Named(name)) => Some(Input::Timer(name)),
                    Some(Alarm::Resend(to)) => {
                        self.resend(&to, ONE)?;
                        None
                    }
                    Some(Alarm::Wake) | None => None,
                });
            }
            "router.message" => {
                let message = Message {
                    from: text(payload, "sender_path")?,
                    from_id: text(payload, "sender_coglet_id")?,
                    kind: text(payload, "kind")?,
                    // Another coglet wrote this; garbage must not fault the receiver.
                    body: serde_json::from_str(&text(payload, "payload_json")?)
                        .ok()
                        .filter(|body| shallow(body, MAX_DEPTH))
                        .unwrap_or(Value::Null),
                };
                if message.kind == PING {
                    self.perform(Effect::Send(Send {
                        to: message.from,
                        kind: PONG.into(),
                        body: json!({"id": message.body["id"].as_str()}),
                    }))?;
                    return Ok(None);
                }
                return Ok(Some(Input::Message(message)));
            }
            FAULTED => {
                let fault = serde_json::from_value(payload.clone()).map_err(encoding)?;
                return Ok(Some(Input::Fault(fault)));
            }
            // Adapters answer free-form JSON inside one text field.
            "action.outcome" if payload["status"] == "succeeded" => {
                Ok(payload["result"]["payload_json"]
                    .as_str()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_else(|| payload["result"].clone()))
            }
            "action.outcome" | "runtime.action_rejected" => {
                Err(serde_json::from_value::<Failure>(payload["error"].clone())
                    .map_err(encoding)?)
            }
            other if other.starts_with("runtime.") => {
                self.perform(Effect::Log(format!("ignored event {other}")))?;
                return Ok(None);
            }
            other => {
                return Ok(Some(Input::Event {
                    kind: other.into(),
                    payload: payload.clone(),
                }));
            }
        };
        Ok(match (self.pending.remove(&text(payload, "id")?), result) {
            (Some(Pending::Call { tag }), result) => Some(Input::Outcome { tag, result }),
            (Some(Pending::Send(n, send)), Ok(_)) => {
                // The path is open again, so more of what waits can go.
                if let Some(blocked) = self.blocked.get_mut(&send.to)
                    && blocked.probe.is_none_or(|probe| probe == n)
                {
                    blocked.probe = None;
                    self.resend(&send.to, BATCH)?;
                }
                None
            }
            (Some(Pending::Send(n, send)), Err(failure)) => {
                let blocked = self.blocked.entry(send.to.clone()).or_default();
                let was_probe = blocked.probe == Some(n);
                if was_probe {
                    blocked.probe = None;
                }
                // A late sign of life is worth nothing.
                let sign = [PING, PONG].contains(&send.kind.as_str());
                if !failure.retryable || sign || blocked.tries > TRIES {
                    if was_probe && !blocked.waiting.is_empty() && failure.retryable && !sign {
                        // It is the path rather than this message, so the next one waits too.
                        // Not for long, or more comes in than goes out.
                        let at = self.ctx.logical_time + SECOND;
                        blocked.due = at;
                        self.alarm(Alarm::Resend(send.to.clone()), at)?;
                    } else if was_probe && !blocked.waiting.is_empty() {
                        // The next one may fare better.
                        self.resend(&send.to, ONE)?;
                    } else if blocked.waiting.is_empty() && blocked.probe.is_none() {
                        self.blocked.remove(&send.to);
                    }
                    return Ok(Some(Input::Undelivered {
                        to: send.to,
                        kind: send.kind,
                        body: send.body,
                        failure,
                    }));
                }
                let mut alarms = self.alarms.values();
                let set = alarms.any(|alarm| matches!(alarm, Alarm::Resend(to) if *to == send.to));
                if !set && blocked.probe.is_none() {
                    let at = self.ctx.logical_time + (SECOND << blocked.tries.min(6));
                    blocked.tries += 1;
                    blocked.due = at;
                    self.alarm(Alarm::Resend(send.to.clone()), at)?;
                }
                let blocked = self.blocked.get_mut(&send.to).expect("made above");
                blocked.waiting.insert(n, send);
                None
            }
            _ => None,
        })
    }

    fn perform(&mut self, effect: Effect) -> Result<(), HostError> {
        match effect {
            Effect::Send(send) => self.send(send),
            Effect::Call {
                tag,
                capability,
                args,
            } => self.act(&capability, &args, Pending::Call { tag }),
            Effect::Timer { name, at } => {
                self.alarms
                    .retain(|_, alarm| !matches!(alarm, Alarm::Named(n) if *n == name));
                self.alarm(Alarm::Named(name), at)
            }
            Effect::Log(message) => self.ctx.log(&LogEntry {
                level: "info".into(),
                message,
                fields: Default::default(),
            }),
        }
    }

    fn send(&mut self, send: Send) -> Result<(), HostError> {
        let n = *self.sent;
        *self.sent += 1;
        match self.blocked.get_mut(&send.to) {
            Some(b) if (b.probe.is_some() || !b.waiting.is_empty()) && send.kind != PING => {
                b.waiting.insert(n, send);
                Ok(())
            }
            _ => self.emit(n, send),
        }
    }

    /// Sends the first ones that wait for this path, up to about so many bytes. If the last
    /// of them arrives, the others follow. All at once could be more than a step may send, and
    /// then no step would ever succeed.
    fn resend(&mut self, to: &str, bytes: usize) -> Result<(), HostError> {
        self.alarms
            .retain(|_, alarm| !matches!(alarm, Alarm::Resend(t) if t == to));
        let Some(blocked) = self.blocked.get_mut(to) else {
            return Ok(());
        };
        let (mut size, mut now) = (0, Vec::new());
        while let Some((n, send)) = blocked.waiting.pop_first() {
            size += send.body.to_string().len();
            now.push((n, send));
            if size >= bytes || now.len() == BATCH_LEN {
                break;
            }
        }
        if bytes == BATCH && blocked.waiting.is_empty() {
            self.blocked.remove(to);
        } else {
            blocked.probe = now.last().map(|(n, _)| *n);
            // Its outcome may get lost too. One that comes later than this doesn't release
            // the rest, so if all outcomes are that late, one message goes out at a time.
            blocked.due = self.ctx.logical_time.saturating_add(10 * LOST_AFTER);
        }
        for (n, send) in now {
            self.emit(n, send)?;
        }
        Ok(())
    }

    /// Sends the first message of a path for which a timer or an outcome got lost. Nothing else
    /// would, and all that is said to that path later waits behind it. Other such paths have
    /// their turn with the next events.
    fn overdue(&mut self) -> Result<(), HostError> {
        let now = self.ctx.logical_time;
        let late = |b: &Blocked| !b.waiting.is_empty() && now > b.due.saturating_add(LOST_AFTER);
        let mut late = self.blocked.iter().filter(|(_, b)| late(b));
        match late.next().map(|(to, _)| to.clone()) {
            Some(to) => self.resend(&to, ONE),
            None => Ok(()),
        }
    }

    fn emit(&mut self, n: u64, send: Send) -> Result<(), HostError> {
        let args = json!({
            "target_path": send.to, "kind": send.kind,
            "payload_json": send.body.to_string(),
            "correlation_id": self.correlation,
        });
        self.act("router.send", &args, Pending::Send(n, send))
    }

    fn act(&mut self, capability: &str, args: &Value, pending: Pending) -> Result<(), HostError> {
        let Some(me) = self.me.clone() else {
            if self.held.is_empty() {
                self.alarm(Alarm::Wake, self.ctx.logical_time)?;
            }
            self.held.push(Held {
                capability: capability.into(),
                args: args.clone(),
                correlation: self.correlation.clone(),
                pending,
            });
            return Ok(());
        };
        let id = self.ctx.next_id()?;
        self.ctx.emit(&Action {
            id: id.clone(),
            coglet: me,
            capability: capability.into(),
            args: json_to_cbor(args)?.deserialized().map_err(encoding)?,
            deadline: self.ctx.logical_time.saturating_add(ACTION_DEADLINE),
            correlation_id: self.correlation.clone(),
        })?;
        self.pending.insert(id, pending);
        Ok(())
    }

    /// Stages what waited for the id, before anything newer.
    fn release(&mut self) -> Result<(), HostError> {
        if self.me.is_none() {
            return Ok(());
        }
        let current = self.correlation.clone();
        for held in std::mem::take(self.held) {
            self.correlation = held.correlation;
            self.act(&held.capability, &held.args, held.pending)?;
        }
        self.correlation = current;
        Ok(())
    }

    fn alarm(&mut self, alarm: Alarm, at: u64) -> Result<(), HostError> {
        let id = self.ctx.next_id()?;
        self.ctx.timer(&id, at)?;
        self.alarms.insert(id, alarm);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
