//! Explicit, pure opt-in recall over records the caller has already authorized.
//!
//! This is a lexical/tag projection of `sdk/memory::recall`: ASCII unique terms,
//! weighted milli-term scores, threshold 2000, seeded FNV draw and ID tie-break.
//! The caller supplies the reference forgetting chance (1_000_000 for pinned or
//! unfaded records); this helper does not implement forgetting, readers, rendering,
//! embeddings, persistence or authorization. Text is returned verbatim, never
//! inserted into a prompt. Provider disclosure still needs its own authorization.
//!
//! Retain `next_state` only on success. Reusing the same inputs replays exactly;
//! neither input is ever mutated. Times and cooldown are logical milliseconds,
//! explicitly supplied by the caller, never wall time. A successful no-hit call
//! advances the proposed clock too. Equal timestamps are legal, including a zero
//! cooldown. IDs must remain stable within the caller's retained state namespace.
use std::collections::BTreeSet;

pub const UNBIDDEN_MIN_SCORE: u64 = 2000;
pub const PPM: u32 = 1_000_000;
pub const MAX_RECORDS: usize = 256;
pub const MAX_TEXT_BYTES: usize = 2048;
pub const MAX_QUERY_BYTES: usize = 4096;
pub const MAX_ID_BYTES: usize = 128;
pub const MAX_TAGS: usize = 8;
pub const MAX_TAG_BYTES: usize = 128;
/// Sum of all supplied text, IDs and tags (including retained state IDs).
pub const MAX_INPUT_BYTES: usize = 524_288;
/// Conservative term-comparison budget, checked before tokenization/ranking.
pub const MAX_WORK: usize = 2_000_000;
/// Canonical snapshot size: 8-byte clock, 4-byte count, then each entry's
/// 4-byte ID length, UTF-8 ID bytes and 8-byte timestamp. Not a wire format.
pub const MAX_SNAPSHOT_BYTES: usize = 12 + MAX_RECORDS * (12 + MAX_ID_BYTES);
/// Returned text + ID + score; the state is bounded separately above.
pub const MAX_OUTPUT_BYTES: usize = MAX_TEXT_BYTES + MAX_ID_BYTES + 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Limit(&'static str),
    Invalid(&'static str),
    ClockRegressed,
    DuplicateId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cooldown {
    pub id: String,
    pub last_unbidden_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct State {
    pub clock_ms: u64,
    /// Canonical strictly ascending IDs. Entries may outlive the supplied corpus;
    /// the caller explicitly retires them rather than silently losing cooldowns.
    pub entries: Vec<Cooldown>,
}

#[derive(Debug, Clone, Copy)]
pub struct Record<'a> {
    pub id: &'a str,
    pub text: &'a str,
    pub tags: &'a [&'a str],
    /// Reference weight: 1..=100_000 (1000 = 1.0).
    pub weight_permille: u32,
    /// Recorded/precomputed reference chance, 0..=1_000_000.
    pub chance_ppm: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct Perception<'a> {
    pub text: &'a str,
    pub tags: &'a [&'a str],
    pub seed: u64,
    pub now_ms: u64,
    pub cooldown_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit<'a> {
    pub id: &'a str,
    pub text: &'a str,
    pub score: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection<'a> {
    pub hit: Option<Hit<'a>>,
    pub next_state: State,
}

fn id_valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_BYTES && !id.chars().any(char::is_control)
}

fn tag_bytes(tags: &[&str]) -> Result<usize, Error> {
    if tags.len() > MAX_TAGS || tags.iter().any(|t| t.len() > MAX_TAG_BYTES) {
        return Err(Error::Limit("tags"));
    }
    Ok(tags.iter().map(|t| t.len()).sum())
}

fn terms(text: &str) -> BTreeSet<String> {
    text.as_bytes()
        .split(|b| !b.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| {
            t.iter()
                .map(|b| char::from(b.to_ascii_lowercase()))
                .collect()
        })
        .collect()
}

fn tag_terms(tags: &[&str]) -> Result<BTreeSet<String>, Error> {
    let out: BTreeSet<_> = tags.iter().flat_map(|t| terms(t)).collect();
    if out.len() > MAX_TAGS {
        return Err(Error::Limit("tag terms"));
    }
    Ok(out)
}

fn draw(seed: u64, id: &str) -> u64 {
    seed.to_le_bytes()
        .iter()
        .chain(id.as_bytes())
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
        })
        % u64::from(PPM)
}

