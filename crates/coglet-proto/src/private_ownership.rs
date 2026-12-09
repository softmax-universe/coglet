//! ADR-0038 signed *local configuration artifacts* for a private-observation
//! ownership transfer. Pure data: no I/O, no authority, no wire method.
//!
//! The router signs a [`Preparation`] and a [`Commit`] certificate; each pinned
//! hosting runtime signs an [`Ack`]. All three share one closed statement shape
//! (`Statement`), deterministic CBOR (`wire::encode`) and domain-separated
//! Ed25519 signatures under the *node* keys, never a coglet key:
//!
//! ```text
//! preimage = "coglet/private-ownership/1:<phase>\n" || cbor(statement)
//! digest   = hex(sha256(preimage))        // signature-independent identity
//! artifact = cbor({statement, signer, signature})
//! ```
//!
//! Signatures authenticate bytes, not operator intent: the verifying side must
//! already pin the router, runtime, source and target bindings in local policy.
//! `verify*` methods therefore take the *expected* signer from the caller.
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const DOMAIN: &str = "coglet/private-ownership";
pub const VERSION: u32 = 1;
/// Artifacts are small; refuse before decoding anything larger.
pub const MAX_ARTIFACT: usize = 16 * 1024;
pub const MAX_KINDS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OwnershipError {
    #[error("invalid_argument: {0}")]
    Invalid(&'static str),
    #[error("unauthenticated: signature")]
    Signature,
    #[error("conflict: {0}")]
    Conflict(&'static str),
}

/// Artifact phase; also the signature domain suffix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Prepare,
    Ack,
    Commit,
}
impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prepare => "prepare",
            Self::Ack => "ack",
            Self::Commit => "commit",
        }
    }
}

/// The transfer terms common to every artifact. Identities use the conventions
/// grammar: `router`/`*_runtime` are `node-id`, `source` is `surface:<node-id>`,
/// coglets are `coglet:<node-id>`, `transfer_id` is a `correlation-id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terms {
    pub router: String,
    pub source: String,
    pub transfer_id: String,
    pub old_coglet: String,
    pub new_coglet: String,
    pub old_runtime: String,
    pub new_runtime: String,
    pub old_delegation_generation: u64,
    pub new_delegation_generation: u64,
    pub old_epoch: u64,
    pub new_epoch: u64,
    /// Nonempty, sorted, unique exact speech or ADR-0038 product kinds.
    pub event_kinds: Vec<String>,
}

/// Which coglet a participating runtime hosts for this transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Old,
    New,
}

impl Terms {
    /// Closed grammar and ordering checks. Does not authenticate anything.
    pub fn validate(&self) -> Result<(), OwnershipError> {
        let bad = OwnershipError::Invalid;
        if !node_id(&self.router)
            || !node_id(&self.old_runtime)
            || !node_id(&self.new_runtime)
            || !prefixed(&self.source, "surface:")
            || !prefixed(&self.old_coglet, "coglet:")
            || !prefixed(&self.new_coglet, "coglet:")
            || !lower_hex(&self.transfer_id, Some(32))
        {
            return Err(bad("identity"));
        }
        if self.old_coglet == self.new_coglet {
            return Err(bad("same_coglet"));
        }
        if self.old_epoch == 0 || self.new_epoch <= self.old_epoch {
            return Err(bad("epoch"));
        }
        if self.event_kinds.is_empty()
            || self.event_kinds.len() > MAX_KINDS
            || !self.event_kinds.iter().all(|k| transfer_kind(k))
            || !self.event_kinds.windows(2).all(|w| w[0] < w[1])
        {
            return Err(bad("event_kinds"));
        }
        Ok(())
    }

    /// Distinct hosting runtimes that must acknowledge, sorted. Old/new may
    /// share one runtime (one ack).
    pub fn runtimes(&self) -> Vec<&str> {
        let mut runtimes = vec![self.old_runtime.as_str(), self.new_runtime.as_str()];
        runtimes.sort_unstable();
        runtimes.dedup();
        runtimes
    }

