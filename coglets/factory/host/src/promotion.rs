//! Trace-to-capsule promotion as a signed `manage.patch` statement (idea #649, criterion 3).
//!
//! Pure and patch-only: no I/O, no signing key, no live-world authority. `stage` compiles one
//! verified recorded trace (via the existing `capsule::compile`) into an UNSIGNED statement
//! adding exactly one `skills/capsule-<digest>/capsule.json`; a separate manager signs it.
//! `admit` re-checks a signed patch fail-closed (signature, single capsule file, capsule
//! integrity, parameterization, grant) before the receiver's own `Patch::prepare` CAS.
use coglet_factory::capsule::{Binding, Capsule, Evidence, compile};
use coglet_proto::manage_patch::{Candidate, Patch, PatchError, code_tree_hash};
use coglet_proto::mcp_skill_patch::{FileChange, StagedSkillPatch};
use std::collections::{BTreeMap, BTreeSet};

/// Adapter actions the promoted capsule's owner is granted; a capsule may name no others.
#[derive(Clone, Debug, Default)]
pub struct Grant {
    pub actions: BTreeSet<String>,
}
impl Grant {
    pub fn new<'a>(actions: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            actions: actions.into_iter().map(String::from).collect(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Rejection {
    /// Missing, forged or mismatching signature (including tampered content).
    Signature,
    /// Trace failed to compile: unverified evidence, hardcoded or ambiguous literals.
    Compile,
    /// Capsule has no slot bindings or declares unused slots.
    Unparameterized,
    /// A step names an action outside the grant.
    OutOfGrant,
    /// Patch is not exactly one well-formed capsule file.
    Shape,
    /// Receiver-side CAS/generation/path refusal.
    Patch(PatchError),
}
impl From<PatchError> for Rejection {
    fn from(e: PatchError) -> Self {
        match e {
            PatchError::Signature => Self::Signature,
            e => Self::Patch(e),
        }
    }
}

/// An admitted promotion; installing `candidate` stays with the receiver's boundary lock.
#[derive(Debug)]
pub struct Promoted {
    pub capsule: Capsule,
    pub candidate: Candidate,
}

pub fn capsule_path(c: &Capsule) -> String {
    format!("skills/capsule-{}/capsule.json", c.digest)
}

fn check_capsule(c: &Capsule, grant: &Grant) -> Result<(), Rejection> {
    let mut used = BTreeSet::new();
    for step in &c.steps {
        for b in step.args.values() {
            if let Binding::Slot(s) = b {
                used.insert(s);
            }
        }
    }
    if used.is_empty() || used.len() != c.slots.len() {
        return Err(Rejection::Unparameterized);
    }
    if c.steps.iter().any(|s| !grant.actions.contains(&s.action)) {
        return Err(Rejection::OutOfGrant);
    }
    Ok(())
}

/// Compile and stage an unsigned statement against the supplied live `/code` snapshot.
pub fn stage(
    evidence: &impl Evidence,
    trace_digest: &str,
    grant: &Grant,
    live: &BTreeMap<String, String>,
    generation: u64,
) -> Result<StagedSkillPatch, Rejection> {
    if generation == 0 {
        return Err(Rejection::Patch(PatchError::Invalid("generation")));
    }
    let capsule = compile(evidence, trace_digest).map_err(|_| Rejection::Compile)?;
    check_capsule(&capsule, grant)?;
    let bytes = hex::encode(capsule.to_json().map_err(|_| Rejection::Shape)?);
    let path = capsule_path(&capsule);
    let mut candidate = live.clone();
    candidate.insert(path.clone(), bytes.clone());
    let staged = StagedSkillPatch {
        base: code_tree_hash(live)?,
        revision: code_tree_hash(&candidate)?,
        generation,
        files: vec![FileChange { path, bytes }],
    };
    staged.with_signature(&"00".repeat(64))?; // size/shape bound
    Ok(staged)
}

/// Verify a signed patch for `coglet` under the pinned `hub` key and prepare it.
pub fn admit(
    patch: &Patch,
    hub: &str,
    coglet: &str,
    live: &BTreeMap<String, String>,
    watermark: u64,
    grant: &Grant,
) -> Result<Promoted, Rejection> {
    patch.verify(hub, coglet)?; // unsigned/forged/tampered fails before anything else
    let files = patch.value()["files"].as_array().ok_or(Rejection::Shape)?;
    let [change] = files.as_slice() else {
        return Err(Rejection::Shape);
    };
    let bytes = change
        .get("bytes")
        .and_then(|b| b.as_str())
        .ok_or(Rejection::Shape)?;
    let text = String::from_utf8(hex::decode(bytes).map_err(|_| Rejection::Shape)?)
        .map_err(|_| Rejection::Shape)?;
    let capsule = Capsule::from_json(&text).map_err(|_| Rejection::Shape)?;
    if change["path"].as_str() != Some(capsule_path(&capsule).as_str()) {
        return Err(Rejection::Shape);
    }
    check_capsule(&capsule, grant)?;
    let candidate = patch.prepare(
        hub,
        coglet,
        live,
        Some(&code_tree_hash(live)?),
        watermark,
        |_| Ok(()),
    )?;
    Ok(Promoted { capsule, candidate })
}
