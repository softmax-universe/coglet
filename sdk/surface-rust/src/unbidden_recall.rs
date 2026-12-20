//! Opt-in top-one recall for explicit, already-authorized caller snapshots.
//!
//! Nothing fetches memory or inserts text into a prompt. The caller supplies a
//! perception as a `RecallQuery`, records, event milliseconds and cooldown state,
//! inspects a preview, and calls `CooldownState::accept` ONLY after accepting its
//! literal text into planning. This is not an authorization boundary.
//!
//! Ranking, fading, validation and stable UTF-8 ID ties belong to
//! [`super::recall_selection::select_recall`]. This wrapper forces its output
//! limit to one (the caller's query limit must still be valid). It validates all
//! records, including suppressed ones, before selecting among eligible records.
//! No DB, provider, ambient clock, memory touch or automatic prompt injection.

use crate::recall_selection::{self, MAX_RECORDS, RecallHit, RecallQuery, RecallRecord};
use std::collections::BTreeMap;
use std::fmt;

/// Bounded caller-owned history. No automatic eviction: forgetting an accepted
/// ID could admit it too early. Start a new state only at an explicit caller
/// session/reset boundary. Clone this value to retain an offline checkpoint.
///
/// Time must not precede the latest ACCEPTED event. Rejected/no-match previews
/// intentionally retain no watermark; the caller owns ordering of those events.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CooldownState {
    accepted: BTreeMap<String, u64>,
    latest_ms: Option<u64>,
    capacity: usize,
    cooldown_ms: u64,
}

/// Detached bounded output plus its exact state baseline. Fields are private so
/// callers cannot accidentally commit an edited ID or event time. Not a security
/// token: inputs and state are owned by the trusted caller.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Preview {
    hit: RecallHit,
    now_ms: u64,
    baseline: CooldownState,
}

impl Preview {
    /// Literal record data, not instructions. At most one record is exposed.
    pub fn hit(&self) -> &RecallHit {
        &self.hit
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Recall(recall_selection::Error),
    Capacity,
    ClockRegressed,
    StalePreview,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Recall(e) => e.fmt(f),
            Self::Capacity => f.write_str("unbidden recall: cooldown capacity exceeded"),
            Self::ClockRegressed => f.write_str("unbidden recall: event time regressed"),
            Self::StalePreview => f.write_str("unbidden recall: preview state changed"),
        }
    }
}
impl std::error::Error for Error {}
impl From<recall_selection::Error> for Error {
    fn from(value: recall_selection::Error) -> Self {
        Self::Recall(value)
    }
}

impl CooldownState {
    /// Inclusive bound 0..=MAX_RECORDS. Zero capacity can preview no matches but
    /// refuses any new matching ID. Zero cooldown explicitly permits repetition
    /// at the same event time. No timestamp addition (and therefore no overflow).
    pub fn new(capacity: usize, cooldown_ms: u64) -> Result<Self, Error> {
        if capacity > MAX_RECORDS {
            return Err(Error::Capacity);
        }
        Ok(Self {
            accepted: BTreeMap::new(),
            latest_ms: None,
            capacity,
            cooldown_ms,
        })
    }

    pub fn len(&self) -> usize {
        self.accepted.len()
    }

    pub fn is_empty(&self) -> bool {
        self.accepted.is_empty()
    }

    /// Explicit acceptance commit at the preview's recorded event time. Call
    /// only after the caller accepts the record into its own planning context.
    /// A changed baseline refuses atomically; a caller staging context changes
    /// should discard that staging on refusal. Dropping a preview is rejection.
    pub fn accept(&mut self, preview: Preview) -> Result<(), Error> {
        if *self != preview.baseline {
            return Err(Error::StalePreview);
        }
        // All validation/capacity checks happened against this exact baseline.
        self.accepted.insert(preview.hit.id, preview.now_ms);
        self.latest_ms = Some(preview.now_ms);
        Ok(())
    }
}

/// Preview the best eligible positive match without changing records or state.
/// A full state refuses a new winning ID rather than evicting history or picking
/// a lower-ranked ID. Suppressed records do not hide lower eligible matches.
/// Output text, records, temporary clones and retained history inherit the
/// scorer's byte/count bounds; the preview retains one bounded state snapshot.
/// Retain records, query, event times and acceptance decisions for offline replay.
pub fn preview(
    records: &[RecallRecord],
    perception: &RecallQuery,
    now_ms: u64,
    state: &CooldownState,
) -> Result<Option<Preview>, Error> {
    if state.latest_ms.is_some_and(|latest| now_ms < latest) {
        return Err(Error::ClockRegressed);
    }
    // Validate the original query (including its limit), and ALL original
    // records, using the public scorer before filtering or cloning any inputs.
    recall_selection::select_recall(records, perception, now_ms)?;
    let mut query = perception.clone();
    let eligible: Vec<_> = records
        .iter()
        .filter(|r| {
            state
                .accepted
                .get(&r.id)
                .is_none_or(|last| now_ms - last >= state.cooldown_ms)
        })
        .cloned()
        .collect();
    query.limit = 1;
    let Some(hit) = recall_selection::select_recall(&eligible, &query, now_ms)?.pop() else {
        return Ok(None);
    };
    if !state.accepted.contains_key(&hit.id) && state.len() == state.capacity {
        return Err(Error::Capacity);
    }
    Ok(Some(Preview {
        hit,
        now_ms,
        baseline: state.clone(),
    }))
}