    /// Roles `runtime` plays in this transfer (empty: not a participant).
    pub fn roles_of(&self, runtime: &str) -> Vec<Role> {
        let mut roles = Vec::new();
        if self.old_runtime == runtime {
            roles.push(Role::Old);
        }
        if self.new_runtime == runtime {
            roles.push(Role::New);
        }
        roles
    }

    pub fn coglet(&self, role: Role) -> &str {
        match role {
            Role::Old => &self.old_coglet,
            Role::New => &self.new_coglet,
        }
    }
    pub fn delegation_generation(&self, role: Role) -> u64 {
        match role {
            Role::Old => self.old_delegation_generation,
            Role::New => self.new_delegation_generation,
        }
    }
}

/// Exact closed wire statement. Phase-specific extras are required for their
/// phase and refused for every other phase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Statement {
    domain: String,
    version: u32,
    phase: Phase,
    router: String,
    source: String,
    transfer_id: String,
    old_coglet: String,
    new_coglet: String,
    old_runtime: String,
    new_runtime: String,
    old_delegation_generation: u64,
    new_delegation_generation: u64,
    old_epoch: u64,
    new_epoch: u64,
    event_kinds: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preparation_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runtime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ack_digests: Option<Vec<String>>,
}

impl Statement {
    fn new(phase: Phase, terms: &Terms) -> Self {
        Self {
            domain: DOMAIN.into(),
            version: VERSION,
            phase,
            router: terms.router.clone(),
            source: terms.source.clone(),
            transfer_id: terms.transfer_id.clone(),
            old_coglet: terms.old_coglet.clone(),
            new_coglet: terms.new_coglet.clone(),
            old_runtime: terms.old_runtime.clone(),
            new_runtime: terms.new_runtime.clone(),
            old_delegation_generation: terms.old_delegation_generation,
            new_delegation_generation: terms.new_delegation_generation,
            old_epoch: terms.old_epoch,
            new_epoch: terms.new_epoch,
            event_kinds: terms.event_kinds.clone(),
            preparation_digest: None,
            runtime: None,
            ack_digests: None,
        }
    }

    fn terms(&self) -> Terms {
        Terms {
            router: self.router.clone(),
            source: self.source.clone(),
            transfer_id: self.transfer_id.clone(),
            old_coglet: self.old_coglet.clone(),
            new_coglet: self.new_coglet.clone(),
            old_runtime: self.old_runtime.clone(),
            new_runtime: self.new_runtime.clone(),
            old_delegation_generation: self.old_delegation_generation,
            new_delegation_generation: self.new_delegation_generation,
            old_epoch: self.old_epoch,
            new_epoch: self.new_epoch,
            event_kinds: self.event_kinds.clone(),
        }
    }

    fn check(&self, phase: Phase) -> Result<(), OwnershipError> {
        if self.domain != DOMAIN || self.version != VERSION || self.phase != phase {
            return Err(OwnershipError::Invalid("domain_version_phase"));
        }
        let terms = self.terms();
        terms.validate()?;
        let extras = (&self.preparation_digest, &self.runtime, &self.ack_digests);
        match (phase, extras) {
            (Phase::Prepare, (None, None, None)) => Ok(()),
            (Phase::Ack, (Some(digest), Some(runtime), None))
                if lower_hex(digest, Some(64)) && terms.runtimes().contains(&runtime.as_str()) =>
            {
                Ok(())
            }
            (Phase::Commit, (None, None, Some(acks)))
                if acks.len() == terms.runtimes().len()
                    && acks.iter().all(|d| lower_hex(d, Some(64)))
                    && acks.windows(2).all(|w| w[0] < w[1]) =>
            {
                Ok(())
            }
            _ => Err(OwnershipError::Invalid("phase_fields")),
        }
    }

