//! Reads what became of a coglet's actions in `/data/inbox.jsonl`, each once.
//!
//! With `forget_read_answers` in the manifest, Cogora drops rows that were read and numbers the
//! rest from zero, so a number alone does not say which row is meant.
use coglet_guest_rust::{Context, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const INBOX: &str = "/data/inbox.jsonl";
const CURSOR: &str = "/data/inbox.cursor.json";
const CHUNK: usize = 64 * 1024;

/// Where the last row that was read starts, and its id.
#[derive(Default, Deserialize, Serialize)]
struct Cursor {
    start: u64,
    id: String,
}

pub fn json_file<T: for<'a> Deserialize<'a> + Default, H: Host>(
    ctx: &mut Context<'_, H>,
    path: &str,
) -> Result<T, HostError> {
    let bytes = ctx.read_file(path)?.unwrap_or_default();
    Ok(serde_json::from_slice(&bytes).unwrap_or_default())
}

/// The payloads of all rows that were not read yet.
pub fn news<H: Host>(ctx: &mut Context<'_, H>) -> Result<Vec<Value>, HostError> {
    let mut at: Cursor = json_file(ctx, CURSOR)?;
    let mut rows = rows(ctx, at.start)?;
    if !at.id.is_empty() {
        if rows.first().is_some_and(|(_, row)| row["id"] == *at.id) {
            rows.remove(0);
        } else {
            rows = self::rows(ctx, 0)?;
        }
    }
    let Some((start, row)) = rows.last() else {
        return Ok(Vec::new());
    };
    at.start = *start;
    at.id = row["id"].as_str().unwrap_or_default().to_owned();
    let bytes = serde_json::to_vec(&at).map_err(|_| HostError::InvalidArgument)?;
    ctx.write_file(CURSOR, &bytes)?;
    let payload = |(_, mut row): (u64, Value)| row["event"]["payload"].take();
    Ok(rows.into_iter().map(payload).collect())
}

/// The whole rows from `start` on, and where each starts.
fn rows<H: Host>(ctx: &mut Context<'_, H>, start: u64) -> Result<Vec<(u64, Value)>, HostError> {
    let mut bytes = Vec::new();
    loop {
        let chunk = ctx.read_file_range(INBOX, start + bytes.len() as u64, CHUNK)?;
        match chunk.filter(|c| !c.is_empty()) {
            Some(chunk) => bytes.extend_from_slice(&chunk),
            None => break,
        }
    }
    let (mut rows, mut at) = (Vec::new(), start);
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        if line.ends_with(b"\n") {
            rows.push((at, serde_json::from_slice(line).unwrap_or_default()));
        }
        at += line.len() as u64;
    }
    Ok(rows)
}
