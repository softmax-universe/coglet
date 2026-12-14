//! Synthetic trusted-local executable recall. Labels are NOT authorization.
//! Requires the ordinary runtime transactional filesystem overlay.
pub mod commands;
use coglet_guest_rust::{Context, Event, Host, HostError};
use coglet_memory::recall::{Op, Store};
use commands::{Install, Reply, operation};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const INSTALL: &str = "/code/recall/install.json";
pub const STATE: &str = "/data/recall.json";
pub const INBOX: &str = "/data/inbox.jsonl";
pub const MAX_BATCH: usize = 16;
pub const MAX_JOURNAL: usize = 128;
pub const MAX_INBOX_BYTES: usize = 1024 * 1024;
pub const MAX_ROW_BYTES: usize = 16 * 1024;
pub const MAX_STATE_BYTES: usize = 1024 * 1024;
pub const MAX_REPLY_BYTES: usize = 128 * 1024;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub inbox_id: String,
    pub reply: Reply,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub version: u32,
    pub install: Install,
    pub next_index: usize,
    pub history: Vec<Op>,
    pub reply_start: usize,
    pub replies: Vec<Response>,
    /// SDK equality digest, not an authority or security hash.
    pub digest: u64,
}
fn invalid<T>(_: T) -> HostError {
    HostError::InvalidArgument
}
fn decode<T: serde::de::DeserializeOwned + Serialize>(
    b: &[u8],
    max: usize,
) -> Result<T, HostError> {
    if b.len() > max {
        return Err(HostError::ResourceExhausted);
    }
    let v: T = serde_json::from_slice(b).map_err(invalid)?;
    if serde_json::to_vec(&v).map_err(invalid)? != b {
        return Err(HostError::InvalidArgument);
    }
    Ok(v)
}
fn row(line: &[u8], position: usize) -> Result<(String, Event), HostError> {
    let value: Value = decode(line, MAX_ROW_BYTES)?;
    if !value.is_object() || value["index"].as_u64() != Some(position as u64) {
        return Err(HostError::InvalidArgument);
    }
    coglet_types::validate(
        "abi::inbox-message",
        &coglet_types::Value::serialized(&value).map_err(invalid)?,
    )
    .map_err(invalid)?;
    let e: Event = serde_json::from_value(value["event"].clone()).map_err(invalid)?;
    if value["sender"].as_str() != Some(e.source.as_str()) {
        return Err(HostError::InvalidArgument);
    }
    Ok((
        value["id"]
            .as_str()
            .ok_or(HostError::InvalidArgument)?
            .into(),
        e,
    ))
}
#[coglet_guest_rust::coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    if events.is_empty() || events.len() > MAX_BATCH {
        return Err(HostError::ResourceExhausted);
    }
    let install: Install = decode(
        &ctx.read_file(INSTALL)?.ok_or(HostError::InvalidArgument)?,
        32 * 1024,
    )?;
    let mut store = Store::new(install.config()?).map_err(invalid)?;
    let inbox = ctx.read_file(INBOX)?.unwrap_or_default();
    if inbox.len() > MAX_INBOX_BYTES {
        return Err(HostError::ResourceExhausted);
    }
    if !inbox.is_empty() && !inbox.ends_with(b"\n") {
        return Err(HostError::InvalidArgument);
    }
    let lines: Vec<_> = inbox.split(|b| *b == b'\n').collect();
    let mut state = match ctx.read_file(STATE)? {
        Some(bytes) => {
            let s: State = decode(&bytes, MAX_STATE_BYTES)?;
            if s.version != 1
                || s.install != install
                || s.history.len() > MAX_JOURNAL
                || s.next_index != s.history.len()
                || s.next_index >= lines.len()
                || s.reply_start > s.next_index
                || s.replies.len() > MAX_BATCH
                || s.next_index - s.reply_start != s.replies.len()
                || serde_json::to_vec(&s.replies).map_err(invalid)?.len() > MAX_REPLY_BYTES
            {
                return Err(HostError::InvalidArgument);
            }
            let mut replies = Vec::new();
            // Retain every operation; never deserialize a Store as authoritative state.
            // Re-derive from immutable installed bindings and inbox to catch remapping.
            for (n, op) in s.history.iter().enumerate() {
                let (id, e) = row(lines[n], n)?;
                if operation(&e, &install)? != *op {
                    return Err(HostError::Conflict);
                }
                let reply = Reply::try_from(store.apply(op).map_err(invalid)?)?;
                if n >= s.reply_start {
                    replies.push(Response {
                        inbox_id: id,
                        reply,
                    });
                }
            }
            if replies != s.replies || store.digest() != s.digest {
                return Err(HostError::Conflict);
            }
            s
        }
        None => State {
            version: 1,
            install: install.clone(),
            next_index: 0,
            history: vec![],
            reply_start: 0,
            replies: vec![],
            digest: store.digest(),
        },
    };
    let start = state.next_index;
    let mut replies = Vec::new();
    for e in events {
        if e.kind == "runtime.manage_step" {
            continue;
        }
        if e.kind != "runtime.inbox" {
            return Err(HostError::InvalidArgument);
        }
        let n = e
            .payload
            .get("index")
            .and_then(coglet_types::Value::as_integer)
            .and_then(|v| usize::try_from(v).ok())
            .ok_or(HostError::InvalidArgument)?;
        let (id, enclosed) = row(lines.get(n).ok_or(HostError::InvalidArgument)?, n)?;
        if e.payload.get("id").and_then(coglet_types::Value::as_text) != Some(id.as_str())
            || e.correlation_id != enclosed.correlation_id
        {
            return Err(HostError::InvalidArgument);
        }
        if n < state.next_index {
            continue;
        }
        if n != state.next_index {
            return Err(HostError::Conflict);
        }
        if state.history.len() == MAX_JOURNAL {
            return Err(HostError::ResourceExhausted);
        }
        let op = operation(&enclosed, &install)?;
        let reply = Reply::try_from(store.apply(&op).map_err(invalid)?)?;
        state.history.push(op);
        state.next_index += 1;
        replies.push(Response {
            inbox_id: id,
            reply,
        });
    }
    if state.next_index != start {
        state.reply_start = start;
        state.replies = replies;
        state.digest = store.digest();
        if serde_json::to_vec(&state.replies).map_err(invalid)?.len() > MAX_REPLY_BYTES {
            return Err(HostError::ResourceExhausted);
        }
        let bytes = serde_json::to_vec(&state).map_err(invalid)?;
        if bytes.len() > MAX_STATE_BYTES {
            return Err(HostError::ResourceExhausted);
        }
        // A single overlay write atomically binds cursor, journal and bounded replies.
        ctx.write_file(STATE, &bytes)?;
    }
    Ok(())
}
