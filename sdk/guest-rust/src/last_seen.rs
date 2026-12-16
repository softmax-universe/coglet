//! Deterministic bookkeeping over caller-owned, already-authorized observations.
//!
//! Reader labels are not authentication. This utility discovers no readers,
//! groups, entities or missing observations, stores nothing outside this value,
//! and never renders or injects prompts. Supply recorded event sequences, not a
//! wall clock. Dropping this value intentionally drops its history.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Inclusive UTF-8 byte bound for nonempty, Unicode-control-free IDs.
pub const MAX_ID_BYTES: usize = 128;
/// Inclusive UTF-8 byte bound for state text (including empty/control text).
pub const MAX_STATE_BYTES: usize = 2048;
/// Inclusive retained pair bound, shared across readers (no automatic eviction).
pub const MAX_LAST_SEEN: usize = 4096;
/// Inclusive atomic batch input/output count bound.
pub const MAX_BATCH: usize = 256;
/// Inclusive batch diff text bound: sum of reader, thing, was and present now bytes.
pub const MAX_OUTPUT_BYTES: usize = MAX_BATCH * (2 * MAX_ID_BYTES + 2 * MAX_STATE_BYTES);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diff {
    pub thing: String,
    pub was: String,
    pub now: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastSeenRow {
    pub reader: String,
    pub thing: String,
    pub state: String,
    pub sequence: u64,
}

/// A batch change retains its exact reader label even when other inputs are silent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReaderDiff {
    pub reader: String,
    pub diff: Diff,
}

/// One explicit observation. Absence is explicit, never inferred from omission.
#[derive(Clone, Copy, Debug)]
pub struct Observation<'a> {
    pub reader: &'a str,
    pub thing: &'a str,
    pub now: Option<&'a str>,
    pub sequence: u64,
}

/// Optional tighter output bounds for a batch; zero permits only silent results.
#[derive(Clone, Copy, Debug)]
pub struct OutputLimits {
    pub diffs: usize,
    pub text_bytes: usize,
}

impl Default for OutputLimits {
    fn default() -> Self {
        Self {
            diffs: MAX_BATCH,
            text_bytes: MAX_OUTPUT_BYTES,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidReader,
    InvalidThing,
    StateTooLarge,
    Capacity,
    StaleSequence,
    BatchTooLarge,
    DuplicateId,
    OutputTooLarge,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidReader => "last seen: invalid reader ID",
            Self::InvalidThing => "last seen: invalid thing ID",
            Self::StateTooLarge => "last seen: state byte limit exceeded",
            Self::Capacity => "last seen: row capacity exceeded",
            Self::StaleSequence => "last seen: stale sequence",
            Self::BatchTooLarge => "last seen: batch limit exceeded",
            Self::DuplicateId => "last seen: duplicate reader/entity pair",
            Self::OutputTooLarge => "last seen: output limit exceeded",
        })
    }
}
impl std::error::Error for Error {}

/// Caller-owned finite history. Exact UTF-8 identities are never normalized.
///
/// First presence (also reappearance) silently establishes a baseline. A change
/// returns one detached diff; disappearance returns one diff and frees the row.
/// Every accepted observation, including unchanged/unknown-absent, consumes its
/// sequence. The first may be any u64, then sequences strictly increase across
/// ALL readers, even after removal. At u64::MAX no further input is accepted.
/// There is no arithmetic clock increment and no wrapping or tombstone growth.
///
/// Retained text is bounded by MAX_LAST_SEEN * (2*MAX_ID_BYTES+MAX_STATE_BYTES),
/// plus finite map overhead and one sequence. Snapshot and diff text is detached.
/// All Result refusals preserve the entire table and sequence.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LastSeenTable {
    entries: BTreeMap<(String, String), (String, u64)>,
    last: Option<u64>,
}

impl LastSeenTable {
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn sequence(&self) -> Option<u64> {
        self.last
    }

