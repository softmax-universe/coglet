//! Bounded, caller-owned per-reader last-seen observations.
//!
//! This is local bookkeeping, not knowledge inference, authorization, persistence,
//! or a protocol. Reader IDs are caller-supplied labels, not verified identities.
//! No wall clock, provider, normalization, or prose rendering is involved.
//!
//! ```
//! use coglet_surface_rust::last_seen::{LastSeenTable, Diff};
//!
//! let mut seen = LastSeenTable::default();
//! assert_eq!(seen.look("alice", "chest", Some("full"), 0)?, None);
//! assert_eq!(seen.look("bob", "chest", Some("empty"), 1)?, None);
//! assert_eq!(seen.look("alice", "chest", Some("empty"), 2)?,
//!     Some(Diff { thing: "chest".into(), was: "full".into(), now: Some("empty".into()) }));
//! assert!(seen.look("alice", "chest", None, 3)?.is_some());
//! assert_eq!(seen.look("alice", "chest", None, 4)?, None);
//! # Ok::<(), coglet_surface_rust::last_seen::Error>(())
//! ```

use std::collections::BTreeMap;
use std::fmt;

/// Inclusive UTF-8 byte limit for each nonempty, control-free reader/thing ID.
pub const MAX_ID_BYTES: usize = 128;
/// Inclusive UTF-8 byte limit for a present state; the empty state is valid.
pub const MAX_STATE_BYTES: usize = 2048;
/// Maximum retained (reader, thing) pairs across all readers.
pub const MAX_LAST_SEEN: usize = 4096;

/// One change from the reader's previous state. `None` means disappearance.
/// Values are detached from the table; modifying a diff cannot change history.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Diff {
    pub thing: String,
    pub was: String,
    pub now: Option<String>,
}

/// Maximum observations and emitted diffs in one batch.
pub const MAX_LAST_SEEN_BATCH: usize = 256;
/// Maximum sum of reader, thing, was and present now UTF-8 bytes in batch output.
/// This excludes struct overhead and any later formatting or escaping.
pub const MAX_LAST_SEEN_OUTPUT_BYTES: usize =
    MAX_LAST_SEEN_BATCH * (2 * MAX_ID_BYTES + 2 * MAX_STATE_BYTES);

/// One explicit observation. `None` is absent; `Some("")` is present and empty.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation<'a> {
    pub reader: &'a str,
    pub thing: &'a str,
    pub now: Option<&'a str>,
    pub sequence: u64,
}

/// A detached change labelled with the reader who observed it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReaderDiff {
    pub reader: String,
    pub diff: Diff,
}

/// Inclusive output bounds. Zero allows only silent results; values above the
/// hard maxima are invalid. The default uses the hard maxima.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OutputLimits {
    pub diffs: usize,
    pub text_bytes: usize,
}

impl Default for OutputLimits {
    fn default() -> Self {
        Self {
            diffs: MAX_LAST_SEEN_BATCH,
            text_bytes: MAX_LAST_SEEN_OUTPUT_BYTES,
        }
    }
}

/// Batch refusal; no rows, sequence or partial output are committed on error.
/// Kept separate from the single-observation error to preserve that API.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BatchError {
    BatchTooLarge,
    InvalidOutputLimits,
    DuplicatePair,
    Observation(Error),
    OutputLimit,
}

impl fmt::Display for BatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BatchTooLarge => f.write_str("last seen: batch limit exceeded"),
            Self::InvalidOutputLimits => f.write_str("last seen: invalid output limits"),
            Self::DuplicatePair => f.write_str("last seen: duplicate reader/thing pair"),
            Self::Observation(error) => error.fmt(f),
            Self::OutputLimit => f.write_str("last seen: output limit exceeded"),
        }
    }
}

impl std::error::Error for BatchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Observation(error) => Some(error),
            _ => None,
        }
    }
}

/// A retained present observation, containing only caller-supplied data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LastSeenRow {
    pub reader: String,
    pub thing: String,
    pub state: String,
    pub sequence: u64,
}

/// Refusal leaves both rows and the accepted sequence unchanged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidReader,
    InvalidThing,
    StateTooLarge,
    Capacity,
    /// The sequence must be strictly greater than the last accepted sequence.
    StaleSequence,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidReader => "last seen: invalid reader ID",
            Self::InvalidThing => "last seen: invalid thing ID",
            Self::StateTooLarge => "last seen: state byte limit exceeded",
            Self::Capacity => "last seen: row capacity exceeded",
            Self::StaleSequence => "last seen: stale sequence",
        })
    }
}

impl std::error::Error for Error {}

