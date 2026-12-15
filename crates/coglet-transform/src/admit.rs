//! Protected-local admission component, not a CI fetcher or a ref-CAS executor.
//! The caller owns provisioning the allowlist from authenticated CI, sampling
//! current delegation/revocation/time, retaining evidence, and atomic signing/CAS.
//! No function here turns caller-provided CI identity strings into authority.
use crate::{CiQualification, PROFILE, Refuse, sha256_hex};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatePins {
    pub profile: String,
    pub transform_artifact_sha256: String,
    pub profile_bytes_sha256: String,
    pub engine: String,
    pub compute_mode: String,
    pub arch: String,
    pub exec_mode: String,
    pub transform_source_sha256: String,
    pub toolchain_sha256: String,
    pub dependency_lock_sha256: String,
    pub recipe_sha256: String,
    pub corpus_sha256: String,
    pub gate_outputs_sha256: String,
    pub engine_artifact_sha256: String,
}

/// Expected per-publication inputs are produced by the builder, not by CI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicationInputs {
    pub source_sha256: String,
    pub original_sha256: String,
    pub output_sha256: String,
}

/// Protected configuration. Never deserialize this from a publication request.
/// Entries must be provisioned only after independently authenticating exact CI
/// head/run/job/artifact success; this component does not implement that bridge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowlist {
    pub issuer: [u8; 32],
    pub entries: Vec<GatePins>,
}

/// Actual retained bytes, not hashes of labels. The containing builder must
/// retain these in its existing custody transaction before sign/commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub pins: GatePins,
    pub qualification: CiQualification,
    pub inputs: PublicationInputs,
    pub source: Vec<u8>,
    pub transform_artifact: Vec<u8>,
    pub transform_source: Vec<u8>,
    pub profile: Vec<u8>,
    pub toolchain: Vec<u8>,
    pub dependency_lock: Vec<u8>,
    pub recipe: Vec<u8>,
    pub corpus: Vec<u8>,
    pub gate_outputs: Vec<u8>,
    pub publication_gate_outputs: Vec<u8>,
    pub engine_artifact: Vec<u8>,
    pub original: Vec<u8>,
    pub output: Vec<u8>,
}

fn frame(out: &mut Vec<u8>, value: &[u8]) {
    out.extend((value.len() as u64).to_be_bytes());
    out.extend(value);
}

impl Evidence {
    pub fn digest(&self) -> String {
        let p = &self.pins;
        let mut out = b"coglet/transform-evidence/v1\0".to_vec();
        for value in [
            &p.profile,
            &p.transform_artifact_sha256,
            &p.profile_bytes_sha256,
            &p.engine,
            &p.compute_mode,
            &p.arch,
            &p.exec_mode,
            &p.transform_source_sha256,
            &p.toolchain_sha256,
            &p.dependency_lock_sha256,
            &p.recipe_sha256,
            &p.corpus_sha256,
            &p.gate_outputs_sha256,
            &p.engine_artifact_sha256,
            &self.inputs.source_sha256,
            &self.inputs.original_sha256,
            &self.inputs.output_sha256,
        ] {
            frame(&mut out, value.as_bytes());
        }
        let q = &self.qualification;
        for s in [
            q.repo(),
            q.workflow_path(),
            q.head_sha(),
            q.transform_exe_sha256(),
            q.corpus_sha256(),
        ] {
            frame(&mut out, s.as_bytes());
        }
        out.extend(q.run_id().to_be_bytes());
        out.extend(q.run_attempt().to_be_bytes());
        for entries in [q.jobs(), q.artifacts()] {
            out.extend((entries.len() as u64).to_be_bytes());
            for (name, value) in entries {
                frame(&mut out, name.as_bytes());
                frame(&mut out, value.as_bytes());
            }
        }
        frame(
            &mut out,
            sha256_hex(&self.publication_gate_outputs).as_bytes(),
        );
        sha256_hex(&out)
    }

