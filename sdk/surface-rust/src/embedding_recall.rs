//! Opt-in offline recall over already-authorized snapshots and recorded i16 vectors.
//!
//! Vectors are observations, never authority. The caller authorizes ALL records
//! before calling; neither IDs, tags nor vector similarity grant access. This
//! stateless helper has no provider, storage, clock, global state, rendering,
//! touch or automatic prompt injection. Text remains literal caller-owned data.
//!
//! Integer math matches `sdk/memory/src/recall.rs`: cosine in ppm is
//! `dot*10^12 / floor(sqrt(norm_squared(a)*norm_squared(b)*10^12))`, with
//! signed division toward zero and zero for a zero norm. Embedding relevance is
//! `max(cosine-baseline,0)*3000/(1_000_000-baseline)` (integer floor).
//! Zero/negative/baseline-equal similarities add nothing, but lexical/tag matches
//! can still select them. Total relevance is `(1000*shared_words +
//! 2000*shared_tags + embedding_relevance)*weight_permille/1000`.
//!
//! The existing FSRS chance, pinned behavior, saturated memory time, seeded
//! FNV-1a draw and ascending raw UTF-8 ID tie-break are unchanged. No Unicode
//! normalization occurs. Output is descending relevance, not chance. All inputs
//! are validated before output, even for limit zero or unmatched records. Times
//! must not precede any record's last use; the caller owns ordering between calls.
//! Retain records, query, vectors, baseline and logical time for offline replay.
//! See the executable `examples/embedding_recall.rs`.

use crate::recall_selection::{self as recall, PPM, RecallHit, RecallQuery, RecallRecord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const MAX_DIMENSIONS: usize = 64;

/// Exactly one recorded observation per input record, keyed by its literal ID.
/// i16 is the memory reference's integer component domain; deserialization refuses
/// fractions, non-finite values and integers outside that domain.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RecordedVector {
    pub id: String,
    pub vector: Vec<i16>,
}

/// Atomic refusal, never partial output or input mutation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Recall(recall::Error),
    InvalidBaseline,
    InvalidDimension,
    MissingVector,
    DuplicateVectorId,
    UnknownVectorId,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Recall(e) => e.fmt(f),
            Self::InvalidBaseline => f.write_str("embedding recall: baseline must be < 1000000"),
            Self::InvalidDimension => {
                f.write_str("embedding recall: dimensions must match in 1..=64")
            }
            Self::MissingVector => f.write_str("embedding recall: missing recorded vector"),
            Self::DuplicateVectorId => f.write_str("embedding recall: duplicate vector ID"),
            Self::UnknownVectorId => f.write_str("embedding recall: unknown vector ID"),
        }
    }
}
impl std::error::Error for Error {}
impl From<recall::Error> for Error {
    fn from(e: recall::Error) -> Self {
        Self::Recall(e)
    }
}

/// Select at most query.limit hits using only explicit caller-owned inputs.
/// All existing recall bounds apply (including 2048 records and 8 hits).
/// Vectors must cover records exactly, without extras, duplicates or missing
/// observations; query_vector must be present even for empty input/limit zero.
/// Every vector is 1..=64 components, with the query's dimension. Zero vectors
/// are valid observations, not synthesized substitutes for missing data.
/// No input is truncated to satisfy a bound. Temporary memory is bounded by the
/// record/text/tag caps plus 2048*64 i16 components; only top-K text is cloned.
pub fn select_embedding_recall(
    records: &[RecallRecord],
    query: &RecallQuery,
    vectors: &[RecordedVector],
    query_vector: &[i16],
    baseline_ppm: u32,
    now_ms: u64,
) -> Result<Vec<RecallHit>, Error> {
    // Reuse the sibling's complete bounded validation, including tokenized tag
    // limits. Its detached lexical hits are discarded; no input is mutated.
    // This also avoids cloning potentially oversized input before validation.
    recall::select_recall(records, query, now_ms)?;
    if u64::from(baseline_ppm) >= PPM {
        return Err(Error::InvalidBaseline);
    }
    if query_vector.is_empty() || query_vector.len() > MAX_DIMENSIONS {
        return Err(Error::InvalidDimension);
    }
    if vectors.len() > recall::MAX_RECORDS {
        return Err(recall::Error::Limit("vectors").into());
    }
    let ids: BTreeSet<_> = records.iter().map(|r| r.id.as_str()).collect();
    let mut by_id = BTreeMap::new();
    for v in vectors {
        if !ids.contains(v.id.as_str()) {
            return Err(Error::UnknownVectorId);
        }
        if v.vector.len() != query_vector.len() {
            return Err(Error::InvalidDimension);
        }
        if by_id.insert(v.id.as_str(), v.vector.as_slice()).is_some() {
            return Err(Error::DuplicateVectorId);
        }
    }
    if by_id.len() != records.len() {
        return Err(Error::MissingVector);
    }
    if query.limit == 0 {
        return Ok(Vec::new());
    }

    let words = terms(&query.text);
    let tags = tag_terms(&query.tags);
    let mut ranked = Vec::with_capacity(query.limit + 1);
    for r in records {
        let overlap = terms(&r.text).intersection(&words).count() as u64;
        let tagged = tag_terms(&r.tags).intersection(&tags).count() as u64;
        let similarity = cosine_ppm(query_vector, by_id[r.id.as_str()]);
        let above = (similarity - i128::from(baseline_ppm)).max(0) as u64;
        let embedding = above * 3000 / (PPM - u64::from(baseline_ppm));
        let score =
            (overlap * 1000 + tagged * 2000 + embedding) * u64::from(r.weight_permille) / 1000;
        let elapsed =
            (u128::from(now_ms - r.last_used_ms) * u128::from(query.forgetfulness_permille) / 1000)
                .min(u128::from(u64::MAX)) as u64;
        let chance = if r.pinned {
            PPM
        } else {
            recall::chance_ppm(elapsed, r.stability_ms)
        };
        if score > 0 && draw(query.seed, &r.id) < chance {
            ranked.push((r, score, chance));
            ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
            ranked.truncate(query.limit);
        }
    }
    Ok(ranked
        .into_iter()
        .map(|(r, score, chance_ppm)| RecallHit {
            id: r.id.clone(),
            text: r.text.clone(),
            score,
            chance_ppm,
        })
        .collect())
}

fn cosine_ppm(a: &[i16], b: &[i16]) -> i128 {
    let dot: i128 = a
        .iter()
        .zip(b)
        .map(|(&x, &y)| i128::from(x) * i128::from(y))
        .sum();
    let norm = |v: &[i16]| {
        v.iter()
            .map(|&x| {
                let x = i128::from(x);
                (x * x) as u128
            })
            .sum::<u128>()
    };
    // At 64 i16 components each norm <= 2^36. Product * 10^12 < 2^112;
    // signed dot * 10^12 < 2^76. All intermediates fit, including i16::MIN.
    let denom = (norm(a) * norm(b) * u128::from(PPM).pow(2)).isqrt() as i128;
    if denom == 0 {
        0
    } else {
        dot * i128::from(PPM).pow(2) / denom
    }
}

// The sibling intentionally keeps its tokenizer/draw private. Preserve its exact
// profiles here; validation and FSRS math above use the public shared helpers.
fn terms(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}
fn tag_terms(tags: &[String]) -> BTreeSet<String> {
    tags.iter().flat_map(|t| terms(t)).collect()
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
