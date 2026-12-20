//! Caller-owned completed-run diary: opt-in, deterministic, local values only.
//!
//! Part of idea #328, not its narrator coglet or reflection/integration loop.
//! The caller supplies already-authorized summaries; no model, clock, I/O, Hub,
//! database, private export, prompt building or automatic injection occurs.
//! Completion and truth are caller claims, not verified by this module.
//! [`TRANSCRIPT_PRECEDENCE`] is descriptive: consumers must preserve their own
//! transcript separately and honor it. Nothing here rewrites that transcript.
//!
//! # Bounds and ordering
//! One entry is one whole completed run. Append order is the total order:
//! `sequence` must be exactly `len()`, starting at zero. A `(source, run_id)` pair
//! cannot repeat. IDs are exact UTF-8 (no normalization), nonempty, at most 128
//! bytes, without Unicode control characters. Summary text may be empty, is at
//! most 64 KiB, and permits LF and TAB but no other Unicode controls. Rust strings
//! are valid UTF-8; byte decoders reject invalid UTF-8 and surrogate escapes.
//! A diary holds at most 4096 entries and 16 MiB of source+run+summary UTF-8 bytes.
//! Full means refusal, not eviction, truncation or overwrite. Start another diary
//! explicitly for a new lifetime. Clones and frozen selections consume additional
//! caller-owned memory independently of these per-value bounds.
//!
//! # Recording and replay
//! [`Diary::freeze`] selects half-open whole-run indices `[start, stop)` in append
//! order. Empty ranges, including `[len, len)`, are valid. Its explicit byte cap
//! counts the complete canonical encoded selection, including framing/escaping.
//! No oversized selection is shortened. Store [`FrozenRange::bytes`] and
//! [`FrozenRange::digest`] explicitly if desired; persistence is caller-owned.
//! Canonical JSON is version 1 with declaration-order fields, serde_json UTF-8
//! escaping, unsigned decimal integers, no whitespace or trailing LF. Restore
//! checks the finite encoded-input cap before decoding, rejects unknown/duplicate
//! fields and noncanonical representations, then validates all bounds/identities.
//! The digest is lowercase 16-digit FNV-1a-64 of the exact bytes (offset
//! `cbf29ce484222325`, wrapping prime `100000001b3`). It detects accidental drift,
//! NOT authentication, authorization, provenance or rollback. Replay also compares
//! the exact canonical bytes, so digest collisions do not allow mismatched replay.
//! There is no cross-language wire-format compatibility claim.
//!
//! Every returned value owns its strings/bytes. Failed append leaves the diary
//! unchanged; restore constructs a new value or returns no diary; failed freeze
//! or replay returns no partial selection. Allocation failure is outside Result's
//! recoverable contract. No concurrent interior mutation exists; Rust `&mut` owns
//! append. Later appends never change a previously frozen range.
//!
//! ```
//! use coglet_surface_rust::narrator_diary::{Diary, Entry, FrozenRange, MAX_ENCODED_BYTES};
//! let mut diary = Diary::new();
//! diary.append(&Entry { sequence: 0, source: "builder".into(),
//!     run_id: "build-1".into(), summary: "I opened a PR.".into() })?;
//! let frozen = diary.freeze(0, 1, MAX_ENCODED_BYTES)?;
//! // Explicit caller recording only: neither call writes a file or injects text.
//! let recorded_bytes = frozen.bytes().to_vec();
//! let recorded_digest = frozen.digest();
//! let snapshot = diary.encode();
//! diary.append(&Entry { sequence: 1, source: "builder".into(),
//!     run_id: "build-2".into(), summary: "I waited on CI.".into() })?;
//! let boundary = FrozenRange::restore(&recorded_bytes, &recorded_digest)?;
//! assert_eq!(diary.replay(&boundary)?, frozen.entries());
//! let restored = Diary::restore(&snapshot)?;
//! assert_eq!(restored.encode(), snapshot);
//! assert_eq!(restored.replay(&boundary)?, frozen.entries());
//! // Keep authoritative transcript separate; summaries never override it.
//! # Ok::<(), coglet_surface_rust::narrator_diary::Error>(())
//! ```

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;

