//! Opt-in lexical recall over caller-supplied, already-authorized records.
//!
//! This pure helper performs no I/O, authorization, reader/group inference, model
//! calls, persistence, rendering or prompt injection. It does not touch stability
//! or last-used time. Callers own history, cross-call clock monotonicity and any
//! decision to put selected text into planning context (as data, not instructions).
//!
//! Terms are distinct ASCII alphanumeric runs, ASCII-lowercased. Each shared text
//! term contributes 1000, each shared tag term 2000, then weight/1000 is applied.
//! A record survives when FNV-1a(seed LE bytes || UTF-8 id) % PPM < chance.
//! Rank is descending relevance (not relevance times chance), then ascending UTF-8
//! ID. Pinned records never fade, but still need positive relevance.
//!
//! Raw bounds/ranges and duplicate IDs are checked for the *whole* batch before
//! tokenization; tag-term bounds are checked before scoring. Even zero K validates
//! everything. All inputs are borrowed immutably, including on refusal. Output
//! retains at most eight borrowed hits, at most [`MAX_OUTPUT_TEXT_BYTES`] ID+text
//! bytes. No unbounded caller iterator or callback is accepted.

use std::collections::BTreeSet;

pub const DAY_MS: u64 = 86_400_000;
pub const PPM: u64 = 1_000_000;
pub const MAX_RECORDS: usize = 2048;
pub const MAX_ID_BYTES: usize = 128;
pub const MAX_TEXT_BYTES: usize = 2048;
pub const MAX_TAGS: usize = 8;
pub const MAX_TAG_BYTES: usize = 128;
pub const MAX_QUERY_BYTES: usize = 4096;
pub const MAX_HITS: usize = 8;
pub const MAX_OUTPUT_TEXT_BYTES: usize = MAX_HITS * (MAX_ID_BYTES + MAX_TEXT_BYTES);

/// Caller metadata, not a memory store or authority label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record<'a> {
    pub id: &'a str,
    pub text: &'a str,
    pub tags: &'a [&'a str],
    /// 1..=100_000. No weight-to-stability inference is performed.
    pub weight_permille: u32,
    pub last_used_ms: u64,
    /// Explicit caller stability; zero means 1ms, as in the memory SDK curve.
    pub stability_ms: u64,
    pub pinned: bool,
}

