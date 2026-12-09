//! Trusted-local publication builder. This is NOT an operator authorization or
//! promotion authority. Provision profiles from protected configuration, never requests.
//! The deliberately narrow integer-WAT policy admits only operator-reviewed exact
//! source, manifest and output pins. It does not qualify ADR-0003, floats, arbitrary
//! toolchains or M3 journal replay. Missing pins have no permissive fallback.
//!
//! Source is a bounded plain filesystem tree at a protected configured root (no
//! repository, checkout, hook or caller path) pinned by its exact code tree hash
//! (`source_tree`). Output is a signed ADR-0031 `manage.patch` whose resulting
//! tree carries `build/provenance.cbor` version 2.0. Initial installation uses
//! an absent base; installed publication requires an explicit protected staged
//! snapshot, never a live-status inference. Neither API reserves generations.
use crate::{Error, Result, Store};
use coglet_proto::manage_patch::{Patch, PatchError, code_tree_hash};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

mod compiled;
mod evidence;
#[cfg(feature = "optimizer-operator")]
pub mod operator;
mod process;
mod r3;
#[cfg(test)]
mod retained_tests;
mod sign_observation;
mod source;
pub use compiled::Inputs as CompiledInputs;
pub use r3::{R3Config, R3Profile};
pub use sign_observation::SigningInvocations;
const MAX_INPUT: usize = 64 * 1024;
const MAX_WASM: usize = 64 * 1024;
const MAX_SOURCE_FILES: usize = 256;
const MAX_SOURCE_BYTES: usize = 1024 * 1024;
const MAX_SOURCE_DEPTH: usize = 8;
const POLICY: &[u8] =
    b"coglet.integer-wat.exact-reviewed-output.v1;no-floats;abi-v0;no-rewrite;not-M3";
