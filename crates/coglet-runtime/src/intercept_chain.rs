//! Tamper-evident hash chain over the intercept audit trail.
//!
//! [`ChainedTrace`] wraps any [`TraceSink`] and links each [`TraceRecord`] to
//! its predecessor: `record_hash = sha256(prev_hash || canonical_json(record))`,
//! where the genesis `prev_hash` is 32 zero bytes. The hash lives in the
//! wrapper; [`TraceRecord`]'s serialized shape and the [`Pipeline`] and
//! [`MemoryTrace`] behaviour are unchanged.
//!
//! This is *tamper-evident, not authenticated*: anyone who can rewrite the
//! whole trail can also recompute every hash. There are no keys or signatures
//! here; signing the head hash stays an open item. Verification detects a
//! modified, dropped, reordered or truncated-middle record, but a trail
//! truncated at its tail is only detectable against an externally retained
//! head hash.
//!
//! Fail closed: an inner sink error propagates unchanged and the chain head
//! does not advance, so the pipeline still denies on an unrecordable audit.
//!
//! [`Pipeline`]: crate::intercept::Pipeline
//! [`MemoryTrace`]: crate::intercept::MemoryTrace
use crate::intercept::{TraceRecord, TraceSink};
use sha2::{Digest, Sha256};

/// Hex length of a SHA-256 digest.
const HASH_HEX_LEN: usize = 64;

/// Hex encoding of the genesis `prev_hash` (32 zero bytes).
pub fn genesis_hash() -> String {
    hex::encode([0u8; 32])
}

/// `sha256(prev_hash || canonical serde_json of record)`, hex encoded.
///
/// `prev` is the previous record's hash as hex (decoded to its 32 raw bytes
/// before hashing). serde_json's default map is ordered and `TraceRecord`
/// fields serialize in declaration order, so the encoding is deterministic.
pub fn record_hash(prev: &str, record: &TraceRecord) -> String {
    let mut hasher = Sha256::new();
    match hex::decode(prev) {
        Ok(bytes) if bytes.len() == 32 => hasher.update(&bytes),
        // Malformed link: still hash something distinct so verification fails
        // against any honestly computed chain.
        _ => hasher.update(prev.as_bytes()),
    }
    hasher.update(serde_json::to_vec(record).unwrap_or_default());
    let out = hex::encode(hasher.finalize());
    debug_assert_eq!(out.len(), HASH_HEX_LEN);
    out
}

/// First record at which a chain fails to verify.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChainError {
    pub index: usize,
}

impl std::fmt::Display for ChainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "audit chain broken at record {}", self.index)
    }
}
impl std::error::Error for ChainError {}

/// Recompute the chain from genesis and compare with the stored hashes.
///
/// Returns the first index whose stored hash does not match: a modified record
/// fails at itself, a dropped or reordered record fails at the first position
/// whose predecessor changed.
pub fn verify_chain(entries: &[(TraceRecord, String)]) -> Result<(), ChainError> {
    let mut prev = genesis_hash();
    for (index, (record, stored)) in entries.iter().enumerate() {
        let expected = record_hash(&prev, record);
        if *stored != expected {
            return Err(ChainError { index });
        }
        prev = expected;
    }
    Ok(())
}

/// A [`TraceSink`] that hash-chains every record accepted by `inner`.
pub struct ChainedTrace<S: TraceSink> {
    inner: S,
    head: String,
    entries: Vec<(TraceRecord, String)>,
}

impl<S: TraceSink> ChainedTrace<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            head: genesis_hash(),
            entries: Vec::new(),
        }
    }

    /// Hash of the most recent accepted record (genesis hash when empty).
    pub fn head(&self) -> &str {
        &self.head
    }

    /// Accepted records with their chain hashes, oldest first.
    pub fn entries(&self) -> &[(TraceRecord, String)] {
        &self.entries
    }

    pub fn inner(&self) -> &S {
        &self.inner
    }

    /// Verify the retained entries and that they end at [`Self::head`].
    pub fn verify(&self) -> Result<(), ChainError> {
        verify_chain(&self.entries)?;
        let tail = self
            .entries
            .last()
            .map_or_else(genesis_hash, |(_, h)| h.clone());
        if tail == self.head {
            Ok(())
        } else {
            Err(ChainError {
                index: self.entries.len(),
            })
        }
    }
}

impl<S: TraceSink> TraceSink for ChainedTrace<S> {
    fn record(&mut self, record: TraceRecord) -> Result<(), String> {
        let hash = record_hash(&self.head, &record);
        self.inner.record(record.clone())?;
        self.head = hash.clone();
        self.entries.push((record, hash));
        Ok(())
    }
}
