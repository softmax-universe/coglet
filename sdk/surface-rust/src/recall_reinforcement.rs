//! Explicit reinforcement of already-authorized, caller-owned recall snapshots.
//!
//! Selection is not use: only [`touch_recall`] updates use metadata. These pure
//! helpers never persist, read a clock, authorize data, call a provider, inject
//! prompts, or decay/sweep records. Keep the returned snapshot (including its
//! clock) to preserve ordering across calls. All output is detached from input.

use crate::recall_selection::{self as selection, RecallQuery, RecallRecord, DAY_MS, PPM};
use std::collections::BTreeSet;
use std::fmt;

/// Inclusive ten-memory-year ceiling for reinforcement (not selection).
pub const MAX_STABILITY_MS: u64 = 3650 * DAY_MS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecallMemoryKind {
    Episode,
    Fact,
}

/// Caller-authorized literal data, with no inferred witnesses or permissions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecallInitialRecord {
    pub id: String,
    pub text: String,
    pub tags: Vec<String>,
    pub weight_permille: u32,
    pub pinned: bool,
    pub kind: RecallMemoryKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecallReinforcementRecord {
    /// Clone/project this into selection; selection never reinforces it.
    pub record: RecallRecord,
    pub kind: RecallMemoryKind,
    pub created_ms: u64,
    pub uses: u32,
}

/// A local value, not a wire or persistence format. Public fields permit caller
/// reconstruction; every touch revalidates the complete snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecallReinforcementSnapshot {
    pub clock_ms: u64,
    pub records: Vec<RecallReinforcementRecord>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Selection(selection::Error),
    InvalidState,
    UnknownId,
}

impl From<selection::Error> for Error {
    fn from(error: selection::Error) -> Self {
        Self::Selection(error)
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Selection(error) => error.fmt(f),
            Self::InvalidState => f.write_str("recall reinforcement: malformed state"),
            Self::UnknownId => f.write_str("recall reinforcement: unknown touch ID"),
        }
    }
}
impl std::error::Error for Error {}

/// Initialize at one logical event time, with zero uses. Episode stability is
/// one memory-day and fact stability four, scaled by weight/1000 and clamped to
/// [1, MAX_STABILITY_MS]. Failure returns no partial snapshot and mutates nothing.
pub fn initialize_recall_reinforcement(
    records: &[RecallInitialRecord],
    now_ms: u64,
) -> Result<RecallReinforcementSnapshot, Error> {
    if records.len() > selection::MAX_RECORDS {
        return Err(selection::Error::Limit("records").into());
    }
    // Bound every owned field before cloning. In particular, shared oversized
    // tag vectors must not be copied once per row before refusal.
    for row in records {
        if row.id.len() > selection::MAX_ID_BYTES {
            return Err(selection::Error::InvalidId.into());
        }
        if row.text.len() > selection::MAX_TEXT_BYTES {
            return Err(selection::Error::Limit("text").into());
        }
        if row.tags.len() > selection::MAX_TAGS
            || row
                .tags
                .iter()
                .any(|tag| tag.len() > selection::MAX_TAG_BYTES)
        {
            return Err(selection::Error::Limit("tags").into());
        }
        if !(1..=selection::MAX_WEIGHT_PERMILLE).contains(&row.weight_permille) {
            return Err(selection::Error::InvalidWeight.into());
        }
    }
    let snapshot = RecallReinforcementSnapshot {
        clock_ms: now_ms,
        records: records
            .iter()
            .map(|row| {
                let days = match row.kind {
                    RecallMemoryKind::Episode => 1,
                    RecallMemoryKind::Fact => 4,
                };
                RecallReinforcementRecord {
                    record: RecallRecord {
                        id: row.id.clone(),
                        text: row.text.clone(),
                        tags: row.tags.clone(),
                        weight_permille: row.weight_permille,
                        pinned: row.pinned,
                        last_used_ms: now_ms,
                        stability_ms: (days * DAY_MS * u64::from(row.weight_permille) / 1000)
                            .clamp(1, MAX_STABILITY_MS),
                    },
                    kind: row.kind,
                    created_ms: now_ms,
                    uses: 0,
                }
            })
            .collect(),
    };
    validate(&snapshot)?;
    Ok(snapshot)
}