fn recipe() -> Vec<u8> {
    [
        &b"integer-WAT-v1;wat=1.263.0;wasmparser=0.245.1;guest.wat;manifest.json\n"[..],
        include_bytes!("../../../Cargo.lock"),
        &b"\nrouter-toolchain-lock\n"[..],
        include_bytes!("../../../rust-toolchain.toml"),
    ]
    .concat()
}
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn checked(rule: &str, value: &Value) -> Result<()> {
    let bytes = coglet_proto::wire::encode(value).map_err(|_| Error::Invalid)?;
    let value = coglet_types_current::decode_profile(&bytes).map_err(|_| Error::Invalid)?;
    coglet_types_current::validate(rule, &value).map_err(|_| Error::Invalid)
}
fn io<T>(r: std::io::Result<T>) -> Result<T> {
    r.map_err(|_| Error::Invalid)
}
fn checked_current(rule: &str, value: &Value) -> Result<()> {
    let bytes = coglet_proto::wire::encode(value).map_err(|_| Error::Invalid)?;
    coglet_types_current::decode(rule, &bytes)
        .map(|_| ())
        .map_err(|_| Error::Invalid)
}
fn patch_error(e: PatchError) -> Error {
    match e {
        PatchError::Conflict(_) => Error::Conflict(0),
        PatchError::Size => Error::Full,
        PatchError::Signature | PatchError::PermissionDenied(_) => Error::Denied,
        PatchError::Invalid(_) => Error::Invalid,
    }
}
fn hexed(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(path, bytes)| (path.clone(), hex::encode(bytes)))
        .collect()
}
/// Read only from opened directory custody; never re-resolve an enumerated path.
fn read_source(root: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    source::read(root)
}
fn admit_wasm(wasm: &[u8], memory_pages: u64) -> Result<()> {
    let limits = coglet_engine::Limits {
        compute_mode: "wamr.interpreter".into(),
        compute: 10000,
        memory_pages: memory_pages.try_into().map_err(|_| Error::Invalid)?,
        host_bytes: 65536,
        runtime_bytes: 16 * 1024 * 1024,
        stack_bytes: 64 * 1024,
        deadline: Instant::now() + Duration::from_secs(1),
    };
    coglet_engine::admission::admit(wasm, &limits).map_err(|_| Error::Denied)
}
/// Trusted provisioning. No request may supply a repository path or commands.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// Protected absolute directory holding the plain source files.
    pub source_root: PathBuf,
    pub coglet: String,
    pub device: String,
}
/// An operator-approved finite artifact allowlist, not a caller's qualification
/// boolean. Hashes must come from independently reviewed artifacts. This policy
/// requires ALL three pins; a mere syntactically valid build is never enough.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    id: String,
    source_sha256: String,
    manifest_sha256: String,
    output_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    r3: Option<R3Config>,
    /// Protected reviewed compiled-tree admission, never an operator payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    compiled: Option<compiled::Pins>,
}
impl Profile {
    /// Opt-in on the existing protected saga Recipe, not an untrusted request.
    pub fn r3_wat(
        id: &str,
        source_sha256: String,
        manifest_sha256: String,
        output_sha256: String,
        config: R3Config,
    ) -> Self {
        let mut profile = Self::integer_wat(id, source_sha256, manifest_sha256, output_sha256);
        profile.r3 = Some(config);
        profile
    }
    pub fn integer_wat(
        id: &str,
        source_sha256: String,
        manifest_sha256: String,
        output_sha256: String,
    ) -> Self {
        Self {
            id: id.into(),
            source_sha256,
            manifest_sha256,
            output_sha256,
            r3: None,
            compiled: None,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildRequest {
    /// Exact ADR-0035 code tree hash of the source root; never a Git object id.
    pub source_tree: String,
    pub profile_id: String,
}
pub struct Builder {
    target: Target,
    profile: Profile,
    r3: Option<R3Profile>,
}
/// Key-free compiled output; fields are private to prevent caller substitution.
pub struct Candidate {
    signing_invocations: SigningInvocations,
    target: Target,
    profile: Profile,
    request: BuildRequest,
    source: Vec<u8>,
    source_files: BTreeMap<String, Vec<u8>>,
    retained_inputs: Vec<Vec<u8>>,
    manifest: Vec<u8>,
    wasm: Vec<u8>,
    provenance: Value,
    r3: Option<r3::Built>,
    original: Vec<u8>,
    #[cfg(feature = "optimizer-operator")]
    installed_r3: Option<operator::InstalledQualification>,
}
impl Candidate {
    /// Diagnostics only; does not confer or refresh signing authority.
    pub fn signing_invocations(&self) -> SigningInvocations {
        self.signing_invocations.clone()
    }
    pub fn wasm(&self) -> &[u8] {
        &self.wasm
    }
    /// Deterministic resulting /code identity before signing. This is build
    /// output identity only, not evaluation, activation or installed-R3 proof.
    pub fn code_revision(&self) -> Result<String> {
        let policy = if self.r3.is_some() {
            coglet_transform::profile_bytes()
        } else {
            POLICY
        };
        code_tree_hash(&self.tree(policy)?).map_err(patch_error)
    }
    pub fn provenance(&self) -> &Value {
        &self.provenance
    }
}
impl Builder {
    pub fn new(target: Target, profile: Profile) -> Result<Self> {
        checked("coglet-id", &json!(target.coglet))?;
        checked("node-id", &json!(target.device))?;
        if !target.source_root.is_absolute() || profile.id.is_empty() || profile.id.len() > 128 {
            return Err(Error::Invalid);
        }
        for pin in [
            &profile.source_sha256,
            &profile.manifest_sha256,
            &profile.output_sha256,
        ] {
            checked("hub-hash", &json!(pin))?;
        }
        if let Some(pins) = &profile.compiled {
            if profile.r3.is_some() {
                return Err(Error::Denied);
            }
            checked("hub-hash", &json!(pins.code_tree))?;
            checked("hub-hash", &json!(pins.provenance_sha256))?;
            checked("hub-hash", &json!(pins.inputs.index_sha256))?;
            if !pins.inputs.root.is_absolute() {
                return Err(Error::Denied);
            }
        }
        let r3 = profile
            .r3
            .as_ref()
            .or_else(|| {
                profile
                    .compiled
                    .as_ref()
                    .and_then(|p| p.qualification.as_ref())
            })
            .map(R3Config::load)
            .transpose()?;
        Ok(Self {
            target,
            profile,
            r3,
        })
    }
    /// Trusted-local opt-in only; requests still select only the configured id.
    pub fn new_r3(target: Target, profile: Profile, r3: R3Profile) -> Result<Self> {
        let mut builder = Self::new(target, profile)?;
        builder.r3 = Some(r3);
        Ok(builder)
    }
    /// Bounded synchronous work: invoke on the service's blocking budget, never
    /// the async reactor. Reads the pinned plain source tree only; no checkout,
    /// hooks, symlinks, source build scripts, shell, ambient environment, Git
    /// executable or coglet keys.
    pub fn compile(&self, request: &BuildRequest) -> Result<Candidate> {
        checked("hub-hash", &json!(request.source_tree))?;
        if request.profile_id != self.profile.id {
            return Err(Error::Denied);
        }
        if let Some(pins) = &self.profile.compiled {
            return self.compiled_candidate(request, pins);
        }
        let source_files = read_source(&self.target.source_root)?;
        if code_tree_hash(&hexed(&source_files)).map_err(patch_error)? != request.source_tree {
            return Err(Error::Denied);
        }
        let source = source_files.get("guest.wat").ok_or(Error::Denied)?.clone();
        let manifest = source_files
            .get("manifest.json")
            .ok_or(Error::Denied)?
            .clone();
        if hash(&source) != self.profile.source_sha256
            || hash(&manifest) != self.profile.manifest_sha256
        {
            return Err(Error::Denied);
        }
        let parsed: Value = serde_json::from_slice(&manifest)?;
        // Keep router/provenance admission frozen, but publish only the current
        // ABI manifest. The old hub codec deliberately rejects ABI 1.0.
        let manifest_bytes = coglet_proto::wire::encode(&parsed).map_err(|_| Error::Invalid)?;
        coglet_types_current::decode("manifest", &manifest_bytes).map_err(|_| Error::Invalid)?;
        if self.r3.is_some()
            && (parsed["budgets"]["compute_mode"] != "wamr-2.4.3-fast-cumulative-v1"
                || parsed["budgets"]["memory_pages"]
                    .as_u64()
                    .is_none_or(|n| n > 2)
                || parsed["budgets"]["compute"]
                    .as_u64()
                    .is_none_or(|n| n < 10000))
        {
            return Err(Error::Denied);
        }
        if parsed["id"] != self.target.coglet {
            return Err(Error::Denied);
        }
        let wasm = wat::parse_bytes(&source)
            .map_err(|_| Error::Invalid)?
            .into_owned();
        if wasm.len() > MAX_WASM {
            return Err(Error::Full);
        }
        let original = wasm.clone();
        let wasm = match &self.r3 {
            Some(profile) => profile.rewrite(&original)?,
            None => original.clone(),
        };
        if wasm.len() > MAX_WASM {
            return Err(Error::Full);
        }
        let mut features = wasmparser::WasmFeatures::MUTABLE_GLOBAL
            | wasmparser::WasmFeatures::SIGN_EXTENSION
            | wasmparser::WasmFeatures::MULTI_VALUE
            | wasmparser::WasmFeatures::BULK_MEMORY
            | wasmparser::WasmFeatures::REFERENCE_TYPES;
        if self.r3.is_some() {
            features |= wasmparser::WasmFeatures::FLOATS
                | wasmparser::WasmFeatures::SATURATING_FLOAT_TO_INT;
        }
        wasmparser::Validator::new_with_features(features)
            .validate_all(&wasm)
            .map_err(|_| Error::Denied)?;
        admit_wasm(
            &wasm,
            parsed["budgets"]["memory_pages"]
                .as_u64()
                .ok_or(Error::Invalid)?,
        )?;
        // The exact-output gate is pinned by the operator independently of this
        // compilation. No builder-produced success report can authorize itself.
        if hash(&wasm) != self.profile.output_sha256 {
            return Err(Error::Denied);
        }
        let r3 = self
            .r3
            .as_ref()
            .map(|profile| profile.evidence(&source, &original, &wasm))
            .transpose()?;
        let policy = if r3.is_some() {
            coglet_transform::profile_bytes()
        } else {
            POLICY
        };
        let transform = r3
            .as_ref()
            .map(|r| r.evidence.pins.transform_artifact_sha256.clone())
            .unwrap_or_else(|| hash(include_bytes!("build.rs")));
        let provenance = json!({"version":"2.0","source_tree":request.source_tree,"recipe_sha256":hash(&recipe()),"policy_sha256":hash(policy),"transform_sha256":transform,"original_sha256":hash(&original),"rewritten_sha256":hash(&wasm)});
        checked_current("hub-build-record", &provenance)?;
        Ok(Candidate {
            signing_invocations: SigningInvocations::default(),
            target: self.target.clone(),
            profile: self.profile.clone(),
            request: request.clone(),
            source,
            source_files,
            retained_inputs: Vec::new(),
            manifest,
            wasm,
            provenance,
            original,
            r3,
            #[cfg(feature = "optimizer-operator")]
            installed_r3: None,
        })
    }
}
/// Trusted provisioning resolves this identifier to a public signed delegation.
/// The coglet private key is deliberately not an argument to ANY build API.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Delegation {
    pub id: String,
    pub signed: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignRequest {
    pub uid: u32,
    pub operation_id: String,
    pub delegation_id: String,
    /// Absent for `sign_and_retain`; for `sign_installed_and_retain`, must
    /// exactly match the separately supplied protected staged snapshot tree.
    pub base: Option<String>,
    /// Strictly positive ADR-0031 patch generation.
    pub generation: u64,
}
/// Protected trusted-local input describing the authoritative staged `/code`
/// tip, which may differ from live code. Not runtime attestation or dispatch
/// authority. The caller must supply an already reserved, greater generation.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StagedCodeSnapshot {
    pub files: BTreeMap<String, String>,
    pub tree: String,
    pub generation_high_water: u64,
}
impl StagedCodeSnapshot {
    pub(crate) fn validate(&self) -> Result<()> {
        checked("hub-hash", &json!(self.tree))?;
        if self.files.len() > 4096 {
            return Err(Error::Full);
        }
        // Bound serialization work before cloning/encoding caller-owned strings.
        let mut size = 0usize;
        for (path, bytes) in &self.files {
            size = size
                .checked_add(path.len())
                .and_then(|n| n.checked_add(bytes.len()))
                .ok_or(Error::Full)?;
            if size > 1024 * 1024 {
                return Err(Error::Full);
            }
            let parts: Vec<_> = path.split('/').collect();
            if !(1..=32).contains(&parts.len())
                || !parts.iter().all(|p| {
                    (1..=128).contains(&p.len())
                        && !matches!(*p, "." | "..")
                        && !p.eq_ignore_ascii_case(".git")
                        && p.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                })
                || !bytes.len().is_multiple_of(2)
                || !bytes
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(Error::Invalid);
            }
        }
        if serde_json::to_vec(self)?.len() > 1024 * 1024 {
            return Err(Error::Full);
        }
        if code_tree_hash(&self.files).map_err(patch_error)? != self.tree {
            return Err(Error::Conflict(0));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Artifact {
    /// Required on disk. Historical Git publications remain immutable and are
    /// never reinterpreted as filesystem patches during recovery.
    format: String,
    /// Exact core-deterministic CBOR of the signed `manage.patch` (stored in the
    /// existing `bundle` column; no Git bundle exists any more).
    #[serde(skip)]
    pub patch: Vec<u8>,
    /// The signed canonical Patch value (`revision`/`generation`/`files`/`signature`).
    pub signed: Value,
    pub provenance: Value,
    /// Reproduction references and protected pins. Reviewed compiled recipes
    /// retain the exact prepared code in the signed patch/evidence, not a claim
    /// that the router rebuilt the original compiler output.
    pub reproduction: Value,
}
impl Artifact {
    // Compiled modules are larger than the metadata cap. Their original signed
    // value is retained once in bundle, under its existing hash/size fence.
    // This explicit new format never reinterprets historical metadata.
    fn retained_metadata(&self) -> Result<Vec<u8>> {
        let mut value = serde_json::to_value(self)?;
        if self.format == "manage.patch/compiled-ref/v1" {
            value["signed"] = Value::Null;
        }
        Ok(serde_json::to_vec(&value)?)
    }
}
pub(crate) fn initialize(db: &Connection) -> Result<()> {
    evidence::initialize(db)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS build_artifacts(uid INTEGER NOT NULL,id TEXT NOT NULL,intent TEXT NOT NULL,metadata BLOB NOT NULL CHECK(length(metadata)<=1048576),bundle BLOB NOT NULL CHECK(length(bundle) BETWEEN 1 AND 67108864),bundle_sha256 TEXT NOT NULL,PRIMARY KEY(uid,id));
    CREATE TRIGGER IF NOT EXISTS build_artifacts_no_replace BEFORE INSERT ON build_artifacts WHEN EXISTS(SELECT 1 FROM build_artifacts WHERE uid=NEW.uid AND id=NEW.id) BEGIN SELECT RAISE(ABORT,'retained artifact'); END;
    CREATE TRIGGER IF NOT EXISTS build_artifacts_no_update BEFORE UPDATE ON build_artifacts BEGIN SELECT RAISE(ABORT,'immutable artifact'); END;
    CREATE TRIGGER IF NOT EXISTS build_artifacts_no_delete BEFORE DELETE ON build_artifacts BEGIN SELECT RAISE(ABORT,'retained artifact'); END;")?;
    Ok(())
}
impl Store {
    pub fn build_artifact(&self, uid: u32, id: &str) -> Result<Option<Artifact>> {
        load_artifact(&self.db, uid, id)
    }
    fn retained_build(&self, request: &SignRequest, intent: &str) -> Result<Option<Artifact>> {
        let old: Option<String> = self
            .db
            .query_row(
                "SELECT intent FROM build_artifacts WHERE uid=?1 AND id=?2",
                params![request.uid, request.operation_id],
                |r| r.get(0),
            )
            .optional()?;
        if old.as_ref().is_some_and(|old| old != intent) {
            return Err(Error::Conflict(0));
        }
        self.build_artifact(request.uid, &request.operation_id)
    }
}

/// Shared checked loader for a caller-owned sole-Store writer transaction.
pub(crate) fn load_artifact(db: &Connection, uid: u32, id: &str) -> Result<Option<Artifact>> {
    checked("correlation-id", &json!(id))?;
    let row: Option<(Vec<u8>, Vec<u8>, String)> = db
        .query_row(
            "SELECT metadata,bundle,bundle_sha256 FROM build_artifacts WHERE uid=?1 AND id=?2",
            params![uid, id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    row.map(|(meta, bundle, digest)| {
        if meta.len() > 1024 * 1024 || bundle.len() > 64 * 1024 * 1024 || hash(&bundle) != digest {
            return Err(Error::Invalid);
        }
        let mut artifact: Artifact = serde_json::from_slice(&meta)?;
        let patch = Patch::decode(&bundle).map_err(patch_error)?;
        if artifact.format == "manage.patch/compiled-ref/v1" {
            if !artifact.signed.is_null()
                || artifact.reproduction["format"] != "reviewed-compiled/v1"
                || artifact.reproduction["code_tree"] != patch.value()["revision"]
            {
                return Err(Error::Invalid);
            }
            artifact.signed = patch.value().clone();
        }
        if !matches!(
            artifact.format.as_str(),
            "manage.patch/v1" | "manage.patch/compiled-ref/v1"
        ) || artifact.signed != *patch.value()
            || artifact.provenance["version"] != "2.0"
        {
            return Err(Error::Invalid);
        }
        checked_current("hub-build-record", &artifact.provenance)?;
        artifact.patch = bundle;
        Ok(artifact)
    })
    .transpose()
}
impl Store {
    fn retain_build(
        &mut self,
        request: &SignRequest,
        intent: &str,
        blobs: &[Vec<u8>],
        make_artifact: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<Artifact>,
    ) -> Result<Artifact> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old: Option<String> = tx
            .query_row(
                "SELECT intent FROM build_artifacts WHERE uid=?1 AND id=?2",
                params![request.uid, request.operation_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old) = old {
            drop(tx);
            return if old == intent {
                self.build_artifact(request.uid, &request.operation_id)?
                    .ok_or(Error::Invalid)
            } else {
                Err(Error::Conflict(0))
            };
        }
        let artifact = make_artifact(&tx)?;
        let metadata = artifact.retained_metadata()?;
        if metadata.len() > 1024 * 1024
            || artifact.patch.is_empty()
            || artifact.patch.len() > 64 * 1024 * 1024
        {
            return Err(Error::Full);
        }
        let (count, bytes): (i64, i64) = tx.query_row(
            "SELECT count(*),coalesce(sum(length(metadata)+length(bundle)),0) FROM build_artifacts",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count < 0
            || bytes < 0
            || count >= 64
            || bytes + metadata.len() as i64 + artifact.patch.len() as i64 > 128 * 1024 * 1024
        {
            return Err(Error::Full);
        }
        let digest = hash(&artifact.patch);
        evidence::retain(&tx, blobs)?;
        tx.execute(
            "INSERT INTO build_artifacts VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                request.uid,
                request.operation_id,
                intent,
                metadata,
                artifact.patch,
                digest
            ],
        )?;
        crate::audit(
            &tx,
            json!({"method":"local.build.retain","uid":request.uid,"operation_id":request.operation_id,"patch_sha256":digest,"tree":artifact.signed["revision"],"generation":artifact.signed["generation"]}),
        )?;
        tx.commit()?;
        Ok(artifact)
    }
}
/// Sign an initial tree or the sorted differential from the explicit staged tip.
pub(crate) fn sign_patch(
    key: &iroh::SecretKey,
    coglet: &str,
    files: &BTreeMap<String, String>,
    generation: u64,
    staged: Option<&StagedCodeSnapshot>,
) -> Result<(Patch, Vec<u8>)> {
    sign_patch_checked(key, coglet, files, generation, staged, || Ok(()))
}
fn sign_patch_checked(
    key: &iroh::SecretKey,
    coglet: &str,
    files: &BTreeMap<String, String>,
    generation: u64,
    staged: Option<&StagedCodeSnapshot>,
    before_sign: impl FnOnce() -> Result<()>,
) -> Result<(Patch, Vec<u8>)> {
    let mut changes = BTreeMap::new();
    for (path, bytes) in files {
        if staged.is_none_or(|s| s.files.get(path) != Some(bytes)) {
            changes.insert(path, json!({"path":path,"bytes":bytes}));
        }
    }
    if let Some(staged) = staged {
        for path in staged.files.keys() {
            if !files.contains_key(path) {
                changes.insert(path, json!({"path":path}));
            }
        }
    }
    let changes: Vec<Value> = changes.into_values().collect();
    let revision = code_tree_hash(files).map_err(patch_error)?;
    let mut value = json!({"revision":revision,"generation":generation,"files":changes,"signature":"00".repeat(64)});
    if let Some(staged) = staged {
        value["base"] = json!(staged.tree);
    }
    let unsigned = Patch::from_value(value).map_err(patch_error)?;
    let hub = key.public().to_string();
    let preimage = unsigned.preimage(&hub, coglet).map_err(patch_error)?;
    before_sign()?;
    let signature = key.sign(&preimage);
    let mut value = unsigned.value().clone();
    value["signature"] = json!(hex::encode(signature.to_bytes()));
    let bytes = coglet_proto::wire::encode(&value).map_err(|_| Error::Invalid)?;
    let patch = Patch::decode(&bytes).map_err(patch_error)?;
    patch.verify(&hub, coglet).map_err(patch_error)?;
    Ok((patch, bytes))
}
impl Candidate {
    fn delegation(
        &self,
        provision: &Delegation,
        key: &iroh::SecretKey,
        now: Option<u64>,
    ) -> Result<()> {
        let now = now.ok_or(Error::Denied)?;
        coglet_proto::signing::delegation_methods(
            &provision.signed,
            &self.target.coglet[7..],
            Some(now),
        )
        .map_err(|_| Error::Denied)?;
        let s = &provision.signed["statement"];
        if s["hub"] != key.public().to_string()
            || s["device"] != self.target.device
            || s["coglet"] != self.target.coglet
            || !s["expires"].as_u64().is_some_and(|expires| now < expires)
            || !s["methods"]
                .as_array()
                .is_some_and(|methods| methods.contains(&json!("manage.patch")))
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
    /// The complete initial code tree (relative to `/code`) this publication
    /// would install. Deterministic; includes no router admission token, since
    /// the token binds the resulting tree hash and cannot live inside it.
    fn tree(&self, policy: &[u8]) -> Result<BTreeMap<String, String>> {
        if self.profile.compiled.is_some() {
            return Ok(hexed(&self.source_files));
        }
        let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for (path, bytes) in &self.source_files {
            files.insert(format!("source/{path}"), bytes.clone());
        }
        files.insert("manifest.json".into(), self.manifest.clone());
        files.insert("bin/step.wasm".into(), self.wasm.clone());
        // Full recipe/lock bytes remain in the build service, addressed by
        // the signed provenance digest. Duplicating them in each retained code
        // admission can exceed the frozen local producer frame even for a tiny
        // executable. Never strip files from an already retained publication.
        files.insert("build/policy.txt".into(), policy.into());
        files.insert(
            "build/provenance.cbor".into(),
            coglet_proto::wire::encode(&self.provenance).map_err(|_| Error::Invalid)?,
        );
        if let Some(r3) = &self.r3 {
            files.insert(
                "build/evidence.json".into(),
                serde_json::to_vec(&r3.manifest)?,
            );
        }
        Ok(hexed(&files))
    }
    /// Executable/provenance policy for `Patch::prepare`: the tree must carry
    /// exactly the admitted rewritten module, manifest and provenance 2.0 record.
    fn verify_tree(&self, files: &BTreeMap<String, String>) -> std::result::Result<(), PatchError> {
        let bytes = |path: &str| -> std::result::Result<Vec<u8>, PatchError> {
            hex::decode(files.get(path).ok_or(PatchError::Invalid("executable"))?)
                .map_err(|_| PatchError::Invalid("executable"))
        };
        let step = bytes("bin/step.wasm")?;
        let record = coglet_proto::wire::decode(&bytes("build/provenance.cbor")?)
            .map_err(|_| PatchError::Invalid("provenance"))?;
        if step != self.wasm
            || bytes("manifest.json")? != self.manifest
            || record != self.provenance
            || record["rewritten_sha256"] != hash(&step)
            || record["source_tree"] != self.request.source_tree
            || checked_current("hub-build-record", &record).is_err()
        {
            return Err(PatchError::Invalid("provenance"));
        }
        let pages = serde_json::from_slice::<Value>(&self.manifest)
            .ok()
            .and_then(|m| m["budgets"]["memory_pages"].as_u64())
            .ok_or(PatchError::Invalid("executable"))?;
        if self.profile.compiled.is_some() {
            compiled::admit(&step, pages)
        } else {
            admit_wasm(&step, pages)
        }
        .map_err(|_| PatchError::Invalid("executable"))
    }
    /// Return only after exact bundle/metadata/inputs and audit commit together.
    /// This is publication, NOT dispatch authorization: operator, enrollment,
    /// delegation revocation, promotion gates, ref CAS and kill switch must still
    /// be rechecked by the saga immediately before any new network effect.
    /// Bounded blocking API. Async services must invoke this under their blocking
    /// permit. The private async validator runs on this dedicated worker runtime.
    #[allow(clippy::too_many_arguments)]
    pub fn sign_and_retain(
        self,
        store: &mut Store,
        request: &SignRequest,
        provision: &Delegation,
        key: &iroh::SecretKey,
        authority: &coglet_proto::authority::Authority,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Artifact> {
        self.publish(store, request, provision, key, authority, clock, None, None)
    }
    /// Publish a differential installed-target patch from a protected staged
    /// snapshot, not a live commit. Does not reserve a generation, attest runtime
    /// state, admit promotion, or integrate dispatch/network effects. R3 installed
    /// admission is not qualified here and fails closed. Empty diffs are invalid.
    #[allow(clippy::too_many_arguments)]
    pub fn sign_installed_and_retain(
        self,
        store: &mut Store,
        request: &SignRequest,
        staged: &StagedCodeSnapshot,
        provision: &Delegation,
        key: &iroh::SecretKey,
        authority: &coglet_proto::authority::Authority,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Artifact> {
        self.publish(
            store,
            request,
            provision,
            key,
            authority,
            clock,
            Some(staged),
            None,
        )
    }
    /// Use only the immutable receiver basis retained with this exact reservation.
    /// Installed R3 additionally requires the exact native Optimizer qualification.
    /// Current delegation and the one-shot dispatch claim remain mandatory.
    #[allow(clippy::too_many_arguments)]
    pub fn sign_reserved_installed_and_retain(
        self,
        store: &mut Store,
        request: &SignRequest,
        provision: &Delegation,
        key: &iroh::SecretKey,
        authority: &coglet_proto::authority::Authority,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Artifact> {
        // Only dispatch's one-shot, audited claim can open this bridge. The
        // opaque snapshot alone is never permission to sign an abandoned ID.
        let claimed: bool = store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM promotion_dispatch_signing_v1 WHERE operation_id=?1)",
            [&request.operation_id],
            |r| r.get(0),
        )?;
        if !claimed {
            return Err(Error::Denied);
        }
        let retained = store.installed_promotion_snapshot(&request.operation_id)?;
        if retained.target != self.target.coglet
            || retained.device != self.target.device
            || retained.router != key.public().to_string()
            || retained.generation != request.generation
            || request.base.as_deref() != Some(retained.snapshot.tree.as_str())
            || provision.signed["statement"]["generation"].as_u64()
                != Some(retained.delegation_generation)
        {
            return Err(Error::Denied);
        }
        self.publish(
            store,
            request,
            provision,
            key,
            authority,
            clock,
            Some(&retained.snapshot),
            Some(&retained),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn publish(
        self,
        store: &mut Store,
        request: &SignRequest,
        provision: &Delegation,
        key: &iroh::SecretKey,
        authority: &coglet_proto::authority::Authority,
        clock: impl Fn() -> Option<u64>,
        staged: Option<&StagedCodeSnapshot>,
        reserved: Option<&crate::kernel::promotion::InstalledPromotionSnapshot>,
    ) -> Result<Artifact> {
        checked("correlation-id", &json!(request.operation_id))?;
        if request.delegation_id != provision.id || provision.id.is_empty() {
            return Err(Error::Denied);
        }
        if let Some(staged) = staged {
            // Initial R3 evidence alone never qualifies an installed patch. Only
            // native evaluation plus the receiver-owned reserved dispatch opens it.
            if self.r3.is_some() {
                if reserved.is_none() {
                    return Err(Error::Denied);
                }
                #[cfg(not(feature = "optimizer-operator"))]
                return Err(Error::Denied);
                #[cfg(feature = "optimizer-operator")]
                self.installed_r3
                    .as_ref()
                    .ok_or(Error::Denied)?
                    .check(&staged.tree, &self.code_revision()?)?;
            }
            staged.validate()?;
            if request.base.as_deref() != Some(staged.tree.as_str()) {
                return Err(Error::Conflict(0));
            }
            if request.generation <= staged.generation_high_water {
                return Err(Error::Conflict(0));
            }
        } else if request.base.is_some() {
            return Err(Error::Denied);
        }
        if request.generation == 0 {
            return Err(Error::Invalid);
        }
        // Preserve the initial intent byte-for-byte; installed intent additionally
        // binds every staged byte and its durable high-water.
        let mut intent_value = json!({"domain":"coglet/build-intent/manage.patch/v1","target":self.target,"profile":self.profile,"build":self.request,"sign":request,"delegation":provision,"hub":key.public().to_string(),"recipe":hash(&recipe()),"policy":self.provenance["policy_sha256"],"transform":self.provenance["transform_sha256"],"r3":self.r3.as_ref().map(|r| json!({"evidence":r.evidence.digest(),"issuer":hex::encode(r.issuer())}))});
        if let Some(staged) = staged {
            intent_value["domain"] = json!("coglet/build-intent/manage.patch/installed/v1");
            intent_value["staged"] = serde_json::to_value(staged)?;
            #[cfg(feature = "optimizer-operator")]
            if let Some(qualified) = &self.installed_r3 {
                intent_value["native_evaluation"] = json!(qualified.evidence_ref);
            }
        }
        let intent = hash(&serde_json::to_vec(&intent_value)?);
        if let Some(artifact) = store.retained_build(request, &intent)? {
            return Ok(artifact);
        }
        // Preparation alone is never publication permission.
        if self.profile.compiled.is_some() && self.r3.is_none() {
            return Err(Error::Denied);
        }
        self.delegation(provision, key, clock())?;
        authority.authorize_delegation(
            key.public(),
            self.target.device.parse().map_err(|_| Error::Invalid)?,
            &self.target.coglet,
            "manage.patch",
            &clock,
            provision.signed["statement"]["generation"]
                .as_u64()
                .ok_or(Error::Denied)?,
        )?;
        let recipe = recipe();
        let policy = if self.r3.is_some() {
            coglet_transform::profile_bytes()
        } else {
            POLICY
        };
        let files = self.tree(policy)?;
        #[cfg(feature = "optimizer-operator")]
        if staged.is_some() && self.r3.is_some() {
            self.installed_r3
                .as_ref()
                .ok_or(Error::Denied)?
                .check_new_publication(&files)?;
        }
        // Preflight under a disposable NON-router identity with the receiver's
        // own Patch::prepare policy (paths, revision, executable, provenance).
        // The qualified router key signs only inside the retention transaction.
        let validation_key = iroh::SecretKey::generate();
        let (preflight, _) = sign_patch(
            &validation_key,
            &self.target.coglet,
            &files,
            request.generation,
            staged,
        )?;
        let revision = preflight.value()["revision"]
            .as_str()
            .ok_or(Error::Invalid)?
            .to_owned();
        preflight
            .prepare(
                &validation_key.public().to_string(),
                &self.target.coglet,
                staged.map(|s| &s.files).unwrap_or(&BTreeMap::new()),
                staged.map(|s| s.tree.as_str()),
                staged.map_or(0, |s| s.generation_high_water),
                |c| self.verify_tree(c),
            )
            .map_err(patch_error)?;
        self.delegation(provision, key, clock())?;
        let mut blobs: Vec<Vec<u8>> = if self.profile.compiled.is_some() {
            self.source_files
                .values()
                .filter(|b| !b.is_empty())
                .cloned()
                .chain(self.retained_inputs.iter().cloned())
                .collect()
        } else {
            match &self.r3 {
                Some(r3) => r3
                    .blobs
                    .values()
                    .cloned()
                    .chain([serde_json::to_vec(&r3.manifest)?])
                    .collect(),
                None => vec![
                    recipe.clone(),
                    policy.to_vec(),
                    include_bytes!("build.rs").to_vec(),
                    self.original.clone(),
                    self.wasm.clone(),
                ],
            }
        };
        if self.profile.compiled.is_some() {
            if let Some(r3) = &self.r3 {
                blobs.extend(r3.blobs.values().cloned());
                blobs.push(serde_json::to_vec(&r3.manifest)?);
            }
        }
        store.retain_build(request, &intent, &blobs, |tx| {
            // Query the exact current binding in the SAME Store transaction.
            // Do not acquire Authority's mutex while holding the SQL writer lock.
            coglet_proto::authority::Authority::authorize_publication_in(
                tx,
                key.public(),
                self.target.device.parse().map_err(|_| Error::Invalid)?,
                &self.target.coglet,
                &provision.signed,
                &clock,
            )?;
            // The R3 issuer signs too. Recheck after the unlocked receiver wait
            // and writer acquisition, before invoking either signing authority.
            if let Some(reserved) = reserved {
                reserved.check_builder(tx, key.public(), clock().ok_or(Error::Denied)?)?;
                #[cfg(feature = "optimizer-operator")]
                if self.r3.is_some() {
                    self.installed_r3.as_ref().ok_or(Error::Denied)?.check_reservation(tx, reserved)?;
                }
            }
            let before_sign = || -> Result<()> {
                if let Some(reserved) = reserved {
                    reserved.check_builder(tx, key.public(), clock().ok_or(Error::Denied)?)?;
                    if self.r3.is_some() {
                        #[cfg(not(feature = "optimizer-operator"))]
                        return Err(Error::Denied);
                        #[cfg(feature = "optimizer-operator")]
                        self.installed_r3.as_ref().ok_or(Error::Denied)?.check_reservation(tx, reserved)?;
                    }
                }
                self.signing_invocations.record();
                Ok(())
            };
            let admission = self.r3.as_ref().map(|r3| r3.admit(&self, request, provision, key, &revision, clock().ok_or(Error::Denied)?, before_sign)).transpose()?;
            let mut reproduction = if self.profile.compiled.is_some() {
                // The signed patch retains every exact code byte. Do not
                // duplicate compiled modules into the bounded metadata record.
                json!({"format":"reviewed-compiled/v1","code_tree":self.code_revision()?,"delegation":provision,"profile":self.profile,"target":self.target,"request":self.request})
            } else if let Some(r3) = &self.r3 {
                json!({"evidence_manifest_sha256":hash(&serde_json::to_vec(&r3.manifest)?),"evidence":r3.manifest,"admission":admission,"delegation":provision,"profile":self.profile,"target":self.target,"request":self.request})
            } else {
                json!({"source":hex::encode(&self.source),"source_files":hexed(&self.source_files),"manifest":hex::encode(&self.manifest),"recipe":hex::encode(&recipe),"policy":hex::encode(POLICY),"transform":hex::encode(include_bytes!("build.rs")),"original":hex::encode(&self.original),"rewritten":hex::encode(&self.wasm),"delegation":provision,"profile":self.profile,"target":self.target,"request":self.request})
            };
            if self.profile.compiled.is_some() {
                if let Some(r3) = &self.r3 {
                    reproduction["evidence"] = r3.manifest.clone();
                    reproduction["evidence_manifest_sha256"] = json!(hash(&serde_json::to_vec(&r3.manifest)?));
                    reproduction["admission"] = json!(admission);
                }
            }
            if let Some(staged) = staged {
                reproduction["staged"] = serde_json::to_value(staged)?;
                #[cfg(feature = "optimizer-operator")]
                if let Some(qualified) = &self.installed_r3 {
                    reproduction["native_evaluation"] = json!(qualified.evidence_ref);
                }
            }
            // Both metadata and full Patch encoding are bounded BEFORE the
            // real router signs. Preflight has exactly the same encoded shape
            // and signature width; only its signature bytes differ.
            let preview = Artifact {
                format: if self.profile.compiled.is_some() { "manage.patch/compiled-ref/v1" } else { "manage.patch/v1" }.into(),
                patch: vec![],
                signed: preflight.value().clone(),
                provenance: self.provenance.clone(),
                reproduction,
            };
            if preview.retained_metadata()?.len() > 1024 * 1024 {
                return Err(Error::Full);
            }
            // The R3 check and encoding may consume time; re-sample original
            // current delegation immediately before signing under this writer.
            coglet_proto::authority::Authority::authorize_publication_in(
                tx, key.public(), self.target.device.parse().map_err(|_| Error::Invalid)?,
                &self.target.coglet, &provision.signed, &clock,
            )?;
            if let Some(reserved) = reserved {
                reserved.check_builder(tx,key.public(),clock().ok_or(Error::Denied)?)?;
                if self.r3.is_some() {
                    #[cfg(not(feature = "optimizer-operator"))]
                    return Err(Error::Denied);
                    #[cfg(feature = "optimizer-operator")]
                    self.installed_r3.as_ref().ok_or(Error::Denied)?
                        .check_reservation(tx, reserved)?;
                }
            }
            let (patch, patch_bytes) =
                sign_patch_checked(key, &self.target.coglet, &files, request.generation, staged, before_sign)?;
            if patch.value()["revision"] != revision {
                return Err(Error::Invalid);
            }
            Ok(Artifact {
                patch: patch_bytes,
                signed: patch.value().clone(),
                ..preview
            })
        })
    }
}