    fn preimage(&self) -> Result<Vec<u8>, OwnershipError> {
        let value = serde_json::to_value(self).map_err(|_| OwnershipError::Invalid("encoding"))?;
        let mut bytes = format!("{DOMAIN}/{VERSION}:{}\n", self.phase.as_str()).into_bytes();
        bytes.extend(crate::wire::encode(&value).map_err(|_| OwnershipError::Invalid("encoding"))?);
        Ok(bytes)
    }
}

/// Shared signed envelope. The three public artifact types are thin typed
/// wrappers, so a Preparation can never be presented as an Ack or Commit.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Signed {
    statement: Statement,
    signer: String,
    signature: String,
}

impl Signed {
    fn sign(statement: Statement, key: &iroh::SecretKey) -> Result<Self, OwnershipError> {
        statement.check(statement.phase)?;
        let signature = key.sign(&statement.preimage()?);
        let signed = Self {
            statement,
            signer: key.public().to_string(),
            signature: hex::encode(signature.to_bytes()),
        };
        // Never hand out bytes that this key's own verifier would refuse.
        signed.verify(&signed.signer)?;
        Ok(signed)
    }

    fn value(&self) -> Value {
        json!({"statement": self.statement, "signer": self.signer, "signature": self.signature})
    }

    fn encode(&self) -> Vec<u8> {
        crate::wire::encode(&self.value()).expect("checked statement encodes")
    }

    fn decode(bytes: &[u8], phase: Phase) -> Result<Self, OwnershipError> {
        let bad = OwnershipError::Invalid("encoding");
        if bytes.is_empty() || bytes.len() > MAX_ARTIFACT {
            return Err(bad);
        }
        let value = crate::wire::decode(bytes).map_err(|_| bad.clone())?;
        // Noncanonical maps/integers and trailing bytes are never accepted.
        if crate::wire::encode(&value).map_err(|_| bad.clone())? != bytes {
            return Err(bad);
        }
        let object = value
            .as_object()
            .filter(|o| o.len() == 3)
            .ok_or(OwnershipError::Invalid("shape"))?;
        let shape = OwnershipError::Invalid("shape");
        let statement: Statement =
            serde_json::from_value(object.get("statement").cloned().ok_or(shape.clone())?)
                .map_err(|_| shape.clone())?;
        let signer = object
            .get("signer")
            .and_then(Value::as_str)
            .ok_or(shape.clone())?
            .to_owned();
        let signature = object
            .get("signature")
            .and_then(Value::as_str)
            .ok_or(shape.clone())?
            .to_owned();
        if !node_id(&signer) || !lower_hex(&signature, Some(128)) {
            return Err(shape);
        }
        statement.check(phase)?;
        Ok(Self {
            statement,
            signer,
            signature,
        })
    }

    /// Strict Ed25519 against the caller-pinned signer, never the embedded one.
    fn verify(&self, expected_signer: &str) -> Result<(), OwnershipError> {
        if self.signer != expected_signer || !node_id(expected_signer) {
            return Err(OwnershipError::Signature);
        }
        let key: [u8; 32] = hex::decode(expected_signer)
            .map_err(|_| OwnershipError::Signature)?
            .try_into()
            .map_err(|_| OwnershipError::Signature)?;
        let signature: [u8; 64] = hex::decode(&self.signature)
            .map_err(|_| OwnershipError::Signature)?
            .try_into()
            .map_err(|_| OwnershipError::Signature)?;
        VerifyingKey::from_bytes(&key)
            .map_err(|_| OwnershipError::Signature)?
            .verify_strict(
                &self.statement.preimage()?,
                &Signature::from_bytes(&signature),
            )
            .map_err(|_| OwnershipError::Signature)
    }

    fn digest(&self) -> String {
        hex::encode(Sha256::digest(
            self.statement.preimage().expect("checked statement"),
        ))
    }
}

