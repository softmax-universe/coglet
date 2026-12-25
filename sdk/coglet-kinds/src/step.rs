//! The base every coglet type is written against.
//!
//! The host hands a coglet a batch of events and throws the instance away after
//! each wake. [`run`] turns that into: load the saved state, handle one
//! [`Input`] at a time, then save the state and stage every effect in the same
//! commit. A handler that fails or traps leaves neither state nor effects.
use crate::contract::Failure;
use crate::manage::{FAULTED, Fault, Manage};
use crate::panel::{PANEL_PATH, Panel};
use coglet_guest_rust::chat::json_to_cbor;
use coglet_guest_rust::{Action, Context, Event, Host, HostError, LogEntry};
use coglet_types::Value as Profile;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const STATE_PATH: &str = "/data/state.json";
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

#[derive(Default, Serialize, Deserialize)]
struct Saved<S> {
    me: String,
    held: Vec<Held>,
    sent: u64,
    blocked: BTreeMap<String, Blocked>,
    #[serde(flatten)]
    inbox: Cursor,
    /// Actions without an outcome and timers that have not fired, by host id.
    pending: BTreeMap<String, Pending>,
    alarms: BTreeMap<String, Alarm>,
    state: S,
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
    let mut saved: Saved<C::State> = match ctx.read_file(STATE_PATH)? {
        Some(bytes) => serde_json::from_slice(&bytes).map_err(encoding)?,
        None => Saved::default(),
    };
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
                coglet.handle(&mut saved.state, input, &mut cx)?;
                for effect in cx.effects {
                    desk.perform(effect)?;
                }
            }
        }
    }
    match coglet.panel(&saved.state, ctx.logical_time) {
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
    let bytes = serde_json::to_vec(&saved).map_err(encoding)?;
    ctx.write_file(STATE_PATH, &bytes)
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
                        let at = self.ctx.logical_time + (SECOND << 6);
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
            // Its outcome may get lost too. One that is only late does no harm.
            blocked.due = self.ctx.logical_time.saturating_add(LOST_AFTER);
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
mod tests {
    use super::*;
    use crate::panel::Metric;

    #[test]
    fn a_copy_does_not_keep_the_id_of_its_original() {
        let (original, copy) = ("coglet:aa", "coglet:bb");
        let digest = Sha256::digest(b"coglet-hosted-surface-v1:coglet:aa");
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let source = format!("surface:{hex}");
        assert_eq!(identity(original, &source).as_deref(), Some(original));
        assert_eq!(identity(copy, &source), None);
        assert_eq!(identity(original, copy).as_deref(), Some(copy));
    }

    /// Files and staged actions of one coglet, without a runtime.
    #[derive(Default)]
    struct Fake {
        files: BTreeMap<String, Vec<u8>>,
        actions: Vec<Value>,
        timers: Vec<Value>,
        inbox: u64,
        step: u64,
        now: u64,
    }
    impl Host for Fake {
        fn call(&mut self, op: coglet_guest_rust::Operation, bytes: &[u8]) -> i32 {
            let value = coglet_types::decode_profile(bytes)
                .unwrap()
                .deserialized()
                .unwrap();
            match op {
                coglet_guest_rust::Operation::Emit => self.actions.push(value),
                coglet_guest_rust::Operation::Timer => self.timers.push(value),
                _ => {}
            }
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
            let rest = self.files[path].get(offset as usize..).unwrap_or(&[]);
            Ok(Some(rest[..rest.len().min(limit)].to_vec()))
        }
        fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
            self.files.insert(path.into(), bytes.into());
            Ok(())
        }
    }
    impl Fake {
        fn wake(&mut self, kind: &str, payload: Value) -> Result<(), HostError> {
            let source = format!("coglet:{}", "a".repeat(64));
            let event = json!({"source": source, "kind": kind, "seq": 0, "logical_time": 0,
                "payload": payload, "correlation_id": "0".repeat(32)});
            let event = json_to_cbor(&event).unwrap().deserialized().unwrap();
            self.step += 1;
            let now = self.now;
            run::<Echo, _>(&mut Context::new(self, self.step, now, 0), &[event])
        }
        fn message(&mut self, kind: &str, payload: &str) -> Result<(), HostError> {
            self.wake(
                "router.message",
                json!({"sender_path": "/a", "sender_coglet_id": "", "kind": kind, "payload_json": payload}),
            )
        }
        /// Puts an answer into the inbox without waking the coglet.
        fn row(&mut self, action: &Value, mut payload: Value) {
            payload["id"] = action["id"].clone();
            let row = json!({"index": self.inbox, "id": action["id"],
                "event": {"kind": "action.outcome", "payload": payload}});
            let inbox = self.files.entry(INBOX_PATH.into()).or_default();
            inbox.extend(format!("{row}\n").bytes());
            self.inbox += 1;
        }
        fn answer(&mut self, action: &Value, payload: Value) {
            self.row(action, payload);
            self.wake("runtime.inbox", json!({"index": self.inbox - 1, "id": ""}))
                .unwrap();
        }
        fn sent(&mut self) -> (Vec<Value>, Vec<String>) {
            let actions = std::mem::take(&mut self.actions);
            let bodies = actions
                .iter()
                .map(|a| a["args"]["payload_json"].as_str().unwrap().into());
            (actions.clone(), bodies.collect())
        }
    }
    /// Sends every message back and keeps the last one.
    struct Echo;
    impl Coglet for Echo {
        type State = Value;
        fn open(_: &mut ReadCode<'_>) -> Result<Self, HostError> {
            Ok(Self)
        }
        fn handle(&self, state: &mut Value, input: Input, cx: &mut Cx) -> Result<(), HostError> {
            match input {
                Input::Message(m) => {
                    cx.send(&m.from, &m.kind, m.body.clone());
                    *state = m.body;
                }
                Input::Event { kind, payload } => cx.send("/b", &kind, payload),
                _ => {}
            }
            Ok(())
        }
        fn panel(&self, state: &Value, now: u64) -> Option<Panel> {
            let shown = state.as_u64()?;
            Some(Panel::new().metrics(
                "Echo",
                [Metric::new("last", shown), Metric::new("now", now)],
            ))
        }
    }

    #[test]
    fn the_panel_follows_the_state_and_goes_away_with_it() {
        let mut host = Fake::default();
        host.message("x.y", "\"no number\"").unwrap();
        assert!(!host.files.contains_key(PANEL_PATH));
        host.message("x.y", "7").unwrap();
        let panel: Value = serde_json::from_slice(&host.files[PANEL_PATH]).unwrap();
        assert_eq!(
            panel,
            json!({"version": 1, "sections": [{"type": "metrics", "title": "Echo", "items": [
                {"name": "last", "value": 7}, {"name": "now", "value": 0}]}]})
        );
        host.message("x.y", "\"no number\"").unwrap();
        assert!(host.files[PANEL_PATH].is_empty());
    }

    #[test]
    fn nesting_cannot_make_the_state_unreadable() {
        let mut host = Fake::default();
        for depth in [60, 65, 120, 5000] {
            for kind in ["x.y", PING] {
                let body = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
                host.message(kind, &body).unwrap();
            }
        }
        host.message("x.y", "1").unwrap();
        let bodies = host.sent().1;
        assert!(bodies[0].starts_with("[[["));
        assert_eq!(bodies[2..].iter().filter(|b| b.starts_with('[')).count(), 0);
    }

    #[test]
    fn events_of_adapters_reach_the_handler_and_unknown_ones_of_the_runtime_do_not() {
        let mut host = Fake::default();
        host.message("x.y", "1").unwrap();
        let payload = json!({"session": "a", "payload_json": "{"});
        host.wake("session.settled", payload.clone()).unwrap();
        host.wake("runtime.novelty", json!({})).unwrap();
        let (actions, bodies) = host.sent();
        assert_eq!(bodies, ["1", &payload.to_string()]);
        assert_eq!(actions[1]["args"]["kind"], "session.settled");
    }

    #[test]
    fn answers_are_read_when_the_host_has_removed_the_ones_before() {
        let mut host = Fake::default();
        let no = json!({"status": "failed",
            "error": {"code": "unavailable", "message": "", "retryable": true}});
        let yes = json!({"status": "succeeded", "result": {}});
        for (n, removed) in [false, true, false, true, true].into_iter().enumerate() {
            host.message("x.y", &n.to_string()).unwrap();
            host.message("x.y", "\"other\"").unwrap();
            let (sent, bodies) = host.sent();
            assert_eq!(bodies[0], n.to_string());
            if removed {
                host.files.insert(INBOX_PATH.into(), Vec::new());
                host.inbox = 0;
            }
            // The wake for the first new row gets lost, but not the row.
            host.row(&sent[0], no.clone());
            host.answer(&sent[1], yes.clone());
            let timer = host.timers.pop().expect("the refusal was read");
            host.wake("runtime.timer", timer).unwrap();
            let (again, _) = host.sent();
            host.answer(&again[0], yes.clone());
        }
    }

    #[test]
    fn a_state_from_before_rows_were_remembered_goes_on() {
        let mut host = Fake::default();
        host.message("x.y", "1").unwrap();
        let (sent, _) = host.sent();
        host.answer(&sent[0], json!({"status": "succeeded", "result": {}}));
        let state: Value = serde_json::from_slice(&host.files[STATE_PATH]).unwrap();
        let mut old = state.clone();
        old.as_object_mut().unwrap().remove("inbox_last").unwrap();
        host.files.insert(STATE_PATH.into(), old.to_string().into());
        host.message("x.y", "2").unwrap();
        let (sent, _) = host.sent();
        host.answer(&sent[0], json!({"status": "succeeded", "result": {}}));
        let state: Value = serde_json::from_slice(&host.files[STATE_PATH]).unwrap();
        assert_eq!(state["inbox_index"], 2);
        assert_eq!(state["pending"], json!({}));
    }

    #[test]
    fn refused_messages_are_sent_again_in_order() {
        let mut host = Fake::default();
        host.message("x.y", "1").unwrap();
        host.message("x.y", "2").unwrap();
        let (first, _) = host.sent();
        let no = json!({"status": "failed",
            "error": {"code": "unavailable", "message": "", "retryable": true}});
        host.answer(&first[0], no.clone());
        host.message("x.y", "3").unwrap();
        host.answer(&first[1], no);
        assert!(host.sent().1.is_empty());
        assert_eq!(host.timers.len(), 1);
        let timer = host.timers.remove(0);
        host.wake("runtime.timer", timer).unwrap();
        // One of them is enough to see that the path is still closed.
        let (again, bodies) = host.sent();
        assert_eq!(bodies, ["1"]);
        let no = json!({"status": "failed",
            "error": {"code": "unavailable", "message": "", "retryable": true}});
        host.message("x.y", "4").unwrap();
        host.answer(&again[0], no);
        assert!(host.sent().1.is_empty());
        let timer = host.timers.remove(0);
        host.wake("runtime.timer", timer).unwrap();
        let (again, bodies) = host.sent();
        assert_eq!(bodies, ["1"]);
        let yes = json!({"status": "succeeded", "result": {}});
        host.answer(&again[0], yes.clone());
        let (rest, bodies) = host.sent();
        assert_eq!(bodies, ["2", "3", "4"]);
        for action in &rest {
            host.answer(action, yes.clone());
        }
        host.message("x.y", "5").unwrap();
        assert_eq!(host.sent().1, ["5"]);
        assert!(host.timers.is_empty());
    }

    #[test]
    fn a_long_queue_goes_out_in_parts() {
        let mut host = Fake::default();
        let big = format!("\"{}\"", "x".repeat(BATCH / 4));
        host.message("x.y", "1").unwrap();
        let (first, _) = host.sent();
        let no = json!({"status": "failed",
            "error": {"code": "unavailable", "message": "", "retryable": true}});
        let yes = json!({"status": "succeeded", "result": {}});
        host.answer(&first[0], no.clone());
        for _ in 0..9 {
            host.message("x.y", &big).unwrap();
        }
        let timer = host.timers.remove(0);
        host.wake("runtime.timer", timer).unwrap();
        let (probe, _) = host.sent();
        host.answer(&probe[0], yes.clone());
        let (part, _) = host.sent();
        assert_eq!(part.len(), 4);
        // One of them is refused. It waits for the last one and goes with the next part.
        host.answer(&part[0], no);
        for action in &part[1..3] {
            host.answer(action, yes.clone());
        }
        assert!(host.sent().0.is_empty() && host.timers.is_empty());
        host.answer(&part[3], yes.clone());
        let (part, _) = host.sent();
        assert_eq!(part.len(), 4);
        for action in &part {
            host.answer(action, yes.clone());
        }
        let (rest, _) = host.sent();
        assert_eq!(rest.len(), 2);
        for action in &rest {
            host.answer(action, yes.clone());
        }
        host.message("x.y", "2").unwrap();
        assert_eq!(host.sent().1, ["2"]);
    }

    #[test]
    fn one_that_never_arrives_keeps_no_other_back() {
        let mut host = Fake::default();
        host.message("x.y", "1").unwrap();
        host.message("x.y", "2").unwrap();
        let (first, _) = host.sent();
        let error = |retryable: bool| {
            json!({"status": "failed",
                "error": {"code": "unavailable", "message": "", "retryable": retryable}})
        };
        host.answer(&first[0], error(true));
        host.answer(&first[1], error(true));
        let timer = host.timers.remove(0);
        host.wake("runtime.timer", timer).unwrap();
        let (probe, _) = host.sent();
        host.answer(&probe[0], error(false));
        assert_eq!(host.sent().1, ["2"]);
        // Its outcome gets lost.
        host.message("x.y", "3").unwrap();
        host.now = 2 * LOST_AFTER + 1;
        host.message("x.y", "4").unwrap();
        assert_eq!(host.sent().1, ["3"]);
    }

    #[test]
    fn a_path_closed_for_a_day_is_tried_once_a_minute() {
        let mut host = Fake::default();
        host.message("x.y", "1").unwrap();
        host.message("x.y", "2").unwrap();
        let (first, _) = host.sent();
        let no = json!({"status": "failed",
            "error": {"code": "unavailable", "message": "", "retryable": true}});
        host.answer(&first[0], no.clone());
        host.answer(&first[1], no.clone());
        for _ in 0..TRIES + 1 {
            let timer = host.timers.remove(0);
            host.wake("runtime.timer", timer).unwrap();
            let (probe, bodies) = host.sent();
            assert_eq!(bodies, ["1"]);
            host.answer(&probe[0], no.clone());
        }
        // The first one is given up, and the other one waits for the next timer.
        assert!(host.sent().1.is_empty());
        let timer = host.timers.remove(0);
        host.wake("runtime.timer", timer).unwrap();
        assert_eq!(host.sent().1, ["2"]);
    }

    #[test]
    fn a_lost_timer_keeps_no_message_back() {
        let mut host = Fake::default();
        host.message("x.y", "1").unwrap();
        let (first, _) = host.sent();
        let no = json!({"status": "failed",
            "error": {"code": "unavailable", "message": "", "retryable": true}});
        host.answer(&first[0], no);
        let timer = host.timers.remove(0);
        host.now = SECOND + LOST_AFTER;
        host.message("x.y", "2").unwrap();
        assert!(host.sent().1.is_empty(), "it may still come");
        host.now += 1;
        host.message("x.y", "3").unwrap();
        let (probe, bodies) = host.sent();
        assert_eq!(bodies, ["1"]);
        host.answer(&probe[0], json!({"status": "succeeded", "result": {}}));
        assert_eq!(host.sent().1, ["2", "3"]);
        host.wake("runtime.timer", timer).unwrap();
        assert!(host.sent().1.is_empty(), "each goes out once");
    }
}