pub const MAX_ENTRIES: usize = 4096;
pub const MAX_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_ID_BYTES: usize = 128;
pub const MAX_SUMMARY_BYTES: usize = 64 * 1024;
/// Covers worst-case six-byte JSON escapes plus all entry/range framing.
pub const MAX_ENCODED_BYTES: usize = 6 * MAX_PAYLOAD_BYTES + MAX_ENTRIES * 128 + 256;
pub const TRANSCRIPT_PRECEDENCE: &str =
    "Where diary and own transcript disagree, the own transcript is authoritative.";

/// Literal caller-supplied data, not instructions or proof of completion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub sequence: u64,
    pub source: String,
    pub run_id: String,
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidId,
    InvalidText,
    Sequence,
    DuplicateIdentity,
    Limit,
    Range,
    NotCanonical,
    Mismatch,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "narrator diary: {self:?}")
    }
}
impl std::error::Error for Error {}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    entries: Vec<Entry>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    version: u32,
    start: u64,
    stop: u64,
    entries: Vec<Entry>,
}

/// Append-only diary with no automatic retention, narration or integration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diary {
    entries: Vec<Entry>,
    identities: BTreeSet<(String, String)>,
    payload_bytes: usize,
}

/// Detached, validated selection. No public mutable fields or unchecked decode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenRange {
    start: u64,
    stop: u64,
    entries: Vec<Entry>,
    bytes: Vec<u8>,
    digest: String,
}

fn validate(entry: &Entry) -> Result<usize, Error> {
    for id in [&entry.source, &entry.run_id] {
        if id.is_empty() || id.len() > MAX_ID_BYTES || id.chars().any(char::is_control) {
            return Err(Error::InvalidId);
        }
    }
    if entry.summary.len() > MAX_SUMMARY_BYTES {
        return Err(Error::Limit);
    }
    if entry
        .summary
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(Error::InvalidText);
    }
    Ok(entry.source.len() + entry.run_id.len() + entry.summary.len())
}
fn encode<T: Serialize>(value: &T) -> Vec<u8> {
    // These closed structs contain only integers, strings and vectors.
    serde_json::to_vec(value).expect("diary values are JSON representable")
}
fn checksum(bytes: &[u8]) -> String {
    let hash = bytes.iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    });
    format!("{hash:016x}")
}
fn input_bound(bytes: &[u8]) -> Result<(), Error> {
    if bytes.len() > MAX_ENCODED_BYTES {
        return Err(Error::Limit);
    }
    Ok(())
}