macro_rules! artifact_common {
    ($name:ident, $phase:expr) => {
        impl $name {
            /// Strict canonical decode and closed-shape check. This does NOT
            /// verify the signature; call `verify` with the pinned signer.
            pub fn decode(bytes: &[u8]) -> Result<Self, OwnershipError> {
                Signed::decode(bytes, $phase).map(Self)
            }
            /// Exact deterministic CBOR bytes; stable across retries.
            pub fn encode(&self) -> Vec<u8> {
                self.0.encode()
            }
            pub fn terms(&self) -> Terms {
                self.0.statement.terms()
            }
            /// Hex node-id of the claimed signer (authentic only after verify).
            pub fn signer(&self) -> &str {
                &self.0.signer
            }
            /// Signature-independent identity: sha256 of the domain preimage.
            pub fn digest(&self) -> String {
                self.0.digest()
            }
        }
    };
}

/// Router-signed exact intent, produced after the router's prepare transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preparation(Signed);
artifact_common!(Preparation, Phase::Prepare);
impl Preparation {
    pub fn sign(terms: Terms, router_key: &iroh::SecretKey) -> Result<Self, OwnershipError> {
        if router_key.public().to_string() != terms.router {
            return Err(OwnershipError::Invalid("router_key"));
        }
        Signed::sign(Statement::new(Phase::Prepare, &terms), router_key).map(Self)
    }
    /// `pinned_router` is the locally pinned router node-id; it must also equal
    /// the statement's `router` field.
    pub fn verify(&self, pinned_router: &str) -> Result<(), OwnershipError> {
        if self.0.statement.router != pinned_router {
            return Err(OwnershipError::Signature);
        }
        self.0.verify(pinned_router)
    }
}

/// Runtime-signed acknowledgment: this runtime has durably fenced and drained
/// old publication for the exact preparation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ack(Signed);
artifact_common!(Ack, Phase::Ack);
impl Ack {
    /// Sign for the runtime owning `runtime_key`; the caller must already have
    /// verified `preparation` against its pinned router.
    pub fn sign(
        preparation: &Preparation,
        runtime_key: &iroh::SecretKey,
    ) -> Result<Self, OwnershipError> {
        let runtime = runtime_key.public().to_string();
        let terms = preparation.terms();
        if !terms.runtimes().contains(&runtime.as_str()) {
            return Err(OwnershipError::Invalid("runtime"));
        }
        let mut statement = Statement::new(Phase::Ack, &terms);
        statement.preparation_digest = Some(preparation.digest());
        statement.runtime = Some(runtime);
        Signed::sign(statement, runtime_key).map(Self)
    }
    /// The runtime this ack speaks for.
    pub fn runtime(&self) -> &str {
        self.0.statement.runtime.as_deref().expect("checked ack")
    }
    pub fn preparation_digest(&self) -> &str {
        self.0
            .statement
            .preparation_digest
            .as_deref()
            .expect("checked ack")
    }
    /// Verifies signer == the ack's runtime == `pinned_runtime`, identical
    /// terms and the exact preparation digest.
    pub fn verify(
        &self,
        preparation: &Preparation,
        pinned_runtime: &str,
    ) -> Result<(), OwnershipError> {
        if self.runtime() != pinned_runtime
            || self.terms() != preparation.terms()
            || self.preparation_digest() != preparation.digest()
        {
            return Err(OwnershipError::Conflict("ack_mismatch"));
        }
        self.0.verify(pinned_runtime)
    }
}

