//! ABI 1.0 guest for the Active Self-Managing Skills Coglet. Trusted-local `runtime.inbox` and
//! `runtime.timer` only: no capabilities, database, LLM or network.
//!
//! No state survives a step. Every write goes through the runtime's step transaction, so returning
//! an error discards all of them, including the inbox cursor. A malformed row therefore aborts the
//! whole batch; refusals by the skills engine are ordinary `Rejected` replies and commit.

mod store;

use coglet_actors::{Alarm, Event as ActorEvent, EventPayload, parse_json_rejecting_duplicate_keys};
use coglet_guest_rust::{Context, Event, Host, HostError};
use coglet_skills::{SkillsCoglet, SkillsConfig, SkillsIn, SkillsOut, StepMeta};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use store::{BASE_PREFIX, DATA_PREFIX, WasiFsStore};

pub const INBOX: &str = "/data/inbox.jsonl";
pub const CURSOR: &str = "/data/skills-cursor.json";
pub const REPLIES: &str = "/data/skills-replies.json";
pub const COMMAND_KIND: &str = "skills.command";
pub const COMMAND_VERSION: u32 = 1;
pub const MAX_BATCH: usize = 16;
pub const MAX_ROW_BYTES: usize = 64 * 1024;
pub const MAX_REPLIES_BYTES: usize = 256 * 1024;
/// Room kept for every reply's ids when a large one is truncated.
const REPLY_RESERVE: usize = 512;
const US_PER_MS: u64 = 1000;

/// Position of the first uncommitted inbox row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub next_index: u64,
    pub byte_cursor: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u32,
    command: SkillsIn,
}

/// What one event of the latest effective step produced. `TreeDelta` is omitted: `/data` already
/// holds the tree.
#[derive(Serialize)]
struct Reply {
    #[serde(skip_serializing_if = "Option::is_none")]
    inbox_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timer_id: Option<String>,
    outputs: Vec<SkillsOut>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    alarms: Vec<Alarm>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    truncated: bool,
}

#[derive(Serialize)]
struct Replies {
    version: u32,
    step: u64,
    replies: Vec<Reply>,
}

fn invalid<T>(_: T) -> HostError {
    HostError::InvalidArgument
}

fn config() -> SkillsConfig {
    // Only used as the source label of alarms.
    SkillsConfig::new("skills".into())
}

fn load_cursor<H: Host>(ctx: &mut Context<'_, H>) -> Result<Cursor, HostError> {
    let Some(bytes) = ctx.read_file(CURSOR)? else {
        return Ok(Cursor::default());
    };
    let cursor: Cursor = serde_json::from_slice(&bytes).map_err(invalid)?;
    let at = cursor.byte_cursor;
    if (at == 0) != (cursor.next_index == 0)
        || (at > 0 && ctx.read_file_range(INBOX, at - 1, 1)?.as_deref() != Some(b"\n"))
    {
        return Err(HostError::InvalidArgument);
    }
    Ok(cursor)
}

/// Reads the row at `cursor`, binds it to the wake that announced it and advances the cursor.
fn read_command<H: Host>(
    ctx: &mut Context<'_, H>,
    wake: &Event,
    cursor: &mut Cursor,
) -> Result<(String, SkillsIn), HostError> {
    let bytes = ctx
        .read_file_range(INBOX, cursor.byte_cursor, MAX_ROW_BYTES + 1)?
        .ok_or(HostError::InvalidArgument)?;
    let end = bytes
        .iter()
        .position(|b| *b == b'\n')
        .ok_or(HostError::ResourceExhausted)?;
    let line = &bytes[..end];
    let wire: coglet_types::Value = serde_json::from_slice(line).map_err(invalid)?;
    coglet_types::validate("abi::inbox-message", &wire).map_err(invalid)?;
    let mut row =
        parse_json_rejecting_duplicate_keys(std::str::from_utf8(line).map_err(invalid)?)
            .map_err(invalid)?;
    let enclosed: Event = serde_json::from_value(row["event"].clone()).map_err(invalid)?;
    let id = row["id"].as_str().ok_or(HostError::InvalidArgument)?.to_owned();
    if row["index"].as_u64() != Some(cursor.next_index)
        || Some(id.as_str()) != wake.payload.get("id").and_then(coglet_types::Value::as_text)
        || row["sender"].as_str() != Some(enclosed.source.as_str())
        || enclosed.correlation_id != wake.correlation_id
        || enclosed.kind != COMMAND_KIND
    {
        return Err(HostError::InvalidArgument);
    }
    let envelope: Envelope =
        serde_json::from_value(row["event"]["payload"].take()).map_err(invalid)?;
    if envelope.version != COMMAND_VERSION {
        return Err(HostError::InvalidArgument);
    }
    cursor.next_index += 1;
    cursor.byte_cursor += end as u64 + 1;
    Ok((id, envelope.command))
}