/// A finite table with one explicitly supplied logical sequence across all readers.
///
/// The first sequence may be any `u64`, including zero. Each successful call
/// (even unchanged or unknown-absent) consumes its sequence; subsequent calls must
/// strictly increase it. Equal/replayed sequences are refused, not re-emitted.
/// At `u64::MAX` no further observations can be accepted; no wrapping occurs.
/// Readers' states are isolated, but callers must order their observations in one
/// recorded stream. Rust's exclusive mutable borrow serializes table updates.
///
/// First presence establishes a silent baseline. Changes emit one diff and
/// replace the baseline. Explicit disappearance emits once and removes the row,
/// freeing capacity. Unknown absence is silent. Reappearance establishes a fresh
/// silent baseline, as in the memory SDK; missing inputs never imply absence.
/// The table-wide sequence fences stale input even after removal, so no unbounded
/// tombstones or per-reader clock map is needed. There is no eviction or reset API.
///
/// Bounds are inclusive: exactly the byte/row limits are accepted, exceeding them
/// is refused atomically. Rust strings are valid UTF-8; limits count bytes, not
/// characters. IDs are nonempty and contain no Unicode control characters.
/// No normalization occurs: distinct byte strings remain distinct keys.
/// This table retains at most `MAX_LAST_SEEN * (2 * MAX_ID_BYTES + MAX_STATE_BYTES)`
/// caller-text bytes, plus finite map/row overhead and one sequence. Clones and
/// returned snapshots/diffs are separate caller-owned allocations.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LastSeenTable {
    rows: BTreeMap<(String, String), (String, u64)>,
    sequence: Option<u64>,
}

impl LastSeenTable {
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Last successfully consumed sequence, or `None` before any observation.
    pub fn sequence(&self) -> Option<u64> {
        self.sequence
    }

    /// Detached rows in deterministic `(reader, thing)` byte-lexicographic order.
    pub fn snapshot(&self) -> Vec<LastSeenRow> {
        self.rows
            .iter()
            .map(|((reader, thing), (state, sequence))| LastSeenRow {
                reader: reader.clone(),
                thing: thing.clone(),
                state: state.clone(),
                sequence: *sequence,
            })
            .collect()
    }

    /// Atomically apply at most 256 explicit observations in input order.
    /// Each exact-byte `(reader, thing)` pair may occur only once per batch;
    /// different readers may observe the same thing. Only changes emit diffs,
    /// labelled with their reader, in input order. Omission never means absence.
    ///
    /// Uses `look`'s strictly increasing global sequence and row limits, including
    /// intermediate capacity checks. Every successful observation consumes its
    /// sequence, even when silent. An empty batch consumes nothing (but still
    /// validates output limits). `u64::MAX` is terminal, without wrapping.
    ///
    /// A bounded table copy is committed only after all input and output checks.
    /// Errors return no partial diffs and preserve rows and sequence. Output byte
    /// limits count reader + thing + was + present now bytes, not formatting.
    pub fn observe_batch(
        &mut self,
        observations: &[Observation<'_>],
        limits: OutputLimits,
    ) -> Result<Vec<ReaderDiff>, BatchError> {
        if observations.len() > MAX_LAST_SEEN_BATCH {
            return Err(BatchError::BatchTooLarge);
        }
        if limits.diffs > MAX_LAST_SEEN_BATCH || limits.text_bytes > MAX_LAST_SEEN_OUTPUT_BYTES {
            return Err(BatchError::InvalidOutputLimits);
        }
        if observations.is_empty() {
            return Ok(Vec::new());
        }
        // Borrow keys: even invalid oversized input is never copied here.
        let mut pairs = std::collections::BTreeSet::new();
        for observation in observations {
            if !pairs.insert((observation.reader, observation.thing)) {
                return Err(BatchError::DuplicatePair);
            }
        }
        let mut staged = self.clone();
        let mut output = Vec::new();
        let mut text_bytes = 0;
        for observation in observations {
            if let Some(diff) = staged
                .look(
                    observation.reader,
                    observation.thing,
                    observation.now,
                    observation.sequence,
                )
                .map_err(BatchError::Observation)?
            {
                // At most 256 diffs, each with validated IDs/states: this sum
                // cannot overflow usize, including on 32-bit targets.
                text_bytes += observation.reader.len()
                    + diff.thing.len()
                    + diff.was.len()
                    + diff.now.as_ref().map_or(0, String::len);
                if output.len() >= limits.diffs || text_bytes > limits.text_bytes {
                    return Err(BatchError::OutputLimit);
                }
                output.push(ReaderDiff {
                    reader: observation.reader.to_owned(),
                    diff,
                });
            }
        }
        *self = staged;
        Ok(output)
    }

    /// Record one explicit observation. All validation precedes any mutation.
    /// Returned diffs describe only this reader and thing; no other row is read
    /// to infer a state. A successful no-op still advances the logical sequence.
    pub fn look(
        &mut self,
        reader: &str,
        thing: &str,
        now: Option<&str>,
        sequence: u64,
    ) -> Result<Option<Diff>, Error> {
        if !valid_id(reader) {
            return Err(Error::InvalidReader);
        }
        if !valid_id(thing) {
            return Err(Error::InvalidThing);
        }
        if now.is_some_and(|state| state.len() > MAX_STATE_BYTES) {
            return Err(Error::StateTooLarge);
        }
        if self.sequence.is_some_and(|prior| sequence <= prior) {
            return Err(Error::StaleSequence);
        }
        let key = (reader.to_owned(), thing.to_owned());
        let prior = self.rows.get(&key);
        if prior.is_none() && now.is_some() && self.len() >= MAX_LAST_SEEN {
            return Err(Error::Capacity);
        }
        let diff = prior
            .filter(|row| Some(row.0.as_str()) != now)
            .map(|row| Diff {
                thing: thing.to_owned(),
                was: row.0.clone(),
                now: now.map(str::to_owned),
            });
        if let Some(state) = now {
            self.rows.insert(key, (state.to_owned(), sequence));
        } else {
            self.rows.remove(&key);
        }
        self.sequence = Some(sequence);
        Ok(diff)
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_BYTES && !id.chars().any(char::is_control)
}
