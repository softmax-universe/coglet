//! ABI 1.0 guest for the Active Self-Managing Skills Coglet. Trusted-local `runtime.inbox` and
//! `runtime.timer` only: no capabilities, database, LLM or network.
//!
//! No state survives a step. Every write goes through the runtime's step transaction, so returning
//! an error discards all of them, including the inbox cursor. The runtime consumes the events of an
//! aborted step and never redelivers them, so an unusable row or a refusal by the skills engine is
//! a `Rejected` reply that commits (queries report store errors this way too). Host failures,
//! failed mutations or maintenance in the store, and exhausted budgets still abort: the
//! next inbox wake then steps over the rows left unread and reports them as `Rejected`, reading at
//! most [`MAX_SKIPPED_BYTES`] per step. A wake whose row is still out of reach is `Rejected` too.
//!
//! A checkpoint with `forget` removes read rows and numbers the rest from zero again. The cursor
//! notices by the id of the last row read, and starts over.
//!
//! `skills-replies.json` holds only the latest step that had replies: read it after every step, or
//! its alarms and one-time proposals are gone. A reply too large for it loses re-readable outputs
//! first and is marked `truncated`.

mod store;

use coglet_actors::{
    Alarm, CogAddr, Event as ActorEvent, EventPayload, parse_json_rejecting_duplicate_keys,
};
use coglet_guest_rust::{Context, Event, Host, HostError};
use coglet_skills::{SkillsCoglet, SkillsConfig, SkillsIn, SkillsOut, StepMeta};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

pub use store::{BASE_PREFIX, DATA_PREFIX, WasiFsStore};

pub const INBOX: &str = "/data/inbox.jsonl";
pub const CURSOR: &str = "/data/skills-cursor.json";
pub const REPLIES: &str = "/data/skills-replies.json";
pub const COMMAND_KIND: &str = "skills.command";
pub const COMMAND_VERSION: u32 = 1;
pub const MAX_BATCH: usize = 16;
pub const MAX_ROW_BYTES: usize = 64 * 1024;
/// Most stepped-over rows one step reports by id; it counts the others in one reply.
pub const MAX_SKIPPED: usize = 64;
/// Inbox bytes after which a step stops stepping over rows; later wakes continue from there.
pub const MAX_SKIPPED_BYTES: usize = 4 * 1024 * 1024;
const NOT_RUN: &str = "not run: the inbox reached this row without its wake; send it again";
const MAX_REASON_CHARS: usize = 200;
pub const MAX_REPLIES_BYTES: usize = 256 * 1024;
/// Room kept for every reply's ids when a large one is truncated.
const REPLY_RESERVE: usize = 512;
const US_PER_MS: u64 = 1000;
/// Enough of a row's end to hold its `id`: in canonical JSON only `index` and `sender` follow it,
/// and `common.cddl` bounds `sender` (71 bytes) and `id` (32), so the key is in the last 160 bytes.
const ROW_TAIL_BYTES: u64 = 512;

/// Position of the first uncommitted inbox row.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub next_index: u64,
    pub byte_cursor: u64,
    /// Id of the row ending at `byte_cursor`; empty at the start.
    pub last_id: String,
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
    SkillsConfig::new(CogAddr::new("cog://skills"))
}

fn load_cursor<H: Host>(ctx: &mut Context<'_, H>) -> Result<Cursor, HostError> {
    let Some(bytes) = ctx.read_file(CURSOR)? else {
        return Ok(Cursor::default());
    };
    let cursor: Cursor = serde_json::from_slice(&bytes).map_err(invalid)?;
    let at = cursor.byte_cursor;
    if (at == 0) != (cursor.next_index == 0) {
        return Err(HostError::InvalidArgument);
    }
    // The row read last is gone from where it was: the inbox was rewritten by a checkpoint.
    if at > 0 && last_row_id(ctx, at)?.as_ref() != Some(&cursor.last_id) {
        return Ok(Cursor::default());
    }
    Ok(cursor)
}

