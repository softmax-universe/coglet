//! Signed head over the intercept audit hash chain (host-supplied signer).
use coglet_runtime::intercept::*;
use coglet_runtime::intercept_chain::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

struct FakeClock(AtomicU64);
impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Refuser;
impl Interceptor for Refuser {
    fn name(&self) -> &str {
        "refuser"
    }
    fn applies(&self, _: Boundary) -> bool {
        true
    }
    fn check(&self, _: &Call, _: &Deadline) -> Result<Verdict, String> {
        Ok(Verdict::Deny("nope".into()))
    }
    fn observable(&self) -> bool {
        true
    }
}

/// Deterministic fake keyed-HMAC-style signer: sha256(key || msg || key).
struct FakeKey(&'static [u8]);
impl FakeKey {
    fn mac(&self, message: &[u8]) -> Vec<u8> {
        let mut h = Sha256::new();
        h.update(self.0);
        h.update(message);
        h.update(self.0);
        h.finalize().to_vec()
    }
}
impl HeadSigner for FakeKey {
    fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.mac(message)
    }
}
impl HeadVerifier for FakeKey {
    fn verify(&self, message: &[u8], signature: &[u8]) -> bool {
        self.mac(message) == signature
    }
}

fn chain_of(n: usize) -> ChainedTrace<MemoryTrace> {
    let mut p = Pipeline::with_parts(
        ChainedTrace::new(MemoryTrace::new(64)),
        Arc::new(FakeClock(AtomicU64::new(0))),
        50,
    );
    p.push(Refuser).unwrap();
    for i in 0..n {
        let call = Call::llm_complete("c1", "m", 5 + i as u64, &json!({"p": i}));
        assert!(!p.evaluate(&call).is_allow());
    }
    let mut chain = ChainedTrace::new(MemoryTrace::new(64));
    for (r, _) in p.sink().entries() {
        chain.record(r.clone()).unwrap();
    }
    chain
}

fn raw_head(chain: &ChainedTrace<MemoryTrace>) -> [u8; 32] {
    hex::decode(chain.head()).unwrap().try_into().unwrap()
}

const KEY: FakeKey = FakeKey(b"host-held-key");

#[test]
fn good_chain_verifies_with_signed_head() {
    let chain = chain_of(3);
    assert!(chain.entries().len() >= 3);
    let signed = sign_chain_head(&chain, &KEY);
    assert_eq!(signed.chain_len, chain.entries().len() as u64);
    assert_eq!(signed.head, raw_head(&chain));
    assert_eq!(verify_signed_chain(chain.entries(), &signed, &KEY), Ok(()));
    // sign_head with explicit parts agrees with sign_chain_head.
    let again = sign_head(signed.chain_len, signed.head, &KEY);
    assert_eq!(again, signed);

    // Empty chain signs and verifies against genesis.
    let empty = ChainedTrace::new(MemoryTrace::new(1));
    let s = sign_chain_head(&empty, &KEY);
    assert_eq!(s.chain_len, 0);
    assert_eq!(s.head, [0u8; 32]);
    assert_eq!(verify_signed_chain(&[], &s, &KEY), Ok(()));
}

#[test]
fn truncation_after_signing_is_rejected() {
    let chain = chain_of(3);
    let signed = sign_chain_head(&chain, &KEY);
    let n = chain.entries().len();
    let truncated = &chain.entries()[..n - 1];
    // The truncated chain is internally valid, but no longer the signed one.
    assert_eq!(verify_chain(truncated), Ok(()));
    assert!(verify_signed_chain(truncated, &signed, &KEY).is_err());
    assert!(verify_signed_chain(&[], &signed, &KEY).is_err());
    // Prefix verification also refuses a chain shorter than the signed length.
    assert!(verify_signed_prefix(truncated, &signed, &KEY).is_err());
}

#[test]
fn altered_record_is_rejected() {
    let chain = chain_of(3);
    let signed = sign_chain_head(&chain, &KEY);
    let mut altered = chain.entries().to_vec();
    altered[1].0.units += 1;
    assert_eq!(
        verify_signed_chain(&altered, &signed, &KEY),
        Err(ChainError { index: 1 })
    );
    assert!(verify_signed_prefix(&altered, &signed, &KEY).is_err());
}

#[test]
fn rewritten_chain_with_recomputed_hashes_is_rejected() {
    // An attacker who recomputes every hash still cannot match the signed head.
    let chain = chain_of(3);
    let signed = sign_chain_head(&chain, &KEY);
    let mut forged = ChainedTrace::new(MemoryTrace::new(64));
    for (i, (r, _)) in chain.entries().iter().enumerate() {
        let mut r = r.clone();
        if i == 1 {
            r.units += 1;
        }
        forged.record(r).unwrap();
    }
    assert_eq!(verify_chain(forged.entries()), Ok(()));
    assert_eq!(forged.entries().len(), chain.entries().len());
    assert!(verify_signed_chain(forged.entries(), &signed, &KEY).is_err());
    assert!(verify_signed_prefix(forged.entries(), &signed, &KEY).is_err());
}