/// Router-signed commit certificate over the sorted acknowledgment digests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit(Signed);
artifact_common!(Commit, Phase::Commit);
impl Commit {
    /// Router-side: verifies **every** distinct participant's ack (exact
    /// preparation digest, terms, pinned runtime) before signing. A missing,
    /// duplicate, extra or forged ack refuses.
    pub fn sign(
        preparation: &Preparation,
        acks: &[Ack],
        router_key: &iroh::SecretKey,
    ) -> Result<Self, OwnershipError> {
        let terms = preparation.terms();
        preparation.verify(&router_key.public().to_string())?;
        let runtimes = terms.runtimes();
        if acks.len() != runtimes.len() {
            return Err(OwnershipError::Invalid("acks"));
        }
        let mut digests = Vec::new();
        for runtime in &runtimes {
            let mut matching = acks.iter().filter(|a| a.runtime() == *runtime);
            let ack = matching.next().ok_or(OwnershipError::Invalid("acks"))?;
            if matching.next().is_some() {
                return Err(OwnershipError::Invalid("acks"));
            }
            ack.verify(preparation, runtime)?;
            digests.push(ack.digest());
        }
        digests.sort_unstable();
        digests.dedup();
        let mut statement = Statement::new(Phase::Commit, &terms);
        statement.ack_digests = Some(digests);
        Signed::sign(statement, router_key).map(Self)
    }
    /// Sorted unique digests of the acknowledgments the router verified.
    pub fn ack_digests(&self) -> &[String] {
        self.0
            .statement
            .ack_digests
            .as_deref()
            .expect("checked commit")
    }
    /// Runtime-side: pinned router signature and exact terms of the retained
    /// preparation. The caller additionally checks its own ack digest is listed
    /// (`ack_digests().contains(..)`).
    pub fn verify(
        &self,
        pinned_router: &str,
        preparation: &Preparation,
    ) -> Result<(), OwnershipError> {
        if self.0.statement.router != pinned_router || self.terms() != preparation.terms() {
            return Err(OwnershipError::Conflict("commit_mismatch"));
        }
        self.0.verify(pinned_router)
    }
}