/// Select at most one record and propose bounded cooldown state. No I/O or host
/// calls. All length/work/snapshot/output bounds are preflighted before scoring;
/// malformed tags and duplicate IDs refuse the entire call, even if irrelevant.
/// The fixed output ceiling fits every valid record (no truncation).
pub fn select<'a>(
    perception: Perception<'_>,
    authorized_records: &'a [Record<'a>],
    state: &State,
) -> Result<Selection<'a>, Error> {
    if authorized_records.len() > MAX_RECORDS || state.entries.len() > MAX_RECORDS {
        return Err(Error::Limit("records or cooldowns"));
    }
    if perception.text.len() > MAX_QUERY_BYTES {
        return Err(Error::Limit("perception"));
    }
    if perception.now_ms < state.clock_ms {
        return Err(Error::ClockRegressed);
    }
    let mut bytes = perception.text.len() + tag_bytes(perception.tags)?;
    let mut snapshot = 12;
    let mut previous: Option<&str> = None;
    for entry in &state.entries {
        if !id_valid(&entry.id) || entry.last_unbidden_ms > state.clock_ms {
            return Err(Error::Invalid("cooldown"));
        }
        if previous.is_some_and(|p| p >= entry.id.as_str()) {
            return Err(Error::DuplicateId);
        }
        previous = Some(&entry.id);
        bytes += entry.id.len();
        snapshot += 12 + entry.id.len();
    }
    let mut work = 0;
    for record in authorized_records {
        if !id_valid(record.id) {
            return Err(Error::Invalid("id"));
        }
        if record.text.is_empty() || record.text.len() > MAX_TEXT_BYTES {
            return Err(Error::Limit("text"));
        }
        if !(1..=100_000).contains(&record.weight_permille) || record.chance_ppm > PPM {
            return Err(Error::Invalid("weight or chance"));
        }
        let tags = tag_bytes(record.tags)?;
        bytes += record.id.len() + record.text.len() + tags;
        // Intersection visits no more than the sum of the two term counts;
        // each term needs at least one byte. Includes tokenization and tags.
        work += 2
            * (perception.text.len()
                + record.text.len()
                + tags
                + perception.tags.iter().map(|t| t.len()).sum::<usize>());
    }
    if bytes > MAX_INPUT_BYTES || work > MAX_WORK || snapshot > MAX_SNAPSHOT_BYTES {
        return Err(Error::Limit("input, work or snapshot"));
    }
    // Reserve space for any possible winner before ranking. A full retained
    // snapshot refuses a corpus containing new IDs, even if none would match;
    // the caller must explicitly retire entries, never silently evict cooldowns.
    let largest_new = authorized_records
        .iter()
        .filter(|r| {
            state
                .entries
                .binary_search_by(|e| e.id.as_str().cmp(r.id))
                .is_err()
        })
        .map(|r| r.id.len())
        .max();
    if let Some(len) = largest_new {
        if state.entries.len() == MAX_RECORDS || snapshot + 12 + len > MAX_SNAPSHOT_BYTES {
            return Err(Error::Limit("next snapshot"));
        }
    }
    // Bounded validation/allocation only after the scalar preflight above.
    let mut ids = BTreeSet::new();
    let words = terms(perception.text);
    let tags = tag_terms(perception.tags)?;
    let mut validated_tags = Vec::with_capacity(authorized_records.len());
    for record in authorized_records {
        if !ids.insert(record.id) {
            return Err(Error::DuplicateId);
        }
        validated_tags.push(tag_terms(record.tags)?);
    }
    let mut best: Option<Hit<'a>> = None;
    for (record, record_tags) in authorized_records.iter().zip(&validated_tags) {
        let last = state
            .entries
            .binary_search_by(|e| e.id.as_str().cmp(record.id))
            .ok()
            .map(|i| state.entries[i].last_unbidden_ms);
        if last.is_some_and(|at| perception.now_ms - at < perception.cooldown_ms) {
            continue;
        }
        let overlap = terms(record.text).intersection(&words).count() as u64;
        let tagged = record_tags.intersection(&tags).count() as u64;
        let score = (overlap * 1000 + tagged * 2000) * u64::from(record.weight_permille) / 1000;
        if score < UNBIDDEN_MIN_SCORE
            || draw(perception.seed, record.id) >= u64::from(record.chance_ppm)
        {
            continue;
        }
        if best.is_none_or(|b| score > b.score || (score == b.score && record.id < b.id)) {
            best = Some(Hit {
                id: record.id,
                text: record.text,
                score,
            });
        }
    }
    let mut next_state = state.clone();
    next_state.clock_ms = perception.now_ms;
    if let Some(hit) = best {
        match next_state
            .entries
            .binary_search_by(|e| e.id.as_str().cmp(hit.id))
        {
            Ok(i) => next_state.entries[i].last_unbidden_ms = perception.now_ms,
            Err(i) => next_state.entries.insert(
                i,
                Cooldown {
                    id: hit.id.into(),
                    last_unbidden_ms: perception.now_ms,
                },
            ),
        }
    }
    Ok(Selection {
        hit: best,
        next_state,
    })
}