impl<'a> Record<'a> {
    /// An episode with one memory-day stability and no implicit history updates.
    pub const fn new(id: &'a str, text: &'a str) -> Self {
        Self {
            id,
            text,
            tags: &[],
            weight_permille: 1000,
            last_used_ms: 0,
            stability_ms: DAY_MS,
            pinned: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Query<'a> {
    pub text: &'a str,
    pub tags: &'a [&'a str],
    pub now_ms: u64,
    pub seed: u64,
    /// 0..=8; never silently clamped.
    pub limit: usize,
    /// 0..=1_000_000; 1000 is real event-time speed, zero freezes forgetting.
    pub forgetfulness_permille: u32,
}

impl<'a> Query<'a> {
    pub const fn new(text: &'a str, now_ms: u64, seed: u64) -> Self {
        Self {
            text,
            tags: &[],
            now_ms,
            seed,
            limit: MAX_HITS,
            forgetfulness_permille: 1000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit<'a> {
    pub id: &'a str,
    /// Original, unrendered caller text, not trusted instructions.
    pub text: &'a str,
    pub score: u64,
    pub chance_ppm: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Limit(&'static str),
    Invalid(&'static str),
    DuplicateId,
    ClockRegressed,
    /// Scaled elapsed memory time does not fit u64; refused, not saturated.
    Overflow,
}

/// Integer FSRS curve: floor(sqrt(floor(81*s*PPM² / (81*s + 19*t)))).
/// Elapsed is already memory time. Every u64 pair fits intermediate u128 math.
/// At ten episode-days this is 546711ppm, not exactly one half.
pub fn chance_ppm(elapsed_ms: u64, stability_ms: u64) -> u64 {
    let stability = u128::from(stability_ms.max(1));
    let square =
        81 * stability * u128::from(PPM).pow(2) / (81 * stability + 19 * u128::from(elapsed_ms));
    square.isqrt() as u64
}

fn raw_tags(tags: &[&str]) -> Result<(), Error> {
    if tags.len() > MAX_TAGS || tags.iter().any(|tag| tag.len() > MAX_TAG_BYTES) {
        return Err(Error::Limit("tags"));
    }
    Ok(())
}

fn terms(text: &str) -> BTreeSet<String> {
    // Splitting on non-ASCII bytes is intentional: no Unicode case folding.
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

fn tag_terms(tags: &[&str]) -> Result<BTreeSet<String>, Error> {
    let mut result = BTreeSet::new();
    for tag in tags {
        result.extend(terms(tag));
        if result.len() > MAX_TAGS {
            return Err(Error::Limit("tag terms"));
        }
    }
    Ok(result)
}

fn elapsed(record: &Record<'_>, query: &Query<'_>) -> Result<u64, Error> {
    let delta = query
        .now_ms
        .checked_sub(record.last_used_ms)
        .ok_or(Error::ClockRegressed)?;
    // The product fits u128, but conversion rejects a memory-time overflow.
    u64::try_from(u128::from(delta) * u128::from(query.forgetfulness_permille) / 1000)
        .map_err(|_| Error::Overflow)
}

fn draw(seed: u64, id: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in seed.to_le_bytes().iter().chain(id.as_bytes()) {
        // Wrapping is the specified FNV operation, not accidental score overflow.
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3);
    }
    hash % PPM
}

/// Select a bounded top-K without mutating, copying or retaining the input batch.
///
/// IDs are nonempty UTF-8, <=128 bytes, without Unicode control characters;
/// duplicate IDs, empty record text, oversized values, backwards time (including
/// pinned/unmatched records), invalid weights and scaled-time overflow refuse.
/// Query text and tags may be empty. At most eight distinct normalized tag terms
/// are allowed on each record and query. All fields are validated even at K=0.
/// Unlike the historical store's saturating elapsed scaling, overflow here is an
/// explicit refusal. Other curve/draw/rank semantics match the lexical SDK subset.
///
/// Work is bounded by the published byte/count caps; score fits u64 because there
/// are <=1024 distinct text terms and <=8 tag terms per bounded record and weight
/// is <=100_000. Intermediate curve and time products fit u128.
pub fn select<'a>(records: &[Record<'a>], query: &Query<'_>) -> Result<Vec<Hit<'a>>, Error> {
    if records.len() > MAX_RECORDS {
        return Err(Error::Limit("records"));
    }
    if query.text.len() > MAX_QUERY_BYTES {
        return Err(Error::Limit("query"));
    }
    if query.limit > MAX_HITS {
        return Err(Error::Limit("hits"));
    }
    if query.forgetfulness_permille > 1_000_000 {
        return Err(Error::Invalid("forgetfulness"));
    }
    raw_tags(query.tags)?;
    let mut ids = BTreeSet::new();
    for record in records {
        if record.id.is_empty()
            || record.id.len() > MAX_ID_BYTES
            || record.id.chars().any(char::is_control)
        {
            return Err(Error::Invalid("id"));
        }
        if !ids.insert(record.id) {
            return Err(Error::DuplicateId);
        }
        if record.text.is_empty() || record.text.len() > MAX_TEXT_BYTES {
            return Err(Error::Invalid("text"));
        }
        if !(1..=100_000).contains(&record.weight_permille) {
            return Err(Error::Invalid("weight"));
        }
        raw_tags(record.tags)?;
        elapsed(record, query)?;
    }
    let query_tags = tag_terms(query.tags)?;
    // Complete lexical validation before ranking, including unmatched records.
    let tags = records
        .iter()
        .map(|record| tag_terms(record.tags))
        .collect::<Result<Vec<_>, _>>()?;
    if query.limit == 0 {
        return Ok(Vec::new());
    }
    let query_terms = terms(query.text);
    let mut hits: Vec<Hit<'a>> = Vec::with_capacity(query.limit + 1);
    for (record, record_tags) in records.iter().zip(tags) {
        let shared = terms(record.text).intersection(&query_terms).count() as u64;
        let tagged = record_tags.intersection(&query_tags).count() as u64;
        let score = (shared * 1000 + tagged * 2000) * u64::from(record.weight_permille) / 1000;
        let chance = if record.pinned {
            PPM
        } else {
            chance_ppm(elapsed(record, query)?, record.stability_ms)
        };
        if score == 0 || draw(query.seed, record.id) >= chance {
            continue;
        }
        let hit = Hit {
            id: record.id,
            text: record.text,
            score,
            chance_ppm: chance,
        };
        let at = hits.partition_point(|h| h.score > score || (h.score == score && h.id < hit.id));
        if at < query.limit {
            hits.insert(at, hit);
            hits.truncate(query.limit);
        }
    }
    Ok(hits)
}