/// Runs one event through the coglet and stages its timers.
fn apply<H: Host>(
    ctx: &mut Context<'_, H>,
    coglet: &SkillsCoglet,
    payload: EventPayload<SkillsIn>,
    event_id: String,
) -> Result<(Vec<SkillsOut>, Vec<Alarm>), HostError> {
    // ABI time is in microseconds; the skills engine counts milliseconds.
    let meta = StepMeta {
        step: ctx.step,
        logical_time: ctx.logical_time / US_PER_MS,
        seed: ctx.seed,
    };
    let events = [ActorEvent {
        event_id,
        step: meta.step,
        logical_time: meta.logical_time,
        seed: meta.seed,
        sender: None,
        payload,
    }];
    let mut fx = coglet
        .handle_with_store(&events, &mut WasiFsStore::new(ctx), meta)
        .map_err(|e| HostError::FileSystem(e.message))?;
    for timer in &fx.timers {
        ctx.timer(&timer.timer_id, timer.deliver_at_ms.saturating_mul(US_PER_MS))?;
    }
    fx.outputs
        .retain(|out| !matches!(out, SkillsOut::TreeDelta { .. }));
    Ok((fx.outputs, fx.alarms))
}

fn encode_replies(mut doc: Replies) -> Result<Vec<u8>, HostError> {
    let mut used = 0;
    let count = doc.replies.len();
    for (i, reply) in doc.replies.iter_mut().enumerate() {
        let mut len = serde_json::to_vec(reply).map_err(invalid)?.len();
        if used + len + (count - i) * REPLY_RESERVE > MAX_REPLIES_BYTES {
            reply.outputs.clear();
            reply.alarms.clear();
            reply.truncated = true;
            len = serde_json::to_vec(reply).map_err(invalid)?.len();
        }
        used += len;
    }
    serde_json::to_vec(&doc).map_err(invalid)
}

#[coglet_guest_rust::coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    if events.is_empty() || events.len() > MAX_BATCH {
        return Err(HostError::ResourceExhausted);
    }
    let coglet = SkillsCoglet::new(config());
    let start = load_cursor(ctx)?;
    let mut cursor = start;
    let mut replies = Vec::new();
    for event in events {
        match event.kind.as_str() {
            "runtime.manage_step" => {}
            "runtime.inbox" => {
                let position = event
                    .payload
                    .get("index")
                    .and_then(coglet_types::Value::as_integer)
                    .and_then(|i| u64::try_from(i).ok())
                    .ok_or(HostError::InvalidArgument)?;
                // A committed row never runs twice.
                if position < cursor.next_index {
                    continue;
                }
                if position != cursor.next_index {
                    return Err(HostError::Conflict);
                }
                let (id, command) = read_command(ctx, event, &mut cursor)?;
                let (outputs, alarms) =
                    apply(ctx, &coglet, EventPayload::Msg(command), id.clone())?;
                replies.push(Reply {
                    inbox_id: Some(id),
                    timer_id: None,
                    outputs,
                    alarms,
                    truncated: false,
                });
            }
            "runtime.timer" => {
                let id = event
                    .payload
                    .get("id")
                    .and_then(coglet_types::Value::as_text)
                    .ok_or(HostError::InvalidArgument)?
                    .to_owned();
                let payload = EventPayload::Timer {
                    timer_id: id.clone(),
                    logical_at: ctx.logical_time / US_PER_MS,
                };
                let (outputs, alarms) = apply(ctx, &coglet, payload, id.clone())?;
                replies.push(Reply {
                    inbox_id: None,
                    timer_id: Some(id),
                    outputs,
                    alarms,
                    truncated: false,
                });
            }
            _ => return Err(HostError::InvalidArgument),
        }
    }
    if cursor != start {
        let bytes = serde_json::to_vec(&cursor).map_err(invalid)?;
        ctx.write_file(CURSOR, &bytes)?;
    }
    // A wake that did nothing keeps the previous replies.
    if !replies.is_empty() {
        let bytes = encode_replies(Replies {
            version: COMMAND_VERSION,
            step: ctx.step,
            replies,
        })?;
        ctx.write_file(REPLIES, &bytes)?;
    }
    Ok(())
}

/// Kept so tests and hosts can name the reply document's shape without the private types.
pub type RepliesDocument = Value;
