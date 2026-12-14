//! Runnable narrator guest: deterministic diary entries, whole-run compaction requests and
//! an opt-in asynchronous `summarize` command (see `summarization`) over the existing `coglet-memory` diary SDK. Trusted-local component, not an authority:
//! the Trace it keeps is component data, never runtime-journal authentication.
//!
//! Commands arrive as ordinary `runtime.inbox` wakes whose immutable inbox row encloses a
//! `narrator.command` event (see `commands`). All state lives in private additive files and is
//! written only after the whole batch validated; any returned error discards every write.
use coglet_fast_loop::inbox::read_rows;
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use coglet_memory::diary::{Diary, Trace};
use serde::{Deserialize, Serialize};

pub mod commands;
pub mod summarization;

use summarization::Ledger;

pub const DIARY: &str = "/data/narrator-diary.jsonl";
pub const TRACE: &str = "/data/narrator-trace.jsonl";
pub const CURSOR: &str = "/data/narrator-cursor.json";
pub const MAX_BATCH: usize = 16;
pub const MAX_COMMAND_BYTES: u64 = 256 * 1024;
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
pub const COMMAND_KIND: &str = "narrator.command";

/// One request/output file per inbox position; flat names, written once.
pub fn output_path(position: u64) -> String {
    format!("/data/narrator-out-{position:016}.json")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    version: u32,
    next_index: u64,
    next_offset: u64,
}

pub(crate) fn invalid<T>(_: T) -> HostError {
    HostError::InvalidArgument
}

fn read<H: Host>(ctx: &mut Context<'_, H>, path: &str) -> Result<Option<Vec<u8>>, HostError> {
    let bytes = ctx.read_file_range(path, 0, MAX_FILE_BYTES + 1)?;
    if bytes.as_ref().is_some_and(|b| b.len() > MAX_FILE_BYTES) {
        return Err(HostError::ResourceExhausted);
    }
    Ok(bytes)
}

