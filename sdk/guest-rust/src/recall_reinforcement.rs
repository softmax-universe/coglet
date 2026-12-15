//! Opt-in, caller-owned recall initialization and explicit reinforcement.
//!
//! Only already-authorized metadata belongs here. No provider, storage, clock,
//! global state, reader inference, or prompt injection is involved. Selection is
//! not use: call [`batch_touch`] only after deciding which records were used.
//! Keep the returned [`Snapshot`] (including its clock) to enforce event ordering;
//! this helper cannot detect a caller replaying an older snapshot.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

// Reuse the shipped local SDK's exact fixed-point curve, not a second formula.
// Other selection entrypoints in this private source module are not used here.
#[allow(dead_code)]
#[path = "../../surface-rust/src/recall_selection.rs"]
mod recall_math;
pub use recall_math::{DAY_MS, PPM, chance_ppm};

pub const MAX_RECORDS: usize = 2048;
pub const MAX_TOUCH_IDS: usize = 2048;
pub const MAX_ID_BYTES: usize = 128;
pub const MAX_WEIGHT_PERMILLE: u32 = 100_000;
pub const MAX_FORGETFULNESS_PERMILLE: u32 = 1_000_000;
/// Ten memory-years, matching `sdk/memory/src/recall.rs`.
pub const MAX_STABILITY_MS: u64 = 3650 * DAY_MS;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Episode,
    Fact,
}

/// Metadata only; the caller owns text, authorization, and persistence separately.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: String,
    pub kind: Kind,
    pub weight_permille: u32,
    pub pinned: bool,
    pub created_ms: u64,
    pub last_used_ms: u64,
    pub stability_ms: u64,
    pub uses: u32,
}

/// Caller-owned logical clock must be retained even for empty/no-touch batches.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub clock_ms: u64,
    pub records: Vec<Record>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("recall reinforcement: {0} limit exceeded")]
    Limit(&'static str),
    #[error("recall reinforcement: invalid ID")]
    InvalidId,
    #[error("recall reinforcement: duplicate ID")]
    DuplicateId,
    #[error("recall reinforcement: unknown touch ID")]
    UnknownId,
    #[error("recall reinforcement: invalid weight")]
    InvalidWeight,
    #[error("recall reinforcement: malformed state")]
    InvalidState,
    #[error("recall reinforcement: logical time regressed")]
    ClockRegressed,
}

fn check_id(id: &str) -> Result<(), Error> {
    if id.is_empty() || id.len() > MAX_ID_BYTES || id.chars().any(char::is_control) {
        return Err(Error::InvalidId);
    }
    Ok(())
}

fn check_weight(weight: u32) -> Result<(), Error> {
    if !(1..=MAX_WEIGHT_PERMILLE).contains(&weight) {
        return Err(Error::InvalidWeight);
    }
    Ok(())
}

/// Start an episode at one day, a fact at four days, times weight/1000.
/// Integer division floors, then clamps to 1ms..=MAX_STABILITY_MS. Weight is
/// 1..=100_000; pinning does not alter initial stability. Uses start at zero.
/// When adding to an existing snapshot, the caller must retain its monotonic
/// clock and unique IDs; [`batch_touch`] validates the complete assembled state.
pub fn initialize(
    id: &str,
    kind: Kind,
    weight_permille: u32,
    pinned: bool,
    now_ms: u64,
) -> Result<Record, Error> {
    check_id(id)?;
    check_weight(weight_permille)?;
    let days = match kind {
        Kind::Episode => 1u128,
        Kind::Fact => 4u128,
    };
    let stability = days * u128::from(DAY_MS) * u128::from(weight_permille) / 1000;
    Ok(Record {
        id: id.into(),
        kind,
        weight_permille,
        pinned,
        created_ms: now_ms,
        last_used_ms: now_ms,
        stability_ms: stability.clamp(1, u128::from(MAX_STABILITY_MS)) as u64,
        uses: 0,
    })
}

/// Transactional explicit use: validate every record and touch ID first, then
/// return a detached snapshot in input order. Neither success nor refusal mutates
/// any input. Duplicate IDs (including repeated touches), unknown IDs, invalid
/// weights/stability/timestamp ordering, over-limits and regressed time refuse the
/// whole batch, even when an offending record is not touched or is pinned.
///
/// Memory elapsed = min(u64::MAX, (now-last_used)*forgetfulness/1000).
/// Growth = floor(stability * (PPM + 15*(PPM-chance)) / PPM), ceiling ten years.
/// A pinned record's chance is PPM, so its stability does not grow, but explicit
/// use still advances last_used and saturating-increments uses. Same-time touches
/// in separate batches count as distinct explicit uses. Empty touches advance the
/// snapshot clock only. Equal time is allowed; regressed time never is.
pub fn batch_touch(
    snapshot: &Snapshot,
    touch_ids: &[String],
    now_ms: u64,
    forgetfulness_permille: u32,
) -> Result<Snapshot, Error> {
    if snapshot.records.len() > MAX_RECORDS {
        return Err(Error::Limit("records"));
    }
    if touch_ids.len() > MAX_TOUCH_IDS {
        return Err(Error::Limit("touch IDs"));
    }
    if forgetfulness_permille > MAX_FORGETFULNESS_PERMILLE {
        return Err(Error::Limit("forgetfulness"));
    }
    if now_ms < snapshot.clock_ms {
        return Err(Error::ClockRegressed);
    }
    let mut ids = BTreeSet::new();
    for record in &snapshot.records {
        check_id(&record.id)?;
        check_weight(record.weight_permille)?;
        if !ids.insert(record.id.as_str()) {
            return Err(Error::DuplicateId);
        }
        if !(1..=MAX_STABILITY_MS).contains(&record.stability_ms)
            || record.created_ms > record.last_used_ms
            || record.last_used_ms > snapshot.clock_ms
        {
            return Err(Error::InvalidState);
        }
    }
    let mut touched = BTreeSet::new();
    for id in touch_ids {
        check_id(id)?;
        if !touched.insert(id.as_str()) {
            return Err(Error::DuplicateId);
        }
        if !ids.contains(id.as_str()) {
            return Err(Error::UnknownId);
        }
    }
    let mut next = snapshot.clone();
    next.clock_ms = now_ms;
    for record in &mut next.records {
        if !touched.contains(record.id.as_str()) {
            continue;
        }
        let elapsed =
            (u128::from(now_ms - record.last_used_ms) * u128::from(forgetfulness_permille) / 1000)
                .min(u128::from(u64::MAX)) as u64;
        let chance = if record.pinned {
            PPM
        } else {
            chance_ppm(elapsed, record.stability_ms)
        };
        let grown = u128::from(record.stability_ms)
            * (u128::from(PPM) + 15 * u128::from(PPM - chance))
            / u128::from(PPM);
        record.stability_ms = grown.min(u128::from(MAX_STABILITY_MS)) as u64;
        record.last_used_ms = now_ms;
        record.uses = record.uses.saturating_add(1);
    }
    Ok(next)
}