/// The id of the row ending at `end`, if a row ends there. Reads only the row's end, so it also
/// serves rows too large to parse.
fn last_row_id<H: Host>(ctx: &mut Context<'_, H>, end: u64) -> Result<Option<String>, HostError> {
    const KEY: &[u8] = b"\"id\":\"";
    let from = end.saturating_sub(ROW_TAIL_BYTES);
    let len = (end - from) as usize;
    let Some(tail) = ctx.read_file_range(INBOX, from, len)? else {
        return Ok(None);
    };
    if tail.len() != len {
        return Ok(None);
    }
    let Some(tail) = tail.strip_suffix(b"\n") else {
        return Ok(None);
    };
    let row = tail.rsplit(|b| *b == b'\n').next().unwrap_or_default();
    let Some(at) = row.windows(KEY.len()).rposition(|w| w == KEY) else {
        return Ok(None);
    };
    let id = row[at + KEY.len()..].split(|b| *b == b'"').next();
    Ok(id.and_then(|id| String::from_utf8(id.to_vec()).ok()))
}

/// The row starting at `offset`, without its newline and only if within [`MAX_ROW_BYTES`], and the
/// number of bytes to the next row.
fn next_row<H: Host>(
    ctx: &mut Context<'_, H>,
    offset: u64,
) -> Result<(Option<Vec<u8>>, u64), HostError> {
    let mut chunk = ctx
        .read_file_range(INBOX, offset, MAX_ROW_BYTES + 1)?
        .ok_or(HostError::InvalidArgument)?;
    if let Some(end) = chunk.iter().position(|b| *b == b'\n') {
        chunk.truncate(end);
        return Ok((Some(chunk), end as u64 + 1));
    }
    let mut seen = 0;
    loop {
        if chunk.is_empty() {
            return Err(HostError::InvalidArgument);
        }
        if let Some(end) = chunk.iter().position(|b| *b == b'\n') {
            return Ok((None, seen + end as u64 + 1));
        }
        seen += chunk.len() as u64;
        chunk = ctx
            .read_file_range(INBOX, offset + seen, MAX_ROW_BYTES)?
            .ok_or(HostError::InvalidArgument)?;
    }
}

/// The command a framed row carries, or why it cannot be run.
fn parse_command(line: &[u8], mut row: Json, wake: &Event) -> Result<SkillsIn, String> {
    let wire: coglet_types::Value = serde_json::from_slice(line).map_err(|e| e.to_string())?;
    coglet_types::validate("abi::inbox-message", &wire).map_err(|e| e.to_string())?;
    let text = std::str::from_utf8(line).map_err(|e| e.to_string())?;
    parse_json_rejecting_duplicate_keys(text).map_err(|e| e.to_string())?;
    let enclosed: Event =
        serde_json::from_value(row["event"].clone()).map_err(|e| e.to_string())?;
    if row["sender"].as_str() != Some(enclosed.source.as_str()) {
        return Err("sender does not match the event source".into());
    }
    if enclosed.correlation_id != wake.correlation_id {
        return Err("correlation id does not match the wake".into());
    }
    if enclosed.kind != COMMAND_KIND {
        return Err(format!("not a `{COMMAND_KIND}` event"));
    }
    let envelope: Envelope =
        serde_json::from_value(row["event"]["payload"].take()).map_err(|e| e.to_string())?;
    if envelope.version != COMMAND_VERSION {
        return Err(format!("unsupported version {}", envelope.version));
    }
    Ok(envelope.command)
}

fn wake_id(wake: &Event) -> Result<String, HostError> {
    wake.payload
        .get("id")
        .and_then(coglet_types::Value::as_text)
        .map(str::to_owned)
        .ok_or(HostError::InvalidArgument)
}

