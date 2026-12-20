//! Tamper-evident hash chain over the intercept audit trail.
//!
//! [`ChainedTrace`] wraps any [`TraceSink`] and links each [`TraceRecord`] to
//! its predecessor: `record_hash = sha256(prev_hash || canonical_json(record))`,
//! where the genesis `prev_hash` is 32 zero bytes. The hash lives in the
//! wrapper; [`TraceRecord`]'s serialized shape and the [`Pipeline`] and
//! [`MemoryTrace`] behaviour are unchanged.
//!
//! The hash chain alone is *tamper-evident, not authenticated*: anyone who can
//! rewrite the whole trail can also recompute every hash. Verification detects
//! a modified, dropped, reordered or truncated-middle record, but a trail
//! truncated at its tail is only detectable against an externally retained
//! head hash.
//!
//! [`sign_head`] / [`verify_signed_chain`] authenticate the head through
//! host-supplied [`HeadSigner`] / [`HeadVerifier`] traits. The runtime holds no
//! key material and picks no algorithm; real key custody stays with the
//! host/broker. The signed message is `coglet.intercept.chain-head.v1 ||
//! chain_len_be64 || head`, so a signed head is bound to its chain length and
//! cannot be replayed against a longer chain unless the caller opts into
//! [`verify_signed_prefix`].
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

/// Domain-separation tag prefixed to every signed chain-head preimage.
pub const HEAD_DOMAIN: &[u8] = b"coglet.intercept.chain-head.v1";

/// Host-supplied signer for chain heads. The runtime holds no key material:
/// the host (or broker) owns the key and the algorithm.
pub trait HeadSigner {
    /// Sign `message` (the domain-separated preimage) and return the signature.
    fn sign(&self, message: &[u8]) -> Vec<u8>;
}

/// Host-supplied verifier counterpart to [`HeadSigner`].
pub trait HeadVerifier {
    /// `true` iff `signature` is valid for `message`.
    fn verify(&self, message: &[u8], signature: &[u8]) -> bool;
}

/// A chain head bound to the chain length it was signed at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedHead {
    /// Number of records in the chain when the head was signed.
    pub chain_len: u64,
    /// Raw 32-byte head hash.
    pub head: [u8; 32],
    /// Host-produced signature over [`head_preimage`].
    pub signature: Vec<u8>,
}

/// `coglet.intercept.chain-head.v1 || chain_len_be64 || head`.
pub fn head_preimage(chain_len: u64, head: &[u8; 32]) -> Vec<u8> {
    let mut m = Vec::with_capacity(HEAD_DOMAIN.len() + 8 + 32);
    m.extend_from_slice(HEAD_DOMAIN);
    m.extend_from_slice(&chain_len.to_be_bytes());
    m.extend_from_slice(head);
    m
}

/// Decode a hex chain hash into its raw 32 bytes (`None` if malformed).
fn head_bytes(hex_hash: &str) -> Option<[u8; 32]> {
    hex::decode(hex_hash).ok()?.try_into().ok()
}

/// Sign `head` as the head of a chain of `chain_len` records.
pub fn sign_head(chain_len: u64, head: [u8; 32], signer: &dyn HeadSigner) -> SignedHead {
    let signature = signer.sign(&head_preimage(chain_len, &head));
    SignedHead {
        chain_len,
        head,
        signature,
    }
}

/// Sign the current head of `chain`.
pub fn sign_chain_head<S: TraceSink>(
    chain: &ChainedTrace<S>,
    signer: &dyn HeadSigner,
) -> SignedHead {
    // `head` is always a valid 32-byte hex hash for a live ChainedTrace.
    let head = head_bytes(chain.head()).unwrap_or([0u8; 32]);
    sign_head(chain.entries().len() as u64, head, signer)
}

fn check_signature(signed: &SignedHead, verifier: &dyn HeadVerifier) -> bool {
    verifier.verify(
        &head_preimage(signed.chain_len, &signed.head),
        &signed.signature,
    )
}

/// Verify `records` hash-link from genesis and that they end exactly at the
/// signed head with exactly the signed length.
///
/// Rejects a bad signature, an altered record or head, truncation after
/// signing and an older signed head replayed against a longer chain. Use
/// [`verify_signed_prefix`] to accept a longer chain on purpose.
pub fn verify_signed_chain(
    records: &[(TraceRecord, String)],
    signed: &SignedHead,
    verifier: &dyn HeadVerifier,
) -> Result<(), ChainError> {
    if !check_signature(signed, verifier) {
        return Err(ChainError { index: 0 });
    }
    verify_chain(records)?;
    if records.len() as u64 != signed.chain_len {
        return Err(ChainError {
            index: records.len().min(signed.chain_len as usize),
        });
    }
    let tail = records.last().map_or_else(genesis_hash, |(_, h)| h.clone());
    if head_bytes(&tail) != Some(signed.head) {
        return Err(ChainError {
            index: records.len(),
        });
    }
    Ok(())
}

/// Like [`verify_signed_chain`], but `records` may extend past the signed
/// point: the first `signed.chain_len` records must end at the signed head and
/// the whole of `records` must still be a valid chain. Fails if `records` is
/// shorter than the signed length.
pub fn verify_signed_prefix(
    records: &[(TraceRecord, String)],
    signed: &SignedHead,
    verifier: &dyn HeadVerifier,
) -> Result<(), ChainError> {
    if !check_signature(signed, verifier) {
        return Err(ChainError { index: 0 });
    }
    verify_chain(records)?;
    let len = usize::try_from(signed.chain_len).map_err(|_| ChainError {
        index: records.len(),
    })?;
    if records.len() < len {
        return Err(ChainError {
            index: records.len(),
        });
    }
    let tail = if len == 0 {
        genesis_hash()
    } else {
        records[len - 1].1.clone()
    };
    if head_bytes(&tail) != Some(signed.head) {
        return Err(ChainError { index: len });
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
