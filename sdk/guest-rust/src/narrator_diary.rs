//! Opt-in, caller-owned completed-run summaries and explicit frozen replay.
//!
//! No host, transcript, model, clock, storage, grants or automatic injection is
//! consulted. Supply only records you already own and may use. A summary is an
//! advisory caller claim, not verified execution. See [`TRANSCRIPT_PRECEDENCE`].
//!
//! This append-only diary never evicts or truncates. At capacity, deliberately
//! start another diary. All failures leave the diary unchanged. Returned entries,
//! bytes and frozen selections are owned snapshots. Callers own persistence and
//! the memory cost of retaining multiple snapshots. This is not a wire format.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::ops::Range;

/// Maximum completed runs per diary or frozen range.
pub const MAX_ENTRIES: usize = 4096;
/// UTF-8 bytes per source/run identifier (no normalization).
pub const MAX_ID_BYTES: usize = 128;
/// UTF-8 bytes per caller-supplied summary, including any newlines.
pub const MAX_SUMMARY_BYTES: usize = 64 * 1024;
/// Total UTF-8 source + run + summary bytes per diary or range.
pub const MAX_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
/// Conservative pre-decode cap: JSON escaping expands at most sixfold, plus
/// bounded framing for 4096 records. Applies to restore and frozen input bytes.
pub const MAX_INPUT_BYTES: usize = 6 * MAX_PAYLOAD_BYTES + 1024 * 1024;
/// Consumers must preserve this rule; the library neither reads a transcript nor
/// builds a prompt or enforces a downstream model's behavior.
pub const TRANSCRIPT_PRECEDENCE: &str = "Diary summaries are advisory. Where a diary summary and this agent's own transcript disagree about what this agent did, the transcript is authoritative.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("invalid identifier or summary text")]
    InvalidText,
    #[error("diary count, byte, or input limit exceeded")]
    Limit,
    #[error("source/run identity was already recorded")]
    Duplicate,
    #[error("sequence must be the next append index")]
    Sequence,
    #[error("range must be ordered and available in its entirety")]
    Range,
    #[error("invalid or noncanonical recorded bytes")]
    Encoding,
    #[error("frozen selection differs from this diary")]
    ReplayMismatch,
}

/// One whole completed run. `sequence` is the caller's zero-based total append
/// order, not a timestamp. `(source_id, run_id)` identifies a run; equal run IDs
/// from different sources are distinct. Empty summaries are allowed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompletedRun {
    pub source_id: String,
    pub run_id: String,
    pub sequence: u64,
    pub summary: String,
}

impl CompletedRun {
    fn validate(&self) -> Result<usize, Error> {
        for id in [&self.source_id, &self.run_id] {
            if id.is_empty() || id.chars().any(char::is_control) {
                return Err(Error::InvalidText);
            }
            if id.len() > MAX_ID_BYTES {
                return Err(Error::Limit);
            }
        }
        // Rust strings are valid UTF-8. Permit multiline summaries but no other
        // Unicode Cc controls. This is text validation, not instruction filtering.
        if self
            .summary
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err(Error::InvalidText);
        }
        if self.summary.len() > MAX_SUMMARY_BYTES {
            return Err(Error::Limit);
        }
        Ok(self.source_id.len() + self.run_id.len() + self.summary.len())
    }
}

/// A bounded append-only diary. Default starts empty at sequence zero.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NarratorDiary {
    entries: Vec<CompletedRun>,
    payload_bytes: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    entries: Vec<CompletedRun>,
}

impl NarratorDiary {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn payload_bytes(&self) -> usize {
        self.payload_bytes
    }

    /// Detached values, never mutable access to retained state.
    pub fn entries(&self) -> Vec<CompletedRun> {
        self.entries.clone()
    }

    /// Validate before copying or mutation. Refuses overflow, never evicts.
    pub fn append(&mut self, run: &CompletedRun) -> Result<(), Error> {
        let bytes = run.validate()?;
        if self.entries.len() == MAX_ENTRIES || self.payload_bytes + bytes > MAX_PAYLOAD_BYTES {
            return Err(Error::Limit);
        }
        if run.sequence != self.entries.len() as u64 {
            return Err(Error::Sequence);
        }
        if self
            .entries
            .iter()
            .any(|e| e.source_id == run.source_id && e.run_id == run.run_id)
        {
            return Err(Error::Duplicate);
        }
        self.entries.push(run.clone());
        self.payload_bytes += bytes;
        Ok(())
    }