/// Reads the row at `cursor`, binds it to the wake that announced it and advances the cursor. An
/// error aborts the step; an inner error only rejects the row.
fn read_command<H: Host>(
    ctx: &mut Context<'_, H>,
    wake: &Event,
    cursor: &mut Cursor,
) -> Result<(String, Result<SkillsIn, String>), HostError> {
    let id = wake_id(wake)?;
    let (line, len) = next_row(ctx, cursor.byte_cursor)?;
    let command = match line {
        None => Err(format!("row exceeds {MAX_ROW_BYTES} bytes")),
        // The runtime wrote the framing, but the sender chose the payload: a row the parser refuses
        // (nesting too deep) is rejected like any other.
        Some(line) => match serde_json::from_slice::<Json>(&line) {
            Err(error) => Err(error.to_string()),
            Ok(row) => {
                if row["index"].as_u64() != Some(cursor.next_index)
                    || row["id"].as_str() != Some(id.as_str())
                {
                    return Err(HostError::InvalidArgument);
                }
                parse_command(&line, row, wake)
            }
        },
    };
    cursor.next_index += 1;
    cursor.byte_cursor += len;
    Ok((id, command))
}

/// Rows this step stepped over because their wakes never reached a committed step.
#[derive(Default)]
struct Skipped {
    bytes: usize,
    named: usize,
    unnamed: u64,
}

/// The only field read from a stepped-over row; nothing else in it is built.
#[derive(Deserialize)]
struct RowId {
    id: String,
}

impl Skipped {
    fn row(&mut self, line: Option<&[u8]>, replies: &mut Vec<Reply>) {
        if self.named == MAX_SKIPPED {
            self.unnamed += 1;
            return;
        }
        self.named += 1;
        let id = line.and_then(|line| serde_json::from_slice::<RowId>(line).ok());
        replies.push(rejected(id.map(|row| row.id), NOT_RUN));
    }
}

/// Steps over the unread rows before `position`, as far as the step's byte bound allows.
fn skip_to<H: Host>(
    ctx: &mut Context<'_, H>,
    cursor: &mut Cursor,
    position: u64,
    skipped: &mut Skipped,
    replies: &mut Vec<Reply>,
) -> Result<(), HostError> {
    while cursor.next_index < position && skipped.bytes < MAX_SKIPPED_BYTES {
        // One read serves every whole row in it: a read per row would spend the host budget.
        let chunk = ctx
            .read_file_range(INBOX, cursor.byte_cursor, MAX_ROW_BYTES + 1)?
            .ok_or(HostError::InvalidArgument)?;
        skipped.bytes += chunk.len();
        let mut rest = chunk.as_slice();
        while cursor.next_index < position {
            let Some(end) = rest.iter().position(|b| *b == b'\n') else {
                break;
            };
            skipped.row(Some(&rest[..end]), replies);
            cursor.next_index += 1;
            cursor.byte_cursor += end as u64 + 1;
            rest = &rest[end + 1..];
        }
        // Not one whole row: it is oversized (or the inbox ends early, which `next_row` refuses).
        if rest.len() == chunk.len() {
            let (_, len) = next_row(ctx, cursor.byte_cursor)?;
            skipped.bytes = skipped.bytes.saturating_add(len as usize);
            skipped.row(None, replies);
            cursor.next_index += 1;
            cursor.byte_cursor += len;
        }
    }
    Ok(())
}

fn rejected(inbox_id: Option<String>, reason: &str) -> Reply {
    Reply {
        inbox_id,
        timer_id: None,
        outputs: vec![SkillsOut::Rejected {
            reason: reason.chars().take(MAX_REASON_CHARS).collect(),
        }],
        alarms: vec![],
        truncated: false,
    }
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
        ctx.timer(
            &timer.timer_id,
            timer.deliver_at_ms.saturating_mul(US_PER_MS),
        )?;
    }
    fx.outputs
        .retain(|out| !matches!(out, SkillsOut::TreeDelta { .. }));
    for out in &mut fx.outputs {
        if let SkillsOut::Rejected { reason } = out {
            *reason = reason.chars().take(MAX_REASON_CHARS).collect();
        }
    }
    Ok((fx.outputs, fx.alarms))
}

/// Query results, which a sender can ask for again. Proposals, rejections and mutation
/// acknowledgements cannot be.
fn re_readable(out: &SkillsOut) -> bool {
    matches!(
        out,
        SkillsOut::Summary(_)
            | SkillsOut::SearchResult(_)
            | SkillsOut::UriResult(_)
            | SkillsOut::Read(_)
            | SkillsOut::Deps(_)
    )
}