    /// Detached rows in exact (reader, thing) UTF-8 byte order.
    pub fn snapshot(&self) -> Vec<LastSeenRow> {
        self.entries
            .iter()
            .map(|((reader, thing), (state, sequence))| LastSeenRow {
                reader: reader.clone(),
                thing: thing.clone(),
                state: state.clone(),
                sequence: *sequence,
            })
            .collect()
    }

    /// Surface Rust compatible single-observation semantics and error precedence.
    /// Output is at most one diff with MAX_ID_BYTES+2*MAX_STATE_BYTES text bytes.
    pub fn look(
        &mut self,
        reader: &str,
        thing: &str,
        now: Option<&str>,
        sequence: u64,
    ) -> Result<Option<Diff>, Error> {
        if !id_ok(reader) {
            return Err(Error::InvalidReader);
        }
        if !id_ok(thing) {
            return Err(Error::InvalidThing);
        }
        if now.is_some_and(|s| s.len() > MAX_STATE_BYTES) {
            return Err(Error::StateTooLarge);
        }
        if self.last.is_some_and(|s| sequence <= s) {
            return Err(Error::StaleSequence);
        }
        let key = (reader.to_string(), thing.to_string());
        let old = self.entries.get(&key);
        if old.is_none() && now.is_some() && self.len() == MAX_LAST_SEEN {
            return Err(Error::Capacity);
        }
        let result = match old {
            Some((was, _)) if Some(was.as_str()) != now => Some(Diff {
                thing: thing.to_string(),
                was: was.clone(),
                now: now.map(String::from),
            }),
            _ => None,
        };
        match now {
            None => {
                self.entries.remove(&key);
            }
            Some(s) => {
                self.entries.insert(key, (s.to_string(), sequence));
            }
        }
        self.last = Some(sequence);
        Ok(result)
    }

    /// Atomically apply a recorded stream in input order. Each pair may occur
    /// only once per batch; repeated entity IDs for DIFFERENT readers are valid.
    /// Each observation carries its own globally increasing sequence, as in look.
    /// Limits exceeding hard maxima are refused, never treated as unbounded.
    /// Empty batches do not consume a sequence. Output order follows input order;
    /// each result retains its emitting reader label.
    /// Use separate batches or look when a single pair changes repeatedly.
    /// Staging clones bounded state; nothing commits until all checks pass.
    pub fn observe_batch(
        &mut self,
        observations: &[Observation<'_>],
        limits: OutputLimits,
    ) -> Result<Vec<ReaderDiff>, Error> {
        if observations.len() > MAX_BATCH {
            return Err(Error::BatchTooLarge);
        }
        if limits.diffs > MAX_BATCH || limits.text_bytes > MAX_OUTPUT_BYTES {
            return Err(Error::OutputTooLarge);
        }
        let mut keys = BTreeSet::new();
        for o in observations {
            if !keys.insert((o.reader, o.thing)) {
                return Err(Error::DuplicateId);
            }
        }
        let mut candidate = self.clone();
        let mut output = Vec::new();
        let mut bytes = 0usize;
        for o in observations {
            if let Some(diff) = candidate.look(o.reader, o.thing, o.now, o.sequence)? {
                bytes = bytes
                    .checked_add(o.reader.len())
                    .and_then(|n| n.checked_add(diff.thing.len()))
                    .and_then(|n| n.checked_add(diff.was.len()))
                    .and_then(|n| n.checked_add(diff.now.as_ref().map_or(0, String::len)))
                    .ok_or(Error::OutputTooLarge)?;
                if output.len() >= limits.diffs || bytes > limits.text_bytes {
                    return Err(Error::OutputTooLarge);
                }
                output.push(ReaderDiff {
                    reader: o.reader.to_string(),
                    diff,
                });
            }
        }
        *self = candidate;
        Ok(output)
    }
}

fn id_ok(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_ID_BYTES && !value.chars().any(char::is_control)
}
