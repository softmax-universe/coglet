//! What he keeps: everything she did, where she is now, and his own notes and journal.
//!
//! Events are in files of a limited size, because each change to a file stores it anew. A file
//! that is full is packed. Cogora keeps all files of a coglet in memory, several times over, and
//! each step takes longer the more there is, so in the end the oldest events go. The Primer's
//! server has them all.
use super::{save, stop_tending, trouble};
use crate::inbox::json_file;
use coglet_guest_rust::{Context, Host, HostError};
use miniz_oxide::{deflate, inflate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const MAX_NOTES: usize = 8 * 1024;
pub const MAX_DID: usize = 1024;
const JOURNAL: usize = 200;
/// Entries that go to the model.
const RECENT: usize = 20;
const MAX_FILE: usize = 48 * 1024;
/// Of all events as they are stored, which is some 15 MB of them.
const MAX_KEPT: usize = 2 * 1024 * 1024;
/// Files that are looked through for events that came before. One that is older and comes
/// again is there twice, which does no harm.
const MAX_LOOKED_AT: usize = 16;
/// Of the journal that [`recall`] gives. All of its answer has to fit into one message.
const MAX_JOURNAL: usize = 32 * 1024;
const MAX_EVENTS: usize = 200;
const MAX_EVENT: usize = 4 * 1024;
const MAX_STATE: usize = 160 * 1024;
/// The first byte of a packed file.
const PACKED: u8 = 0;
const INDEX: &str = "/data/primer/events.json";
const STATE: &str = "/data/primer/child.json";
const NOTES: &str = "/data/primer/notes.json";

#[derive(Default, Deserialize, Serialize)]
struct Index {
    /// She started over then. Nothing from before it is taken in.
    epoch: u64,
    files: Vec<File>,
}

#[derive(Default, Deserialize, Serialize)]
struct File {
    /// Times of the first and the last event in it.
    from: u64,
    to: u64,
    count: usize,
    /// Of its events.
    bytes: usize,
    /// As it is stored, if it is packed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    packed: Option<usize>,
}

impl File {
    fn stored(&self) -> usize {
        self.packed.unwrap_or(self.bytes)
    }
}

#[derive(Default, Deserialize, Serialize)]
pub struct Known {
    pub notes: String,
    /// What he did, the latest last.
    pub journal: Vec<Entry>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Entry {
    /// In milliseconds, as the events have it.
    t: u64,
    did: String,
}

fn file(n: usize) -> String {
    format!("/data/primer/events-{n:05}.jsonl")
}

/// Shortens at the end of a character.
pub fn cut(text: &str, most: usize) -> &str {
    &text[..text.floor_char_boundary(most)]
}

fn rows<H: Host>(ctx: &mut Context<'_, H>, n: usize) -> Result<Vec<Value>, HostError> {
    let mut bytes = ctx.read_file(&file(n))?.unwrap_or_default();
    // No JSON begins like that.
    if bytes.first() == Some(&PACKED) {
        bytes = inflate::decompress_to_vec(&bytes[1..])
            .map_err(|e| HostError::Encoding(e.to_string()))?;
    }
    let lines = bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty());
    Ok(lines
        .filter_map(|l| serde_json::from_slice(l).ok())
        .collect())
}

fn write<H: Host>(ctx: &mut Context<'_, H>, n: usize, rows: &[Value]) -> Result<File, HostError> {
    let text: String = rows.iter().map(|r| format!("{r}\n")).collect();
    let mut packed = None;
    if text.len() >= MAX_FILE {
        let mut bytes = vec![PACKED];
        bytes.extend(deflate::compress_to_vec(text.as_bytes(), 6));
        ctx.write_file(&file(n), &bytes)?;
        packed = Some(bytes.len());
    } else {
        ctx.write_file(&file(n), text.as_bytes())?;
    }
    let times = || rows.iter().filter_map(|r| r["t"].as_u64());
    Ok(File {
        from: times().min().unwrap_or_default(),
        to: times().max().unwrap_or_default(),
        count: rows.len(),
        bytes: text.len(),
        packed,
    })
}

pub fn remember<H: Host>(ctx: &mut Context<'_, H>, ask: &Value) -> Result<Value, HostError> {
    let none = Vec::new();
    let events = ask["events"].as_array().unwrap_or(&none);
    let state = &ask["state"];
    if events.len() > MAX_EVENTS || state.to_string().len() > MAX_STATE {
        return Ok(trouble("too_long"));
    }
    let mut index: Index = json_file(ctx, INDEX)?;
    if let Some(epoch) = state["epoch"].as_u64() {
        if epoch > index.epoch {
            forget(ctx, epoch)?;
            index = json_file(ctx, INDEX)?;
        }
        if epoch == index.epoch {
            save(ctx, STATE, state)?;
        }
    }
    let good = |e: &&Value| {
        e["id"].is_string()
            && e["t"].as_u64().is_some_and(|t| t >= index.epoch)
            && e.to_string().len() <= MAX_EVENT
    };
    let mut new: Vec<Value> = events.iter().filter(good).cloned().collect();
    new.sort_by_key(|e| e["t"].as_u64());
    // An event that comes again has the same time, so only these files can have it.
    let times = |e: &Value| e["t"].as_u64().unwrap_or_default();
    let mut known = BTreeSet::new();
    let has = |f: &File| f.count > 0 && new.iter().any(|e| (f.from..=f.to).contains(&times(e)));
    let files = index.files.iter().enumerate().rev();
    for (n, _) in files.filter(|(_, f)| has(f)).take(MAX_LOOKED_AT) {
        let ids = rows(ctx, n)?.into_iter();
        known.extend(ids.filter_map(|r| r["id"].as_str().map(str::to_owned)));
    }
    new.retain(|e| known.insert(e["id"].as_str().unwrap_or_default().to_owned()));
    let kept = new.len();
    let mut rest = new.into_iter().peekable();
    while rest.peek().is_some() {
        let open = index.files.last();
        let open = open.is_some_and(|f| f.bytes < MAX_FILE && f.packed.is_none());
        if !open {
            index.files.push(File::default());
        }
        let n = index.files.len() - 1;
        let (mut all, mut bytes) = (rows(ctx, n)?, index.files[n].bytes);
        while bytes < MAX_FILE
            && let Some(event) = rest.next()
        {
            bytes += event.to_string().len() + 1;
            all.push(event);
        }
        index.files[n] = write(ctx, n, &all)?;
    }
    let mut stored: usize = index.files.iter().map(File::stored).sum();
    for (n, old) in index.files.iter_mut().enumerate() {
        if stored <= MAX_KEPT {
            break;
        }
        if old.count > 0 {
            stored -= old.stored();
            *old = write(ctx, n, &[])?;
        }
    }
    save(ctx, INDEX, &index)?;
    Ok(json!({"kept": kept}))
}

/// `{"after": N}` gives the events of file N and what to ask for next, or `null` at the end.
pub fn recall<H: Host>(ctx: &mut Context<'_, H>, ask: &Value) -> Result<Value, HostError> {
    let index: Index = json_file(ctx, INDEX)?;
    if !ask["after"].is_null() {
        let Some(n) = ask["after"].as_u64().and_then(|n| usize::try_from(n).ok()) else {
            return Ok(trouble("bad_request"));
        };
        let there = n < index.files.len();
        let events = if there { rows(ctx, n)? } else { Vec::new() };
        let next = (there && n + 1 < index.files.len()).then_some(n + 1);
        return Ok(json!({"events": events, "next": next}));
    }
    let mut known: Known = json_file(ctx, NOTES)?;
    let mut most = MAX_JOURNAL;
    let fits = |e: &&Entry| {
        let size = json!(e).to_string().len() + 1;
        most = most.saturating_sub(size);
        most > 0
    };
    let fits = known.journal.iter().rev().take_while(fits).count();
    known.journal.drain(..known.journal.len() - fits);
    let state: Value = json_file(ctx, STATE)?;
    let events: usize = index.files.iter().map(|f| f.count).sum();
    Ok(
        json!({"notes": known.notes, "journal": known.journal, "state": state,
        "events": events, "epoch": index.epoch}),
    )
}

/// For the model: his notes, and what he did lately.
pub fn known<H: Host>(ctx: &mut Context<'_, H>) -> Result<Known, HostError> {
    let mut known: Known = json_file(ctx, NOTES)?;
    known
        .journal
        .drain(..known.journal.len().saturating_sub(RECENT));
    Ok(known)
}

/// Returns the notes as they are now.
pub fn note<H: Host>(
    ctx: &mut Context<'_, H>,
    notes: Option<String>,
    did: &str,
) -> Result<String, HostError> {
    let mut known: Known = json_file(ctx, NOTES)?;
    if let Some(notes) = notes {
        known.notes = notes;
    }
    if !did.is_empty() {
        let t = ctx.logical_time / 1000;
        known.journal.push(Entry {
            t,
            did: did.to_owned(),
        });
    }
    known
        .journal
        .drain(..known.journal.len().saturating_sub(JOURNAL));
    save(ctx, NOTES, &known)?;
    Ok(known.notes)
}

/// She starts over at `epoch`. What is older goes, and so does all he made of it.
pub fn forget<H: Host>(ctx: &mut Context<'_, H>, epoch: u64) -> Result<(), HostError> {
    let mut index: Index = json_file(ctx, INDEX)?;
    if epoch <= index.epoch {
        return Ok(()); // done already
    }
    index.epoch = epoch;
    stop_tending(ctx)?;
    for n in 0..index.files.len() {
        if index.files[n].count == 0 || index.files[n].from >= epoch {
            continue;
        }
        let left = if index.files[n].to >= epoch {
            rows(ctx, n)?
        } else {
            Vec::new()
        };
        let left: Vec<Value> = left
            .into_iter()
            .filter(|r| r["t"].as_u64() >= Some(epoch))
            .collect();
        index.files[n] = write(ctx, n, &left)?;
    }
    save(ctx, INDEX, &index)?;
    let state: Value = json_file(ctx, STATE)?;
    if state["epoch"].as_u64().unwrap_or_default() < epoch {
        ctx.write_file(STATE, b"null")?;
    }
    save(ctx, NOTES, &Known::default())
}
