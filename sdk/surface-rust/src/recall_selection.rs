//! Opt-in deterministic selection of already-authorized caller-owned snapshots.
//!
//! This is NOT an authorization boundary. The caller must authorize the entire
//! input first. There is no store, reader/group lookup, embedding, provider,
//! clock, rendering, touch, forgetting sweep, or automatic prompt injection.
//! Text is literal data, not trusted instructions. Retain records, query and now
//! to replay offline; neither success nor refusal changes any input.
//!
//! ```
//! use coglet_surface_rust::recall_selection::{select_recall, RecallRecord, RecallQuery, DAY_MS};
//! // The caller has already authorized this record.
//! let records = vec![RecallRecord {
//!     id: "owner-promise".into(), text: "Keep the door closed.".into(),
//!     tags: vec![], weight_permille: 1000, pinned: true,
//!     last_used_ms: 0, stability_ms: DAY_MS,
//! }];
//! let query = RecallQuery {
//!     text: "door".into(), tags: vec![], seed: 42, limit: 2,
//!     forgetfulness_permille: 1000,
//! };
//! let hits = select_recall(&records, &query, 10 * DAY_MS)?;
//! // Explicit caller assembly of planning observations; nothing sends a request.
//! let selected: Vec<_> = hits.iter().map(|h| serde_json::json!({
//!     "id": h.id, "text": h.text
//! })).collect();
//! let observations = serde_json::json!({"selected_memories": selected});
//! assert_eq!(observations["selected_memories"][0]["text"], "Keep the door closed.");
//! # Ok::<(), coglet_surface_rust::recall_selection::Error>(())
//! ```

use std::collections::BTreeSet;
use std::fmt;

pub const DAY_MS: u64 = 86_400_000;
pub const PPM: u64 = 1_000_000;
// Inclusive local SDK bounds, not wire limits or permissions.
pub const MAX_RECORDS: usize = 2048;
pub const MAX_ID_BYTES: usize = 128;
pub const MAX_TEXT_BYTES: usize = 2048;
pub const MAX_QUERY_BYTES: usize = 4096;
pub const MAX_TAGS: usize = 8;
pub const MAX_TAG_BYTES: usize = 128;
pub const MAX_HITS: usize = 8;
pub const MAX_WEIGHT_PERMILLE: u32 = 100_000;
pub const MAX_FORGETFULNESS_PERMILLE: u32 = 1_000_000;

/// Already-authorized snapshot. Times are supplied event/memory milliseconds.
/// Zero stability has a one-millisecond floor; all u64 stability values work,
/// including values above the memory store's growth ceiling.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecallRecord {
    pub id: String,
    pub text: String,
    pub tags: Vec<String>,
    /// 1000 = 1x; must be 1..=MAX_WEIGHT_PERMILLE.
    pub weight_permille: u32,
    /// Exempts fading only, not relevance, validation or output limits.
    pub pinned: bool,
    pub last_used_ms: u64,
    pub stability_ms: u64,
}

/// Every variable input is explicit. No default seed or implicit clock.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecallQuery {
    pub text: String,
    pub tags: Vec<String>,
    /// Wrapping FNV-1a input, not secure randomness.
    pub seed: u64,
    /// 0..=MAX_HITS; larger limits are refused, not truncated.
    pub limit: usize,
    /// Memory time per event time: 1000 = 1x, zero = never forget.
    pub forgetfulness_permille: u32,
}

/// Detached literal text. Score is relevance before forgetting; chance is not authority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecallHit {
    pub id: String,
    pub text: String,
    pub score: u64,
    pub chance_ppm: u64,
}

/// Atomic refusal: no partial hits or mutated inputs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Limit(&'static str),
    InvalidId,
    DuplicateId,
    InvalidWeight,
    ClockRegressed,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Limit(field) => write!(f, "recall: {field} limit exceeded"),
            Self::InvalidId => f.write_str("recall: invalid ID"),
            Self::DuplicateId => f.write_str("recall: duplicate ID"),
            Self::InvalidWeight => f.write_str("recall: invalid weight"),
            Self::ClockRegressed => f.write_str("recall: event time regressed"),
        }
    }
}
impl std::error::Error for Error {}

/// Exact integer FSRS chance from `sdk/memory/src/recall.rs`:
/// floor(sqrt(floor(81*s*10^12/(81*s+19*t)))), s=max(stability_ms,1).
/// Inputs are memory milliseconds. Intermediates fit u128 even at u64 extremes.
pub fn chance_ppm(elapsed_ms: u64, stability_ms: u64) -> u64 {
    let s = u128::from(stability_ms.max(1));
    let scale = u128::from(PPM) * u128::from(PPM);
    ((81 * s * scale) / (81 * s + 19 * u128::from(elapsed_ms))).isqrt() as u64
}