/// Explicit atomic use. Validate ALL rows, IDs, configuration and time before
/// cloning or updating anything. Duplicate/unknown IDs and backwards time refuse
/// the entire batch. Empty touches advance the clock; same-time touches are legal.
///
/// Elapsed event time is scaled by forgetfulness/1000, saturating at u64::MAX.
/// Chance uses selection's exact integer square-root formula. Growth is
/// floor(stability * (PPM + 15*(PPM-chance))/PPM), capped at ten memory-years.
/// Pinned records keep stability but update last-use and saturating use count.
pub fn touch_recall(
    snapshot: &RecallReinforcementSnapshot,
    ids: &[&str],
    now_ms: u64,
    forgetfulness_permille: u32,
) -> Result<RecallReinforcementSnapshot, Error> {
    if ids.len() > selection::MAX_RECORDS {
        return Err(selection::Error::Limit("touch IDs").into());
    }
    if forgetfulness_permille > selection::MAX_FORGETFULNESS_PERMILLE {
        return Err(selection::Error::Limit("forgetfulness").into());
    }
    let known = validate(snapshot)?;
    if now_ms < snapshot.clock_ms {
        return Err(selection::Error::ClockRegressed.into());
    }
    let mut touched = BTreeSet::new();
    for &id in ids {
        if id.is_empty() || id.len() > selection::MAX_ID_BYTES || id.chars().any(char::is_control) {
            return Err(selection::Error::InvalidId.into());
        }
        if !touched.insert(id) {
            return Err(selection::Error::DuplicateId.into());
        }
        if !known.contains(id) {
            return Err(Error::UnknownId);
        }
    }
    let mut next = snapshot.clone();
    next.clock_ms = now_ms;
    for row in &mut next.records {
        if !touched.contains(row.record.id.as_str()) {
            continue;
        }
        let elapsed = (u128::from(now_ms - row.record.last_used_ms)
            * u128::from(forgetfulness_permille)
            / 1000)
            .min(u128::from(u64::MAX)) as u64;
        let chance = if row.record.pinned {
            PPM
        } else {
            selection::chance_ppm(elapsed, row.record.stability_ms)
        };
        // Validated stability <= ten years: even the 16x product fits u64.
        row.record.stability_ms =
            (row.record.stability_ms * (PPM + 15 * (PPM - chance)) / PPM).min(MAX_STABILITY_MS);
        row.record.last_used_ms = now_ms;
        row.uses = row.uses.saturating_add(1);
    }
    Ok(next)
}

fn validate(snapshot: &RecallReinforcementSnapshot) -> Result<BTreeSet<&str>, Error> {
    if snapshot.records.len() > selection::MAX_RECORDS {
        return Err(selection::Error::Limit("records").into());
    }
    let query = RecallQuery {
        text: String::new(),
        tags: Vec::new(),
        seed: 0,
        limit: 0,
        forgetfulness_permille: 0,
    };
    let mut ids = BTreeSet::new();
    for row in &snapshot.records {
        if row.created_ms > row.record.last_used_ms
            || !(1..=MAX_STABILITY_MS).contains(&row.record.stability_ms)
        {
            return Err(Error::InvalidState);
        }
        // Reuse full selection validation, including tag terms and clock. A
        // borrowed one-row slice avoids cloning unchecked strings/tag vectors.
        selection::select_recall(std::slice::from_ref(&row.record), &query, snapshot.clock_ms)?;
        if !ids.insert(row.record.id.as_str()) {
            return Err(selection::Error::DuplicateId.into());
        }
    }
    Ok(ids)
}