fn load<H: Host>(ctx: &mut Context<'_, H>) -> Result<(Diary, Trace, Cursor, Ledger), HostError> {
    // The ledger exists only once a summarization was staged; absence means none.
    let ledger = read(ctx, summarization::LEDGER)?;
    let parsed_ledger = |ledger: Option<Vec<u8>>| {
        ledger.map_or_else(|| Ok(Ledger::default()), |b| Ledger::parse(&b))
    };
    match (read(ctx, DIARY)?, read(ctx, TRACE)?, read(ctx, CURSOR)?) {
        (None, None, None) if ledger.is_some() => Err(HostError::InvalidArgument),
        (None, None, None) => Ok((
            Diary::new(),
            Trace::new(),
            Cursor {
                version: commands::CONTRACT_VERSION,
                next_index: 0,
                next_offset: 0,
            },
            Ledger::default(),
        )),
        (Some(diary), Some(trace), Some(cursor)) => {
            let parsed: Cursor = serde_json::from_slice(&cursor).map_err(invalid)?;
            if parsed.version != commands::CONTRACT_VERSION
                || serde_json::to_vec(&parsed).map_err(invalid)? != cursor
            {
                return Err(HostError::InvalidArgument);
            }
            let trace = Trace::thaw(&trace).map_err(invalid)?;
            // Every recorded boundary was made at an already-consumed inbox position.
            if trace.records().last().is_some_and(|record| {
                let step = match record {
                    coglet_memory::diary::Record::Event { step, .. }
                    | coglet_memory::diary::Record::DiaryInjection { step, .. }
                    | coglet_memory::diary::Record::Compaction { step, .. } => *step,
                };
                step >= parsed.next_index
            }) {
                return Err(HostError::InvalidArgument);
            }
            let ledger = parsed_ledger(ledger)?;
            if ledger
                .newest_step()
                .is_some_and(|step| step >= parsed.next_index)
            {
                return Err(HostError::InvalidArgument);
            }
            Ok((
                Diary::parse(&diary).map_err(invalid)?,
                trace,
                parsed,
                ledger,
            ))
        }
        // Partial state is never silently re-initialized.
        _ => Err(HostError::InvalidArgument),
    }
}

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    if events.is_empty() || events.len() > MAX_BATCH {
        return Err(HostError::ResourceExhausted);
    }
    let (mut diary, mut trace, mut cursor, mut ledger) = load(ctx)?;
    let mut pending: Vec<(u64, String)> = Vec::new();
    for event in events {
        if event.kind == "runtime.manage_step" {
            continue;
        }
        if event.kind != "runtime.inbox" {
            return Err(HostError::InvalidArgument);
        }
        let position = event
            .payload
            .get("index")
            .and_then(coglet_types::Value::as_integer)
            .and_then(|i| u64::try_from(i).ok())
            .ok_or(HostError::InvalidArgument)?;
        let id = event
            .payload
            .get("id")
            .and_then(coglet_types::Value::as_text)
            .ok_or(HostError::InvalidArgument)?;
        // Older wakes cannot remap or rerun a committed command.
        if position >= cursor.next_index {
            pending.push((position, id.to_owned()));
        }
    }
    let Some(&(last, _)) = pending.last() else {
        return Ok(());
    };
    for (n, (position, _)) in pending.iter().enumerate() {
        if Some(*position) != cursor.next_index.checked_add(n as u64) {
            return Err(HostError::Conflict);
        }
    }
    let rows = read_rows(ctx, cursor.next_offset, cursor.next_index, last)?;
    if rows.len() != pending.len() {
        return Err(HostError::InvalidArgument);
    }
    let mut outputs: Vec<(String, Vec<u8>)> = Vec::new();
    let mut requests = Vec::new();
    let mut start = cursor.next_offset;
    for ((position, id), (row, end)) in pending.iter().zip(rows) {
        if end - start > MAX_COMMAND_BYTES
            || row["id"].as_str() != Some(id)
            || ![COMMAND_KIND, summarization::REPLY_KIND]
                .contains(&row["event"]["kind"].as_str().unwrap_or_default())
        {
            return Err(HostError::InvalidArgument);
        }
        start = end;
        cursor.next_offset = end;
        if row["event"]["kind"] == summarization::REPLY_KIND {
            // A reply cannot precede staging: requests in this invocation are not
            // handed to the host until all rows have validated.
            if requests.iter().any(|r: &coglet_guest_rust::LlmRequest| {
                row["event"]["payload"]["request_id"].as_str() == Some(r.id.as_str())
            }) {
                continue;
            }
            if let Some(done) = summarization::reply(&row, &mut ledger)? {
                outputs.push(done);
            }
            continue;
        }
        let envelope: commands::Envelope =
            serde_json::from_value(row["event"]["payload"].clone()).map_err(invalid)?;
        if envelope.version != commands::CONTRACT_VERSION {
            return Err(HostError::InvalidArgument);
        }
        let body = match envelope.command {
            commands::Command::Summarize(spec) => summarization::stage(
                *position,
                &row,
                spec,
                &diary,
                &mut trace,
                &mut ledger,
                &mut requests,
            )?
            .or(Some(commands::no_compaction(*position)?)),
            command => commands::apply(*position, command, &mut diary, &mut trace)?,
        };
        if let Some(body) = body {
            outputs.push((output_path(*position), body));
        }
    }
    cursor.next_index = last.checked_add(1).ok_or(HostError::ResourceExhausted)?;
    let (diary, trace) = (diary.encode(), trace.freeze());
    if diary.len() > MAX_FILE_BYTES || trace.len() > MAX_FILE_BYTES {
        return Err(HostError::ResourceExhausted);
    }
    let cursor = serde_json::to_vec(&cursor).map_err(invalid)?;
    // Requests are staged exactly once, after the whole batch validated; a refused one is
    // recorded terminal. Pending custody is written below in the same transaction.
    summarization::issue(ctx, &mut ledger, requests, &mut outputs)?;
    if outputs.iter().map(|(_, b)| b.len()).sum::<usize>() > MAX_FILE_BYTES {
        return Err(HostError::ResourceExhausted);
    }
    // Validation is complete; the runtime transaction discards all of these if any fails.
    if !ledger.is_empty() {
        ctx.write_file(summarization::LEDGER, &ledger.encode()?)?;
    }
    ctx.write_file(DIARY, &diary)?;
    ctx.write_file(TRACE, &trace)?;
    for (path, body) in &outputs {
        ctx.write_file(path, body)?;
    }
    ctx.write_file(CURSOR, &cursor)
}
