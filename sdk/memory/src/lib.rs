//! Generic memory coglet library: a bounded, deterministic record corpus and query.
//!
//! The corpus is canonical JSONL (one [`Record`] per LF-terminated line, compact JSON,
//! sorted keys) that a guest reads from a pinned path, so a query is a pure function of
//! its bytes and replays exactly. Nothing here touches the network, a clock, a random
//! source or product data: embedding products supply the corpus and the query text.
/// Min-authority / meet-of-audience descriptors for derived memory.
pub mod authority;
/// Bounded native worker for immutable Sleep snapshots (not available in Wasm).
#[cfg(not(target_arch = "wasm32"))]
pub mod background;
/// Sequence-pinned write-before-read barrier, fail-closed reads, attribution gate.
pub mod barrier;
/// Opt-in local append-only belief ledger, cash-out validation and read-time abstention.
pub mod belief;
/// Opt-in prompt/policy text caps, logical-time TTL views and the immutable-prefix
/// renderer for the logarithmic temporal pyramid.
pub mod context;
/// Cogent diary narrator and run-aligned compaction (deterministic, no ABI change), plus
/// the `TemporalTimeline` L0/L1/L2 pyramid store, raw archive and drill-down.
pub mod diary;
/// Versioned bounded inverted index; independent of the legacy overlap scorer.
pub mod index;
/// Opt-in outcome-weighted retrieval influence; never mutates record text.
pub mod influence;
/// Caller-owned bounded exact-invalidation and evolutionary graph analysis.
pub mod invalidation;
/// Below-divider receipts and checkpoint-independent revocation component.
pub mod quarantine;
/// Deterministic recall ranking, power-law forgetting and per-reader views above the index.
pub mod recall;
/// Native durable sharing generations stored outside checkpoint/fork state.
#[cfg(not(target_arch = "wasm32"))]
pub mod revocation;
/// Bounded immutable-snapshot consolidation; no policy or authority mutation. Also the
/// injected-summarizer / fact-hook consolidation policy for the temporal pyramid.
pub mod sleep;
/// `TemporalTimeline` store, archive, drill-down and persistence.
pub mod temporal;

pub use context::{RenderedTimeline, render_timeline};
pub use diary::{
    AppendReport, Fact, FactKind, SummaryMethod, TemporalConfig, TemporalError, TemporalEvent,
    TemporalSummary, TemporalTimeline,
};
pub use sleep::{FactCandidate, Hooks, SummaryRequest, fallback_summary};

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Largest corpus accepted, in bytes.
pub const MAX_CORPUS_BYTES: usize = 256 * 1024;
/// Most records in one corpus.
pub const MAX_RECORDS: usize = 2048;
/// Longest record text, in bytes.
pub const MAX_TEXT_BYTES: usize = 2048;
/// Longest record or query identifier, in bytes.
pub const MAX_ID_BYTES: usize = 128;
/// Most hits one query can return.
pub const MAX_HITS: usize = 8;
/// Longest query text considered, in bytes.
pub const MAX_QUERY_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hit {
    pub id: String,
    pub text: String,
    /// Number of distinct query tokens the record shares.
    pub score: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    TooLarge,
    NotCanonical,
    Invalid(&'static str),
    Duplicate,
}

/// Parse and validate a canonical corpus. Any violation rejects the whole corpus, so a
/// damaged store can never produce a partial, order-dependent answer.
pub fn parse(bytes: &[u8]) -> Result<Vec<Record>, Error> {
    if bytes.len() > MAX_CORPUS_BYTES {
        return Err(Error::TooLarge);
    }
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.last() != Some(&b'\n') || bytes.contains(&b'\r') {
        return Err(Error::NotCanonical);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::NotCanonical)?;
    let mut seen = BTreeSet::new();
    let mut records = Vec::new();
    for line in text.split_terminator('\n') {
        if records.len() == MAX_RECORDS {
            return Err(Error::TooLarge);
        }
        let record: Record = serde_json::from_str(line).map_err(|_| Error::NotCanonical)?;
        if serde_json::to_string(&record).map_err(|_| Error::NotCanonical)? != line {
            return Err(Error::NotCanonical);
        }
        if record.id.is_empty() || record.id.len() > MAX_ID_BYTES {
            return Err(Error::Invalid("id"));
        }
        if record.text.is_empty() || record.text.len() > MAX_TEXT_BYTES {
            return Err(Error::Invalid("text"));
        }
        if !seen.insert(record.id.clone()) {
            return Err(Error::Duplicate);
        }
        records.push(record);
    }
    Ok(records)
}

/// Canonical bytes for a corpus (inverse of [`parse`]).
pub fn encode(records: &[Record]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    for record in records {
        out.extend(serde_json::to_vec(record).map_err(|_| Error::NotCanonical)?);
        out.push(b'\n');
    }
    // Round-trip so a caller cannot persist a corpus the guest would then refuse.
    parse(&out)?;
    Ok(out)
}

/// Lowercase ASCII-alphanumeric tokens of at least two bytes; everything else separates.
/// Non-ASCII letters separate tokens, which is deliberate: the scorer must not depend on
/// locale tables or Unicode versions.
fn tokens(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut current = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() {
            current.push(byte.to_ascii_lowercase() as char);
        } else if !current.is_empty() {
            if current.len() >= 2 {
                out.insert(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if current.len() >= 2 {
        out.insert(current);
    }
    out
}

/// Deterministic keyword query: score is the count of distinct shared tokens; ties break
/// by ascending record ID; records with score 0 never appear. `limit` is clamped to
/// [`MAX_HITS`]. The query text is truncated at a character boundary to
/// [`MAX_QUERY_BYTES`].
pub fn query(records: &[Record], text: &str, limit: usize) -> Vec<Hit> {
    let mut end = text.len().min(MAX_QUERY_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let wanted = tokens(&text[..end]);
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<Hit> = records
        .iter()
        .filter_map(|record| {
            let score = tokens(&record.text).intersection(&wanted).count() as u32;
            (score > 0).then(|| Hit {
                id: record.id.clone(),
                text: record.text.clone(),
                score,
            })
        })
        .collect();
    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
    hits.truncate(limit.min(MAX_HITS));
    hits
}
