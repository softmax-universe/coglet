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
pub(super) struct State {
    pub(super) next_index: u64,
    // Absent only in pre-cursor snapshots; preserve their canonical encoding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) byte_cursor: Option<u64>,
    pub(super) memory: Memory,
    pub(super) replies: Vec<Value>,
}
pub(super) trait Storage<H: Host> {
    const SQLITE: bool;
    fn load(&mut self, ctx: &mut Context<'_, H>) -> Result<Option<State>, HostError>;
    fn prepare(
        &mut self,
        _ctx: &mut Context<'_, H>,
        _memory: &mut Memory,
        _cmd: &Command,
    ) -> Result<(), HostError> {
        Ok(())
    }
    fn save(&mut self, ctx: &mut Context<'_, H>, state: State) -> Result<(), HostError>;
}
struct Files;
impl<H: Host> Storage<H> for Files {
    const SQLITE: bool = false;
    fn load(&mut self, ctx: &mut Context<'_, H>) -> Result<Option<State>, HostError> {
        let Some(bytes) = ctx.read_file(STATE)? else {
            return Ok(None);
        };
        let s: State = read(&bytes, MAX_STATE)?;
        if serde_json::to_vec(&s).map_err(invalid)? != bytes {
            return Err(HostError::InvalidArgument);
        }
        Ok(Some(s))
    }
    fn save(&mut self, ctx: &mut Context<'_, H>, state: State) -> Result<(), HostError> {
        let bytes = serde_json::to_vec(&state).map_err(invalid)?;
        if bytes.len() > MAX_STATE {
            return Err(HostError::ResourceExhausted);
        }
        ctx.write_file(STATE, &bytes)
    }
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
    /// Exact entity and caller-supplied logical time; never chooses by recency.
    Belief {
        #[serde(default)]
        entity: Option<String>,
        predicate: String,
        at: u64,
    },
    BeliefDensity {
        at: u64,
    },
    Bundle {
        id: String,
        context: super::composition::BundleContext,
    },
    Safety,
    AgentBlocks,
    OwnerSummary {
        bounds: super::world::Bounds,
    },
    UndoSnapshot {
        scope_id: String,
    },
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
#[cfg_attr(
    all(feature = "coworld", not(feature = "database")),
    coglet_guest_rust::coglet
)]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    wake_storage(ctx, events, &mut Files)
}
pub(super) fn wake_storage<H: Host, S: Storage<H>>(
    ctx: &mut Context<'_, H>,
    events: &[Event],
    storage: &mut S,
) -> Result<(), HostError> {
    if events.is_empty() || events.len() > 16 {
        return Err(HostError::ResourceExhausted);
    }
    let config: Config = read(
        &ctx.read_file(CONFIG)?.ok_or(HostError::InvalidArgument)?,
        1024,
    )?;
    let mut state = match storage.load(ctx)? {
        Some(mut s) => {
            s.memory.sqlite = S::SQLITE;
            s.memory.validate().map_err(invalid)?;
            if s.memory.coworld() != config.coworld {
                return Err(HostError::InvalidArgument);
            }
            if s.replies.len() > 16 {
                return Err(HostError::InvalidArgument);
            }
            crate::coworld::bounded(&s.replies, 65536).map_err(invalid)?;
            s
        }
        None => State {
            next_index: 0,
            byte_cursor: Some(0),
            memory: Memory::new(config.coworld.clone()).map_err(invalid)?,
            replies: vec![],
        },
    };
    state.memory.sqlite = S::SQLITE;
    // One-time migration: the previously committed prefix was at most MAX_BYTES.
    // Read only that bounded prefix, even if later appends already exceed the old cap.
    let mut changed = state.byte_cursor.is_none();
    if state.byte_cursor.is_none() {
        let mut cursor = 0;
        if state.next_index > 0 {
            let prefix = ctx
                .read_file_range(INBOX, 0, crate::coworld::MAX_BYTES + 1)?
                .ok_or(HostError::InvalidArgument)?;
            let mut count = 0;
            for (i, b) in prefix.iter().enumerate() {
                if *b == b'\n' {
                    count += 1;
                    if count == state.next_index {
                        cursor = i as u64 + 1;
                        break;
                    }
                }
            }
            if cursor == 0 || cursor > crate::coworld::MAX_BYTES as u64 {
                return Err(HostError::InvalidArgument);
            }
        }
        state.byte_cursor = Some(cursor);
    }
    let cursor = state.byte_cursor.ok_or(HostError::InvalidArgument)?;
    if (cursor == 0) != (state.next_index == 0)
        || (cursor > 0 && ctx.read_file_range(INBOX, cursor - 1, 1)?.as_deref() != Some(b"\n"))
    {
        return Err(HostError::InvalidArgument);
    }
    let mut replies = Vec::new();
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
        // Runtime inbox notifications are trusted indexes into an immutable log.
        // Already committed notifications cannot cause effects or replace receipts.
        if (position as u64) < state.next_index {
            continue;
        }
        if position as u64 != state.next_index {
            return Err(HostError::Conflict);
        }
        let cursor = state.byte_cursor.ok_or(HostError::InvalidArgument)?;
        let bytes = ctx
            .read_file_range(INBOX, cursor, 65537)?
            .ok_or(HostError::InvalidArgument)?;
        let end = bytes
            .iter()
            .position(|b| *b == b'\n')
            .ok_or(HostError::ResourceExhausted)?;
        let row_bytes = &bytes[..end];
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
        // A bound row receives a terminal reply even when its command refuses.
        // Otherwise stale CAS/invalid queries would poison the immutable inbox.
        let command = serde_json::from_value(row["event"]["payload"].clone());
        // Storage failures abort the unit. Only command errors become receipts.
        if let Ok(cmd) = &command {
            storage.prepare(ctx, &mut state.memory, cmd)?;
        }
        let outcome = (|| -> Result<(Value, bool), HostError> {
            let command: Command = command.map_err(invalid)?;
            let value = match command {
                Command::Write {
                    coworld,
                    expected_revision,
                    write,
                } => {
                    match state.memory.write(&coworld, expected_revision, write) {
                        Err(super::Error::TooLargeForUndo) => {
                            return Ok((json!({"error":"too_large_for_undo"}), false));
                        }
                        result => result.map_err(invalid)?,
                    }
                    return Ok((json!({"revision":state.memory.revision()}), false));
                }
                Command::Query { coworld, query } => {
                    if coworld != config.coworld {
                        return Err(HostError::InvalidArgument);
                    }
                    match query {
                        Query::Belief {
                            entity,
                            predicate,
                            at,
                        } => state
                            .memory
                            .resolve_belief(&coworld, entity.as_deref(), &predicate, at)
                            .map_err(invalid)?,
                        Query::BeliefDensity { at } => {
                            state.memory.belief_density(&coworld, at).map_err(invalid)?
                        }
                        Query::Bundle { id, context } => json!(
                            state
                                .memory
                                .bundle(&coworld, &id, &context)
                                .map_err(invalid)?
                        ),
                        Query::Safety => state.memory.safety_snapshot(),
                        Query::AgentBlocks => state.memory.agent_blocks(),
                        Query::OwnerSummary { bounds } => {
                            state.memory.owner_summary(&bounds).map_err(invalid)?
                        }
                        Query::UndoSnapshot { scope_id } => {
                            json!(state.memory.undo_snapshot(&scope_id).map_err(invalid)?)
                        }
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
        state.next_index = state
            .next_index
            .checked_add(1)
            .ok_or(HostError::ResourceExhausted)?;
        state.byte_cursor = Some(
            cursor
                .checked_add(end as u64 + 1)
                .ok_or(HostError::ResourceExhausted)?,
        );
        changed = true;
    }
    if changed {
        crate::coworld::bounded(&replies, 65536).map_err(invalid)?;
        if !replies.is_empty() {
            state.replies = replies;
        }
        storage.save(ctx, state)?;
    }
    Ok(())
}