/// Match distinct lowercase ASCII alphanumeric terms (tags tokenize the same
/// way, with at most eight distinct terms). Score is
/// (1000*shared_words + 2000*shared_tags)*weight/1000. A positive-score record
/// passes iff FNV-1a(seed little-endian || ID UTF-8) % PPM < chance.
/// Sort by descending score then ascending raw UTF-8 ID, independent of input
/// order. IDs have no Unicode normalization; Rust strings guarantee valid UTF-8.
///
/// Validate ALL inputs, even unmatched/pinned records and limit=0, before scoring.
/// Bounds are inclusive; strings count bytes, not characters. now_ms must be >=
/// every last_used_ms, including pinned records. This stateless helper cannot
/// detect regression between calls: the caller owns event ordering. Scaled
/// memory time saturates at u64::MAX, matching the memory SDK.
/// Temporary work is bounded by MAX_RECORDS and byte/tag caps; only top K output
/// texts are cloned. No input mutation or partial output is possible on refusal.
pub fn select_recall(
    records: &[RecallRecord],
    query: &RecallQuery,
    now_ms: u64,
) -> Result<Vec<RecallHit>, Error> {
    if records.len() > MAX_RECORDS {
        return Err(Error::Limit("records"));
    }
    if query.limit > MAX_HITS {
        return Err(Error::Limit("output"));
    }
    if query.forgetfulness_permille > MAX_FORGETFULNESS_PERMILLE {
        return Err(Error::Limit("forgetfulness"));
    }
    if query.text.len() > MAX_QUERY_BYTES {
        return Err(Error::Limit("query"));
    }
    check_tags(&query.tags)?;
    let mut ids = BTreeSet::new();
    // Check all sizes/IDs/times before tokenization, scoring or draws.
    for record in records {
        if record.id.is_empty()
            || record.id.len() > MAX_ID_BYTES
            || record.id.chars().any(char::is_control)
        {
            return Err(Error::InvalidId);
        }
        if !ids.insert(record.id.as_str()) {
            return Err(Error::DuplicateId);
        }
        if record.text.is_empty() || record.text.len() > MAX_TEXT_BYTES {
            return Err(Error::Limit("text"));
        }
        if !(1..=MAX_WEIGHT_PERMILLE).contains(&record.weight_permille) {
            return Err(Error::InvalidWeight);
        }
        if now_ms < record.last_used_ms {
            return Err(Error::ClockRegressed);
        }
        check_tags(&record.tags)?;
    }
    let tags = tag_terms(&query.tags)?;
    let record_tags = records
        .iter()
        .map(|r| tag_terms(&r.tags))
        .collect::<Result<Vec<_>, _>>()?;
    if query.limit == 0 {
        return Ok(Vec::new());
    }
    let words = terms(&query.text);
    let mut ranked: Vec<(&RecallRecord, u64, u64)> = Vec::with_capacity(query.limit + 1);
    for (record, tags_for_record) in records.iter().zip(&record_tags) {
        let overlap = terms(&record.text).intersection(&words).count() as u64;
        let tagged = tags_for_record.intersection(&tags).count() as u64;
        let score = (overlap * 1000 + tagged * 2000) * u64::from(record.weight_permille) / 1000;
        if score == 0 {
            continue;
        }
        let elapsed = (u128::from(now_ms - record.last_used_ms)
            * u128::from(query.forgetfulness_permille)
            / 1000)
            .min(u128::from(u64::MAX)) as u64;
        let chance = if record.pinned {
            PPM
        } else {
            chance_ppm(elapsed, record.stability_ms)
        };
        if draw(query.seed, &record.id) < chance {
            ranked.push((record, score, chance));
            ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
            ranked.truncate(query.limit);
        }
    }
    Ok(ranked
        .into_iter()
        .map(|(record, score, chance_ppm)| RecallHit {
            id: record.id.clone(),
            text: record.text.clone(),
            score,
            chance_ppm,
        })
        .collect())
}

fn check_tags(tags: &[String]) -> Result<(), Error> {
    if tags.len() > MAX_TAGS {
        return Err(Error::Limit("tags"));
    }
    if tags.iter().any(|t| t.len() > MAX_TAG_BYTES) {
        return Err(Error::Limit("tag bytes"));
    }
    Ok(())
}

fn terms(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

fn tag_terms(tags: &[String]) -> Result<BTreeSet<String>, Error> {
    let mut out = BTreeSet::new();
    for tag in tags {
        out.extend(terms(tag));
        if out.len() > MAX_TAGS {
            return Err(Error::Limit("tag terms"));
        }
    }
    Ok(out)
}

fn draw(seed: u64, id: &str) -> u64 {
    seed.to_le_bytes()
        .into_iter()
        .chain(id.bytes())
        .fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
        })
        % PPM
}