fn lower_hex(value: &str, length: Option<usize>) -> bool {
    length.is_none_or(|n| value.len() == n)
        && !value.is_empty()
        && value.len().is_multiple_of(2)
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn node_id(value: &str) -> bool {
    lower_hex(value, Some(64))
}
fn prefixed(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(node_id)
}
/// Closed product set alongside the existing speech grammar. Being a private
/// ingress namespace does not by itself authorize signed ownership transfer.
fn transfer_kind(kind: &str) -> bool {
    speech_kind(kind)
        || matches!(
            kind,
            "people.person_upsert"
                | "people.node_owner_binding"
                | "people.person_forget"
                | "messaging.chat_message"
                | "messaging.chat_send"
                | "messaging.chat_receipt"
                | "messaging.chat_cursor"
        )
}

/// `speech.<component>`: exact kind, never a wildcard.
fn speech_kind(kind: &str) -> bool {
    kind.strip_prefix("speech.").is_some_and(|rest| {
        (1..=32).contains(&rest.len())
            && rest.as_bytes()[0].is_ascii_lowercase()
            && rest
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> iroh::SecretKey {
        iroh::SecretKey::from_bytes(&[n; 32])
    }
    fn terms(
        router: &iroh::SecretKey,
        old_rt: &iroh::SecretKey,
        new_rt: &iroh::SecretKey,
    ) -> Terms {
        Terms {
            router: router.public().to_string(),
            source: format!("surface:{}", key(50).public()),
            transfer_id: "ab".repeat(16),
            old_coglet: format!("coglet:{}", key(51).public()),
            new_coglet: format!("coglet:{}", key(52).public()),
            old_runtime: old_rt.public().to_string(),
            new_runtime: new_rt.public().to_string(),
            old_delegation_generation: 9,
            new_delegation_generation: 4,
            old_epoch: 1,
            new_epoch: 2,
            event_kinds: vec!["speech.end".into(), "speech.start".into()],
        }
    }

    const PRODUCT_KINDS: [&str; 7] = [
        "messaging.chat_cursor",
        "messaging.chat_message",
        "messaging.chat_receipt",
        "messaging.chat_send",
        "people.node_owner_binding",
        "people.person_forget",
        "people.person_upsert",
    ];

    // Acceptance successor to comment51409/attachment2399's refusal probe.
    #[test]
    fn m52_product_transfer_contract_probe() {
        let (router, a, b) = (key(1), key(2), key(3));
        let baseline = terms(&router, &a, &b);
        baseline.validate().unwrap();
        Preparation::sign(baseline.clone(), &router).unwrap();
        assert_eq!(PRODUCT_KINDS.len(), 7);
        let mut catalog_kinds = Vec::new();
        for catalog in [
            include_str!("../../../spec/products/babybear/people.catalog.v1.json"),
            include_str!("../../../spec/products/babybear/messaging.catalog.v1.json"),
        ] {
            let catalog: Value = serde_json::from_str(catalog).unwrap();
            catalog_kinds.extend(catalog["operations"].as_object().unwrap().keys().cloned());
        }
        catalog_kinds.sort();
        assert_eq!(catalog_kinds, PRODUCT_KINDS);
        let mut sets: Vec<Vec<String>> = PRODUCT_KINDS
            .iter()
            .map(|kind| vec![(*kind).into()])
            .collect();
        let mut combined: Vec<String> = PRODUCT_KINDS.iter().map(|k| (*k).into()).collect();
        sets.push(combined.clone());
        combined.extend(baseline.event_kinds.clone());
        sets.push(combined);
        for event_kinds in sets {
            let mut candidate = baseline.clone();
            candidate.event_kinds = event_kinds;
            candidate.validate().unwrap();
            let prep = Preparation::sign(candidate.clone(), &router).unwrap();
            assert_eq!(
                prep.encode(),
                Preparation::sign(candidate.clone(), &router)
                    .unwrap()
                    .encode()
            );
            let prep = Preparation::decode(&prep.encode()).unwrap();
            prep.verify(&candidate.router).unwrap();
            assert_eq!(prep.terms(), candidate);
            let mut acks = Vec::new();
            for runtime in [&a, &b] {
                let ack = Ack::sign(&prep, runtime).unwrap();
                let ack = Ack::decode(&ack.encode()).unwrap();
                ack.verify(&prep, &runtime.public().to_string()).unwrap();
                assert_eq!(ack.terms(), candidate);
                acks.push(ack);
            }
            assert!(Commit::sign(&prep, &acks[..1], &router).is_err());
            let commit = Commit::sign(&prep, &acks, &router).unwrap();
            let commit = Commit::decode(&commit.encode()).unwrap();
            commit.verify(&candidate.router, &prep).unwrap();
            assert_eq!(commit.terms(), candidate);
            for ack in &acks {
                assert!(commit.ack_digests().contains(&ack.digest()));
            }
        }
    }

    #[test]
    fn product_transfer_catalog_is_closed_on_sign_and_decode() {
        let (router, a, b) = (key(1), key(2), key(3));
        let baseline = terms(&router, &a, &b);
        let prep = Preparation::sign(baseline.clone(), &router).unwrap();
        let value = crate::wire::decode(&prep.encode()).unwrap();
        for kinds in [
            vec!["people.*"],
            vec!["messaging.*"],
            vec!["people.future"],
            vec!["messaging.chat_future"],
            vec!["messaging.phone_call"],
            vec!["people.person_upsert.extra"],
            vec!["people.person_upsert\n"],
            vec!["People.person_upsert"],
            vec!["person.person_upsert"],
            vec!["media.intent"],
            vec!["speech.*"],
            vec!["speech."],
            vec!["speech.Upper"],
            vec!["speech.a.b"],
            vec!["people.person_upsert", "people.person_upsert"],
            vec!["people.person_upsert", "messaging.chat_send"],
            vec!["messaging.chat_send", "people.future"],
        ] {
            let mut bad = baseline.clone();
            bad.event_kinds = kinds.iter().map(|k| (*k).into()).collect();
            assert_eq!(bad.validate(), Err(OwnershipError::Invalid("event_kinds")));
            assert_eq!(
                Preparation::sign(bad, &router).unwrap_err(),
                OwnershipError::Invalid("event_kinds")
            );
            let mut bad = value.clone();
            bad["statement"]["event_kinds"] = json!(kinds);
            assert_eq!(
                Preparation::decode(&crate::wire::encode(&bad).unwrap()).unwrap_err(),
                OwnershipError::Invalid("event_kinds")
            );
        }
    }

    #[test]
    fn extended_kind_sets_keep_speech_grammar_and_cardinality_bounds() {
        let (router, a, b) = (key(1), key(2), key(3));
        let mut t = terms(&router, &a, &b);
        t.event_kinds = PRODUCT_KINDS.iter().map(|k| (*k).into()).collect();
        t.event_kinds
            .extend((0..57).map(|i| format!("speech.kind_{i:02}")));
        assert_eq!(t.event_kinds.len(), MAX_KINDS);
        Preparation::sign(t.clone(), &router).unwrap();
        t.event_kinds.push("speech.kind_57".into());
        assert_eq!(t.validate(), Err(OwnershipError::Invalid("event_kinds")));
        for component in ["a".repeat(32), "a0_".into()] {
            t.event_kinds = vec![format!("speech.{component}")];
            Preparation::sign(t.clone(), &router).unwrap();
        }
        for component in ["a".repeat(33), "0a".into(), "_a".into()] {
            t.event_kinds = vec![format!("speech.{component}")];
            assert_eq!(t.validate(), Err(OwnershipError::Invalid("event_kinds")));
        }
    }

    #[test]
    fn product_kind_bytes_are_signed_in_every_phase() {
        let (router, a, b) = (key(1), key(2), key(3));
        let mut t = terms(&router, &a, &b);
        t.event_kinds = vec!["people.person_upsert".into()];
        let prep = Preparation::sign(t, &router).unwrap();
        let ack = Ack::sign(&prep, &a).unwrap();
        let other = Ack::sign(&prep, &b).unwrap();
        let commit = Commit::sign(&prep, &[ack.clone(), other], &router).unwrap();
        let tamper = |bytes: Vec<u8>| {
            let mut value = crate::wire::decode(&bytes).unwrap();
            value["statement"]["event_kinds"] = json!(["people.person_forget"]);
            crate::wire::encode(&value).unwrap()
        };
        let forged = Preparation::decode(&tamper(prep.encode())).unwrap();
        assert_eq!(
            forged.verify(&prep.terms().router),
            Err(OwnershipError::Signature)
        );
        let forged_ack = Ack::decode(&tamper(ack.encode())).unwrap();
        assert!(forged_ack.verify(&prep, &a.public().to_string()).is_err());
        assert_eq!(
            forged_ack.0.verify(&a.public().to_string()),
            Err(OwnershipError::Signature)
        );
        let forged_commit = Commit::decode(&tamper(commit.encode())).unwrap();
        assert!(forged_commit.verify(&prep.terms().router, &prep).is_err());
        assert_eq!(
            forged_commit.0.verify(&prep.terms().router),
            Err(OwnershipError::Signature)
        );
    }

    #[test]
    fn full_chain_round_trips_with_two_runtimes() {
        let (router, a, b) = (key(1), key(2), key(3));
        let prep = Preparation::sign(terms(&router, &a, &b), &router).unwrap();
        let bytes = prep.encode();
        // Deterministic: re-signing yields identical bytes and digest.
        let again = Preparation::sign(prep.terms(), &router).unwrap();
        assert_eq!(bytes, again.encode());
        assert_eq!(prep.digest(), again.digest());
        let decoded = Preparation::decode(&bytes).unwrap();
        decoded.verify(&router.public().to_string()).unwrap();
        let ack_a = Ack::sign(&decoded, &a).unwrap();
        let ack_b = Ack::sign(&decoded, &b).unwrap();
        let ack_a = Ack::decode(&ack_a.encode()).unwrap();
        ack_a.verify(&decoded, &a.public().to_string()).unwrap();
        let commit = Commit::sign(&decoded, &[ack_b.clone(), ack_a.clone()], &router).unwrap();
        assert_eq!(commit.ack_digests().len(), 2);
        let commit = Commit::decode(&commit.encode()).unwrap();
        commit
            .verify(&router.public().to_string(), &decoded)
            .unwrap();
        assert!(commit.ack_digests().contains(&ack_a.digest()));
    }

    #[test]
    fn shared_runtime_needs_one_ack_and_missing_or_extra_acks_refuse() {
        let (router, a) = (key(1), key(2));
        let prep = Preparation::sign(terms(&router, &a, &a), &router).unwrap();
        let ack = Ack::sign(&prep, &a).unwrap();
        Commit::sign(&prep, std::slice::from_ref(&ack), &router).unwrap();
        assert!(Commit::sign(&prep, &[], &router).is_err());
        assert!(Commit::sign(&prep, &[ack.clone(), ack], &router).is_err());
        let other = key(3);
        assert!(Ack::sign(&prep, &other).is_err());
    }

    #[test]
    fn artifacts_are_not_interchangeable_and_signers_are_pinned() {
        let (router, a, b) = (key(1), key(2), key(3));
        let prep = Preparation::sign(terms(&router, &a, &b), &router).unwrap();
        let ack = Ack::sign(&prep, &a).unwrap();
        assert!(Ack::decode(&prep.encode()).is_err());
        assert!(Preparation::decode(&ack.encode()).is_err());
        assert!(Commit::decode(&ack.encode()).is_err());
        assert!(prep.verify(&a.public().to_string()).is_err());
        // An ack signed by A cannot satisfy B's pin.
        assert!(ack.verify(&prep, &b.public().to_string()).is_err());
        // Router key must match the claimed router.
        assert!(Preparation::sign(terms(&router, &a, &b), &a).is_err());
    }

    #[test]
    fn tampering_unknown_fields_and_noncanonical_bytes_are_refused() {
        let (router, a, b) = (key(1), key(2), key(3));
        let prep = Preparation::sign(terms(&router, &a, &b), &router).unwrap();
        let mut value = crate::wire::decode(&prep.encode()).unwrap();
        // Unknown field.
        let mut extra = value.clone();
        extra["statement"]["extra"] = json!(1);
        assert!(Preparation::decode(&crate::wire::encode(&extra).unwrap()).is_err());
        let mut extra = value.clone();
        extra["unknown"] = json!(1);
        assert!(Preparation::decode(&crate::wire::encode(&extra).unwrap()).is_err());
        // Unknown version / foreign domain.
        for (field, replacement) in [("version", json!(2)), ("domain", json!("other"))] {
            let mut bad = value.clone();
            bad["statement"][field] = replacement;
            assert!(Preparation::decode(&crate::wire::encode(&bad).unwrap()).is_err());
        }
        // Mutated terms still decode shape-wise but fail signature.
        value["statement"]["new_epoch"] = json!(3);
        let forged = Preparation::decode(&crate::wire::encode(&value).unwrap()).unwrap();
        assert_eq!(
            forged.verify(&router.public().to_string()),
            Err(OwnershipError::Signature)
        );
        // Trailing bytes.
        let mut trailing = prep.encode();
        trailing.push(0);
        assert!(Preparation::decode(&trailing).is_err());
        assert!(Preparation::decode(&[]).is_err());
    }

    #[test]
    fn terms_validation_is_closed() {
        let (router, a, b) = (key(1), key(2), key(3));
        let good = terms(&router, &a, &b);
        good.validate().unwrap();
        let mutate = |f: &dyn Fn(&mut Terms)| {
            let mut t = good.clone();
            f(&mut t);
            assert!(t.validate().is_err());
        };
        mutate(&|t| t.event_kinds.clear());
        mutate(&|t| t.event_kinds = vec!["speech.*".into()]);
        mutate(&|t| t.event_kinds = vec!["speech.start".into(), "speech.end".into()]);
        mutate(&|t| t.event_kinds = vec!["speech.end".into(), "speech.end".into()]);
        mutate(&|t| t.event_kinds = vec!["game.move".into()]);
        mutate(&|t| t.new_epoch = t.old_epoch);
        mutate(&|t| t.old_epoch = 0);
        mutate(&|t| t.new_coglet = t.old_coglet.clone());
        mutate(&|t| t.transfer_id = "AB".repeat(16));
        mutate(&|t| t.source = "coglet:".to_owned() + &"00".repeat(32));
        mutate(&|t| t.old_runtime = "xyz".into());
    }
}