#[test]
fn altered_head_is_rejected() {
    let chain = chain_of(2);
    let signed = sign_chain_head(&chain, &KEY);
    let mut bad = signed.clone();
    bad.head[0] ^= 1;
    assert!(verify_signed_chain(chain.entries(), &bad, &KEY).is_err());
    assert!(verify_signed_prefix(chain.entries(), &bad, &KEY).is_err());
}

#[test]
fn bad_signature_is_rejected() {
    let chain = chain_of(2);
    let signed = sign_chain_head(&chain, &KEY);

    let mut flipped = signed.clone();
    flipped.signature[0] ^= 1;
    assert!(verify_signed_chain(chain.entries(), &flipped, &KEY).is_err());

    let mut empty_sig = signed.clone();
    empty_sig.signature.clear();
    assert!(verify_signed_chain(chain.entries(), &empty_sig, &KEY).is_err());

    // Signed by a different key.
    let other = sign_chain_head(&chain, &FakeKey(b"other-key"));
    assert!(verify_signed_chain(chain.entries(), &other, &KEY).is_err());
    assert!(verify_signed_prefix(chain.entries(), &other, &KEY).is_err());
}

#[test]
fn signature_for_a_different_chain_length_is_rejected() {
    let chain = chain_of(3);
    let signed = sign_chain_head(&chain, &KEY);
    // Claiming a different length with the same head and signature fails the
    // signature check because the length is part of the preimage.
    let mut lied = signed.clone();
    lied.chain_len += 1;
    assert!(verify_signed_chain(chain.entries(), &lied, &KEY).is_err());
    let mut lied = signed.clone();
    lied.chain_len -= 1;
    assert!(verify_signed_chain(chain.entries(), &lied, &KEY).is_err());
}

#[test]
fn replay_of_older_signed_head_against_longer_chain_fails_unless_prefix() {
    let long = chain_of(4);
    let k = 2;
    // Honest older head: the first k records of the same chain, signed then.
    let mut older = ChainedTrace::new(MemoryTrace::new(64));
    for (r, _) in &long.entries()[..k] {
        older.record(r.clone()).unwrap();
    }
    let old_signed = sign_chain_head(&older, &KEY);
    assert_eq!(old_signed.chain_len, k as u64);

    // Exact verification refuses the replay against the longer chain.
    assert!(long.entries().len() > k);
    assert!(verify_signed_chain(long.entries(), &old_signed, &KEY).is_err());
    // Explicit prefix verification accepts it.
    assert_eq!(
        verify_signed_prefix(long.entries(), &old_signed, &KEY),
        Ok(())
    );
    // Prefix verification at full length equals exact verification.
    let full = sign_chain_head(&long, &KEY);
    assert_eq!(verify_signed_prefix(long.entries(), &full, &KEY), Ok(()));
    // Prefix of a different history is rejected.
    let other = chain_of(1);
    assert!(verify_signed_prefix(other.entries(), &old_signed, &KEY).is_err());
}

#[test]
fn prefix_verification_still_detects_tampering_in_the_extension() {
    let long = chain_of(4);
    let mut older = ChainedTrace::new(MemoryTrace::new(64));
    for (r, _) in &long.entries()[..2] {
        older.record(r.clone()).unwrap();
    }
    let old_signed = sign_chain_head(&older, &KEY);
    let mut tampered = long.entries().to_vec();
    let last = tampered.len() - 1;
    tampered[last].0.units += 1;
    assert!(verify_signed_prefix(&tampered, &old_signed, &KEY).is_err());
}

#[test]
fn domain_separation_a_signature_over_a_bare_head_fails() {
    let chain = chain_of(2);
    let head = raw_head(&chain);
    let len = chain.entries().len() as u64;

    // Signature over just the head (no domain tag / length).
    let bare = SignedHead {
        chain_len: len,
        head,
        signature: KEY.sign(&head),
    };
    assert!(verify_signed_chain(chain.entries(), &bare, &KEY).is_err());
    assert!(verify_signed_prefix(chain.entries(), &bare, &KEY).is_err());

    // Signature over the length-less tagged form also fails.
    let mut no_len = HEAD_DOMAIN.to_vec();
    no_len.extend_from_slice(&head);
    let partial = SignedHead {
        chain_len: len,
        head,
        signature: KEY.sign(&no_len),
    };
    assert!(verify_signed_chain(chain.entries(), &partial, &KEY).is_err());

    // The exact documented preimage does verify.
    let mut exact = b"coglet.intercept.chain-head.v1".to_vec();
    exact.extend_from_slice(&len.to_be_bytes());
    exact.extend_from_slice(&head);
    assert_eq!(exact, head_preimage(len, &head));
    let good = SignedHead {
        chain_len: len,
        head,
        signature: KEY.sign(&exact),
    };
    assert_eq!(verify_signed_chain(chain.entries(), &good, &KEY), Ok(()));
}