    /// Select exactly `[start, end)` whole completed runs in append order.
    /// Both cursors must be in `0..=len`; empty ranges there are valid.
    /// `max_bytes` is a caller-selected cap on the complete canonical encoded
    /// selection (including framing), not just summary bytes. No partial result.
    pub fn freeze(&self, range: Range<u64>, max_bytes: usize) -> Result<FrozenRange, Error> {
        check_range(&range, self.entries.len() as u64)?;
        if max_bytes > MAX_INPUT_BYTES {
            return Err(Error::Limit);
        }
        let selected = FrozenRange {
            start: range.start,
            end: range.end,
            entries: self.entries[range.start as usize..range.end as usize].to_vec(),
        };
        if selected.to_bytes().len() > max_bytes {
            return Err(Error::Limit);
        }
        Ok(selected)
    }

    /// Replay only the frozen range, never reselect a recent/live tail. Later
    /// appends are harmless; missing or changed selected identity/text refuses.
    /// The returned value is detached. No partial output on mismatch.
    pub fn replay(&self, frozen: &FrozenRange) -> Result<FrozenRange, Error> {
        let current = self
            .freeze(frozen.start..frozen.end, MAX_INPUT_BYTES)
            .map_err(|_| Error::ReplayMismatch)?;
        if current != *frozen {
            return Err(Error::ReplayMismatch);
        }
        Ok(current)
    }

    /// Canonical UTF-8 JSON, no trailing LF; field order is declaration order.
    /// All integers are exact unsigned decimals. These are local recorded bytes,
    /// not a wire/ABI change or an authentication/provenance assertion.
    pub fn to_bytes(&self) -> Vec<u8> {
        encode(&Snapshot {
            entries: self.entries.clone(),
        })
    }

    /// Bounded canonical restore into a new value. Revalidates every append;
    /// caller should replace its existing diary only after success. Alternate
    /// field order/escaping, unknown/duplicate fields and whitespace refuse.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let snapshot: Snapshot = decode(bytes)?;
        if snapshot.entries.len() > MAX_ENTRIES {
            return Err(Error::Limit);
        }
        let mut diary = Self::new();
        for run in &snapshot.entries {
            diary.append(run)?;
        }
        if diary.to_bytes() != bytes {
            return Err(Error::Encoding);
        }
        Ok(diary)
    }
}

/// Owned, self-contained explicit input boundary. Private fields prevent
/// mutation after validation. Keep `to_bytes()` and `digest()` in caller records
/// if replay reproducibility is desired. Recomputing either is not authentication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrozenRange {
    start: u64,
    end: u64,
    entries: Vec<CompletedRun>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FrozenInput {
    start: u64,
    end: u64,
    entries: Vec<CompletedRun>,
}

impl FrozenRange {
    pub fn range(&self) -> Range<u64> {
        self.start..self.end
    }

    pub fn entries(&self) -> Vec<CompletedRun> {
        self.entries.clone()
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        encode(self)
    }

    /// SHA-256 of exactly `to_bytes()`, with no hidden inputs. This public
    /// unkeyed digest detects drift only, not origin, authorization or truth.
    pub fn digest(&self) -> [u8; 32] {
        Sha256::digest(self.to_bytes()).into()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let input: FrozenInput = decode(bytes)?;
        let selected = Self {
            start: input.start,
            end: input.end,
            entries: input.entries,
        };
        check_range(&(selected.start..selected.end), MAX_ENTRIES as u64)?;
        if selected.entries.len() != (selected.end - selected.start) as usize {
            return Err(Error::Range);
        }
        let mut seen = BTreeSet::new();
        let mut payload = 0;
        for (i, entry) in selected.entries.iter().enumerate() {
            payload += entry.validate()?;
            if payload > MAX_PAYLOAD_BYTES {
                return Err(Error::Limit);
            }
            if entry.sequence != selected.start + i as u64 {
                return Err(Error::Sequence);
            }
            if !seen.insert((&entry.source_id, &entry.run_id)) {
                return Err(Error::Duplicate);
            }
        }
        if selected.to_bytes() != bytes {
            return Err(Error::Encoding);
        }
        Ok(selected)
    }
}

fn check_range(range: &Range<u64>, end: u64) -> Result<(), Error> {
    if range.start > range.end || range.end > end {
        return Err(Error::Range);
    }
    Ok(())
}

fn encode(value: &impl Serialize) -> Vec<u8> {
    // Only structs, strings, vectors and u64s: serialization is infallible.
    serde_json::to_vec(value).expect("diary values serialize")
}

fn decode<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, Error> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(Error::Limit);
    }
    serde_json::from_slice(bytes).map_err(|_| Error::Encoding)
}