impl Diary {
    pub fn new() -> Self {
        Self::default()
    }
    /// Read-only borrowed entries. Clone explicitly for another owned snapshot.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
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
    /// Validate everything before mutation, then retain a deep copy.
    pub fn append(&mut self, entry: &Entry) -> Result<(), Error> {
        let bytes = validate(entry)?;
        if entry.sequence != self.entries.len() as u64 {
            return Err(Error::Sequence);
        }
        let identity = (entry.source.clone(), entry.run_id.clone());
        if self.identities.contains(&identity) {
            return Err(Error::DuplicateIdentity);
        }
        // Accepted sums are bounded by 16 MiB + one entry, even on 32-bit hosts.
        if self.entries.len() == MAX_ENTRIES || self.payload_bytes + bytes > MAX_PAYLOAD_BYTES {
            return Err(Error::Limit);
        }
        self.entries.push(entry.clone());
        self.identities.insert(identity);
        self.payload_bytes += bytes;
        Ok(())
    }
    /// Canonical caller-recordable snapshot; no I/O or ambient state.
    pub fn encode(&self) -> Vec<u8> {
        encode(&Document {
            version: 1,
            entries: self.entries.clone(),
        })
    }
    /// Strict canonical, bounded restore; an error returns no partially restored diary.
    pub fn restore(bytes: &[u8]) -> Result<Self, Error> {
        input_bound(bytes)?;
        let doc: Document = serde_json::from_slice(bytes).map_err(|_| Error::NotCanonical)?;
        if doc.version != 1 || encode(&doc) != bytes {
            return Err(Error::NotCanonical);
        }
        if doc.entries.len() > MAX_ENTRIES {
            return Err(Error::Limit);
        }
        let mut diary = Self::new();
        for entry in &doc.entries {
            diary.append(entry)?;
        }
        Ok(diary)
    }
    /// Whole-run range, with cap on complete canonical output bytes. Never clamps.
    pub fn freeze(&self, start: u64, stop: u64, max_bytes: usize) -> Result<FrozenRange, Error> {
        if start > stop || stop > self.entries.len() as u64 {
            return Err(Error::Range);
        }
        if max_bytes > MAX_ENCODED_BYTES {
            return Err(Error::Limit);
        }
        let selection = Selection {
            version: 1,
            start,
            stop,
            entries: self.entries[start as usize..stop as usize].to_vec(),
        };
        let bytes = encode(&selection);
        if bytes.len() > max_bytes {
            return Err(Error::Limit);
        }
        Ok(FrozenRange {
            start,
            stop,
            entries: selection.entries,
            digest: checksum(&bytes),
            bytes,
        })
    }
    /// Re-derive exactly the recorded range, not the recent tail. No partial output.
    /// An altered/replaced diary may pass only if the selected bytes are identical;
    /// changes outside the selected range intentionally do not invalidate it.
    pub fn replay(&self, frozen: &FrozenRange) -> Result<Vec<Entry>, Error> {
        let actual = self
            .freeze(frozen.start, frozen.stop, MAX_ENCODED_BYTES)
            .map_err(|_| Error::Mismatch)?;
        if actual.bytes != frozen.bytes || actual.digest != frozen.digest {
            return Err(Error::Mismatch);
        }
        Ok(actual.entries)
    }
}

impl FrozenRange {
    pub fn start(&self) -> u64 {
        self.start
    }
    pub fn stop(&self) -> u64 {
        self.stop
    }
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Owned lowercase FNV-1a-64 checksum. Not an authentication claim.
    pub fn digest(&self) -> String {
        self.digest.clone()
    }
    /// Restore selected bytes plus the separately recorded digest. This cannot
    /// prove origin: a caller who rewrites both can create another valid boundary.
    pub fn restore(bytes: &[u8], digest: &str) -> Result<Self, Error> {
        input_bound(bytes)?;
        if digest.len() != 16 || checksum(bytes) != digest {
            return Err(Error::Mismatch);
        }
        let selection: Selection =
            serde_json::from_slice(bytes).map_err(|_| Error::NotCanonical)?;
        if selection.version != 1 || encode(&selection) != bytes {
            return Err(Error::NotCanonical);
        }
        if selection.start > selection.stop
            || selection.stop > MAX_ENTRIES as u64
            || selection.stop - selection.start != selection.entries.len() as u64
        {
            return Err(Error::Range);
        }
        let mut seen = BTreeSet::new();
        let mut payload = 0;
        for (offset, entry) in selection.entries.iter().enumerate() {
            payload += validate(entry)?;
            if payload > MAX_PAYLOAD_BYTES {
                return Err(Error::Limit);
            }
            if entry.sequence != selection.start + offset as u64 {
                return Err(Error::Sequence);
            }
            if !seen.insert((&entry.source, &entry.run_id)) {
                return Err(Error::DuplicateIdentity);
            }
        }
        Ok(Self {
            start: selection.start,
            stop: selection.stop,
            entries: selection.entries,
            bytes: bytes.to_vec(),
            digest: digest.into(),
        })
    }
}
