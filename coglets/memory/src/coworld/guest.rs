//! Separate trusted-local component, not the ADR-0048 private-corpus guest.
//! Runtime must discard all writes on errors; runners admit/read with current authority.
use crate::coworld::{Memory, Write, world::Point};
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const CONFIG: &str = "/code/memory/coworld.json";
pub const STATE: &str = "/data/coworld-memory.json";
const INBOX: &str = "/data/inbox.jsonl";
const MAX_STATE: usize = 2 * crate::coworld::MAX_BYTES;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    coworld: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    next_index: u64,
    memory: Memory,
    replies: Vec<Value>,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "method", deny_unknown_fields)]
pub enum Command {
    #[serde(rename = "memory.write")]
    Write {
        coworld: String,
        expected_revision: u64,
        write: Write,
    },
    #[serde(rename = "memory.query")]
    Query { coworld: String, query: Query },
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Query {
    Safety,
    AgentBlocks,
    Voxel {
        at: Point,
    },
    World {
        revision: u64,
        offset: usize,
        limit: usize,
    },
    Skills {
        intent: String,
        capabilities: Vec<String>,
        k: usize,
    },
}
fn invalid<T>(_: T) -> HostError {
    HostError::InvalidArgument
}
fn read<T: for<'a> Deserialize<'a>>(bytes: &[u8], max: usize) -> Result<T, HostError> {
    if bytes.len() > max {
        return Err(HostError::ResourceExhausted);
    }
    let value: Value = serde_json::from_slice(bytes).map_err(invalid)?;
    if !value.is_object() {
        return Err(HostError::InvalidArgument);
    }
    serde_json::from_value(value).map_err(invalid)
}
#[cfg_attr(feature = "coworld", coglet_guest_rust::coglet)]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    if events.is_empty() || events.len() > 16 {
        return Err(HostError::ResourceExhausted);
    }
    let config: Config = read(
        &ctx.read_file(CONFIG)?.ok_or(HostError::InvalidArgument)?,
        1024,
    )?;
    let mut state = match ctx.read_file(STATE)? {
        Some(bytes) => {
            let s: State = read(&bytes, MAX_STATE)?;
            Memory::decode(&s.memory.encode().map_err(invalid)?, &config.coworld)
                .map_err(invalid)?;
            if serde_json::to_vec(&s).map_err(invalid)? != bytes || s.replies.len() > 16 {
                return Err(HostError::InvalidArgument);
            }
            crate::coworld::bounded(&s.replies, 65536).map_err(invalid)?;
            s
        }
        None => State {
            next_index: 0,
            memory: Memory::new(config.coworld.clone()).map_err(invalid)?,
            replies: vec![],
        },
    };
    let inbox = ctx.read_file(INBOX)?.unwrap_or_default();
    if inbox.len() > crate::coworld::MAX_BYTES || (!inbox.is_empty() && !inbox.ends_with(b"\n")) {
        return Err(HostError::ResourceExhausted);
    }
    let lines: Vec<_> = inbox.split(|b| *b == b'\n').collect();
    if state.next_index > (lines.len() - 1) as u64 {
        return Err(HostError::InvalidArgument);
    }
    let mut replies = Vec::new();
    let mut changed = false;
    for e in events {
        if e.kind == "runtime.manage_step" {
            continue;
        }
        if e.kind != "runtime.inbox" {
            return Err(HostError::InvalidArgument);
        }
        let position = e
            .payload
            .get("index")
            .and_then(coglet_types::Value::as_integer)
            .and_then(|v| usize::try_from(v).ok())
            .ok_or(HostError::InvalidArgument)?;
        let row_bytes = lines.get(position).ok_or(HostError::InvalidArgument)?;
        let row: Value = read(row_bytes, 65536)?;
        // Decode JSON directly: arbitrary_precision's private Number serializer
        // is not a CBOR integer when workspace features are unified.
        let wire: coglet_types::Value = serde_json::from_slice(row_bytes).map_err(invalid)?;
        coglet_types::validate("abi::inbox-message", &wire).map_err(invalid)?;
        let inner: Event = serde_json::from_value(row["event"].clone()).map_err(invalid)?;
        if serde_json::to_vec(&row).map_err(invalid)? != *row_bytes
            || row["index"].as_u64() != Some(position as u64)
            || row["id"].as_str() != e.payload.get("id").and_then(coglet_types::Value::as_text)
            || row["sender"].as_str() != Some(inner.source.as_str())
            || inner.correlation_id != e.correlation_id
            || inner.kind != "memory.command"
        {
            return Err(HostError::InvalidArgument);
        }
        if (position as u64) < state.next_index {
            continue;
        }
        if position as u64 != state.next_index {
            return Err(HostError::Conflict);
        }
        // A bound row receives a terminal reply even when its command refuses.
        // Otherwise stale CAS/invalid queries would poison the immutable inbox.
        let outcome = (|| -> Result<(Value, bool), HostError> {
            let command: Command =
                serde_json::from_value(row["event"]["payload"].clone()).map_err(invalid)?;
            let value = match command {
                Command::Write {
                    coworld,
                    expected_revision,
                    write,
                } => {
                    state
                        .memory
                        .write(&coworld, expected_revision, write)
                        .map_err(invalid)?;
                    return Ok((json!({"revision":state.memory.revision()}), false));
                }
                Command::Query { coworld, query } => {
                    if coworld != config.coworld {
                        return Err(HostError::InvalidArgument);
                    }
                    match query {
                        Query::Safety => state.memory.safety_snapshot(),
                        Query::AgentBlocks => state.memory.agent_blocks(),
                        Query::Voxel { at } => json!(state.memory.world().occupancy(at)),
                        Query::World {
                            revision,
                            offset,
                            limit,
                        } => {
                            if revision != state.memory.revision() {
                                return Err(HostError::Conflict);
                            }
                            state.memory.world().page(offset, limit).map_err(invalid)?
                        }
                        Query::Skills {
                            intent,
                            capabilities,
                            k,
                        } => json!(
                            state
                                .memory
                                .retrieve(&coworld, &intent, &capabilities, k)
                                .map_err(invalid)?
                        ),
                    }
                }
            };
            Ok((value, true))
        })();
        let mut reply = json!({"inbox_id":row["id"], "revision":state.memory.revision()});
        match outcome {
            Ok((value, is_query)) => {
                reply["value"] = value;
                // Only query payloads consume the variable budget. The 5536-byte
                // reserve covers all 16 fixed write/refusal receipts; never mask a commit.
                if is_query
                    && crate::coworld::bounded(
                        &reply,
                        60000usize
                            .saturating_sub(serde_json::to_vec(&replies).map_err(invalid)?.len()),
                    )
                    .is_err()
                {
                    reply = json!({"inbox_id":row["id"],"revision":state.memory.revision(),"error":"reply_too_large"});
                }
            }
            Err(_) => reply["error"] = json!("command_refused"),
        }
        replies.push(reply);
        state.next_index += 1;
        changed = true;
    }
    if changed {
        crate::coworld::bounded(&replies, 65536).map_err(invalid)?;
        state.replies = replies;
        let bytes = serde_json::to_vec(&state).map_err(invalid)?;
        if bytes.len() > MAX_STATE {
            return Err(HostError::ResourceExhausted);
        }
        ctx.write_file(STATE, &bytes)?;
    }
    Ok(())
}