    pub fn verify(&self) -> Result<(), Refuse> {
        let p = &self.pins;
        if self.publication_gate_outputs.is_empty() {
            return Err(Refuse::BindingMismatch);
        }
        if p.profile != PROFILE
            || self.profile != crate::profile_bytes()
            || p.engine.is_empty()
            || p.compute_mode.is_empty()
            || p.arch.is_empty()
            || p.exec_mode.is_empty()
            || p.transform_artifact_sha256 != self.qualification.transform_exe_sha256()
            || p.corpus_sha256 != self.qualification.corpus_sha256()
        {
            return Err(Refuse::Unqualified);
        }
        for (bytes, hash) in [
            (&self.transform_artifact, &p.transform_artifact_sha256),
            (&self.transform_source, &p.transform_source_sha256),
            (&self.profile, &p.profile_bytes_sha256),
            (&self.toolchain, &p.toolchain_sha256),
            (&self.dependency_lock, &p.dependency_lock_sha256),
            (&self.recipe, &p.recipe_sha256),
            (&self.corpus, &p.corpus_sha256),
            (&self.gate_outputs, &p.gate_outputs_sha256),
            (&self.engine_artifact, &p.engine_artifact_sha256),
            (&self.source, &self.inputs.source_sha256),
            (&self.original, &self.inputs.original_sha256),
            (&self.output, &self.inputs.output_sha256),
        ] {
            if bytes.is_empty() || sha256_hex(bytes) != *hash {
                return Err(Refuse::BindingMismatch);
            }
        }
        // The builder retains the verified CI artifact's source closure, never
        // substitutes its own potentially different checkout for tool identity.
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct AdmissionStatement {
    pub publisher: String,
    pub router: String,
    pub coglet: String,
    pub runtime: String,
    pub source_tree: String,
    pub original_sha256: String,
    pub output_sha256: String,
    pub profile: String,
    pub evidence_sha256: String,
    pub delegation_generation: u64,
    pub delegation_digest: String,
    /// Absent for initial installation; never an empty-string sentinel.
    pub base: Option<String>,
    pub revision: String,
    pub generation: u64,
    pub valid_from_unix: u64,
    pub expires_at_unix: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct SignedAdmission {
    pub issuer: String,
    pub signature: String,
    pub statement: AdmissionStatement,
}

/// Fresh protected inputs, sampled again under the builder's final authority/CAS
/// fence. Constructing this from an untrusted request would violate the API contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authority {
    pub publisher: String,
    pub router: String,
    pub coglet: String,
    pub runtime: String,
    pub source_tree: String,
    pub original_sha256: String,
    pub output_sha256: String,
    pub profile: String,
    pub evidence_sha256: String,
    pub delegation_generation: u64,
    pub delegation_digest: String,
    pub base: Option<String>,
    pub revision: String,
    pub generation: u64,
    pub issuer: [u8; 32],
    pub qualification: GatePins,
    pub ci_qualification: CiQualification,
    pub inputs: PublicationInputs,
    pub now_unix: u64,
    pub delegation_expires_at_unix: u64,
    pub revoked: bool,
}

/// This only identifies the unchanged integer profile; it grants no authority.
pub fn integer_profile_admitted(profile: &str) -> bool {
    profile == crate::INTEGER_PROFILE
}

pub fn preimage(s: &AdmissionStatement) -> Vec<u8> {
    let mut out = b"coglet/transform-admission/v3\0".to_vec();
    for value in [
        &s.publisher,
        &s.router,
        &s.coglet,
        &s.runtime,
        &s.source_tree,
        &s.original_sha256,
        &s.output_sha256,
        &s.profile,
        &s.evidence_sha256,
        &s.delegation_digest,
    ] {
        frame(&mut out, value.as_bytes());
    }
    // Explicit presence tag: an absent base cannot collide with any present tree.
    match &s.base {
        None => out.push(0),
        Some(base) => {
            out.push(1);
            frame(&mut out, base.as_bytes());
        }
    }
    frame(&mut out, s.revision.as_bytes());
    for value in [
        s.delegation_generation,
        s.generation,
        s.valid_from_unix,
        s.expires_at_unix,
    ] {
        out.extend(value.to_be_bytes());
    }
    out
}

pub fn sign(key: &SigningKey, statement: AdmissionStatement) -> SignedAdmission {
    SignedAdmission {
        issuer: hex::encode(key.verifying_key().to_bytes()),
        signature: hex::encode(key.sign(&preimage(&statement)).to_bytes()),
        statement,
    }
}

/// Verifies the local component only. Success is not a signing/CAS capability;
/// callers must perform this check again inside their final atomic fence.
pub fn admit_publication(
    signed: &SignedAdmission,
    allowlist: &Allowlist,
    now: &Authority,
    evidence: &Evidence,
) -> Result<(), Refuse> {
    // No integer-profile bypass: that builder has its own unchanged admission.
    if now.profile != PROFILE {
        return Err(Refuse::Unsupported("profile"));
    }
    let issuer: [u8; 32] = hex::decode(&signed.issuer)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or(Refuse::Unauthenticated)?;
    if issuer != allowlist.issuer || issuer != now.issuer {
        return Err(Refuse::Unauthenticated);
    }
    let sig: [u8; 64] = hex::decode(&signed.signature)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or(Refuse::Unauthenticated)?;
    coglet_common::signing::verify_domain_separated(
        &VerifyingKey::from_bytes(&issuer).map_err(|_| Refuse::Unauthenticated)?,
        &preimage(&signed.statement),
        &sig,
    )
    .map_err(|_| Refuse::Unauthenticated)?;
    let s = &signed.statement;
    if now.revoked
        || now.now_unix >= now.delegation_expires_at_unix
        || s.expires_at_unix <= s.valid_from_unix
        || now.now_unix < s.valid_from_unix
        || now.now_unix >= s.expires_at_unix
    {
        return Err(Refuse::Stale);
    }
    if s.publisher != now.publisher
        || s.router != now.router
        || s.coglet != now.coglet
        || s.runtime != now.runtime
        || s.source_tree != now.source_tree
        || s.original_sha256 != now.original_sha256
        || s.output_sha256 != now.output_sha256
        || s.profile != now.profile
        || s.evidence_sha256 != now.evidence_sha256
    {
        return Err(Refuse::BindingMismatch);
    }
    if s.delegation_digest != now.delegation_digest
        || s.delegation_generation != now.delegation_generation
    {
        return Err(Refuse::Stale);
    }
    if s.base != now.base || s.revision != now.revision || s.generation != now.generation {
        return Err(Refuse::Race);
    }
    evidence.verify()?;
    let p = &evidence.pins;
    if *p != now.qualification
        || !allowlist.entries.contains(p)
        || evidence.qualification != now.ci_qualification
    {
        return Err(Refuse::Unqualified);
    }
    if p.profile != s.profile
        || evidence.inputs != now.inputs
        || evidence.inputs.original_sha256 != s.original_sha256
        || evidence.inputs.output_sha256 != s.output_sha256
        || evidence.digest() != s.evidence_sha256
    {
        return Err(Refuse::BindingMismatch);
    }
    Ok(())
}