/// Drops outputs that do not fit [`MAX_REPLIES_BYTES`], the re-readable ones of every reply being
/// placed after all others. Alarms are small and reported nowhere else, so they stay.
fn encode_replies(mut doc: Replies) -> Result<Vec<u8>, HostError> {
    let mut used = doc.replies.len() * REPLY_RESERVE;
    for reply in &doc.replies {
        used += serde_json::to_vec(&reply.alarms).map_err(invalid)?.len();
    }
    let mut keep: Vec<Vec<bool>> = doc
        .replies
        .iter()
        .map(|reply| vec![false; reply.outputs.len()])
        .collect();
    for queries in [false, true] {
        for (reply, keep) in doc.replies.iter().zip(&mut keep) {
            for (out, keep) in reply.outputs.iter().zip(keep) {
                if re_readable(out) != queries {
                    continue;
                }
                let len = serde_json::to_vec(out).map_err(invalid)?.len() + 1;
                if used + len <= MAX_REPLIES_BYTES {
                    used += len;
                    *keep = true;
                }
            }
        }
    }
    for (reply, keep) in doc.replies.iter_mut().zip(keep) {
        reply.truncated = keep.contains(&false);
        let mut keep = keep.into_iter();
        reply.outputs.retain(|_| keep.next() == Some(true));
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
    let mut cursor = start.clone();
    let mut replies = Vec::new();
    let mut skipped = Skipped::default();
    // Timers first: an overdue one must run before a command in the same batch replaces it as lost.
    let is_timer = |event: &&Event| event.kind == "runtime.timer";
    let timers = events.iter().filter(is_timer);
    for event in timers.chain(events.iter().filter(|e| !is_timer(e))) {
        match event.kind.as_str() {
            "runtime.manage_step" => {}
            "runtime.inbox" => {
                let position = event
                    .payload
                    .get("index")
                    .and_then(coglet_types::Value::as_integer)
                    .and_then(|i| u64::try_from(i).ok())
                    .ok_or(HostError::InvalidArgument)?;
                // Wakes arrive in order: earlier rows still unread lost theirs to an abort.
                skip_to(ctx, &mut cursor, position, &mut skipped, &mut replies)?;
                if position != cursor.next_index {
                    // Out of reach within this step's bound. A committed row never runs twice.
                    if position > cursor.next_index {
                        replies.push(rejected(Some(wake_id(event)?), NOT_RUN));
                    }
                    continue;
                }
                let (id, command) = read_command(ctx, event, &mut cursor)?;
                match command {
                    Ok(command) => {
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
                    Err(reason) => replies.push(rejected(Some(id), &reason)),
                }
            }
            "runtime.timer" => {
                let id = wake_id(event)?;
                let payload = EventPayload::Timer {
                    timer_id: id.clone(),
                    logical_at: ctx.logical_time / US_PER_MS,
                };
                let (outputs, alarms) = apply(ctx, &coglet, payload, id.clone())?;
                // An idle or stale tick must not replace replies not yet read.
                if !outputs.is_empty() || !alarms.is_empty() {
                    replies.push(Reply {
                        inbox_id: None,
                        timer_id: Some(id),
                        outputs,
                        alarms,
                        truncated: false,
                    });
                }
            }
            _ => return Err(HostError::InvalidArgument),
        }
    }
    if skipped.unnamed > 0 {
        let reason = format!(
            "{} more rows before index {} were not run; send them again",
            skipped.unnamed, cursor.next_index
        );
        replies.push(rejected(None, &reason));
    }
    if cursor != start {
        cursor.last_id = last_row_id(ctx, cursor.byte_cursor)?.unwrap_or_default();
        let bytes = serde_json::to_vec(&cursor).map_err(invalid)?;
        ctx.write_file(CURSOR, &bytes)?;
    }
    // A step with nothing to report keeps the previous replies.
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
