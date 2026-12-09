//! Admission of a previously compiled, independently reviewed /code tree.
//! This runs on the canonical router using its ordinary Recipe and saga; no
//! device key, local device session, enrollment, grant or consent is created.
use super::*;

pub(super) fn admit(wasm: &[u8], pages: u64) -> Result<()> {
    coglet_engine::admission::admit(
        wasm,
        &coglet_engine::Limits {
            compute_mode: "wamr-2.4.3-fast-cumulative-v1".into(),
            compute: 100_000_000,
            memory_pages: pages.try_into().map_err(|_| Error::Invalid)?,
            host_bytes: 1_000_000,
            runtime_bytes: 33_554_432,
            stack_bytes: 262_144,
            deadline: Instant::now() + Duration::from_secs(1),
        },
    )
    .map_err(|_| Error::Denied)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pins {
    pub code_tree: String,
    pub provenance_sha256: String,
}
impl Profile {
    /// Exact immutable preparation, not a source build or qualification claim.
    /// source_tree is the original source identity carried by provenance 2.0;
    /// code_tree separately pins ALL bytes being installed, including configs.
    pub fn reviewed_compiled(
        id: &str,
        source_tree: String,
        manifest_sha256: String,
        output_sha256: String,
        code_tree: String,
        provenance_sha256: String,
    ) -> Self {
        let mut p = Self::integer_wat(id, source_tree, manifest_sha256, output_sha256);
        p.compiled = Some(Pins {
            code_tree,
            provenance_sha256,
        });
        p
    }
}
impl Builder {
    pub(super) fn compiled_candidate(
        &self,
        request: &BuildRequest,
        pins: &Pins,
    ) -> Result<Candidate> {
        if self.r3.is_some() || request.source_tree != self.profile.source_sha256 {
            return Err(Error::Denied);
        }
        let files = source::read_compiled(&self.target.source_root)?;
        if code_tree_hash(&hexed(&files)).map_err(patch_error)? != pins.code_tree {
            return Err(Error::Denied);
        }
        let manifest = files.get("manifest.json").ok_or(Error::Denied)?.clone();
        let wasm = files.get("bin/step.wasm").ok_or(Error::Denied)?.clone();
        let record = files.get("build/provenance.cbor").ok_or(Error::Denied)?;
        if hash(&manifest) != self.profile.manifest_sha256
            || hash(&wasm) != self.profile.output_sha256
            || hash(record) != pins.provenance_sha256
        {
            return Err(Error::Denied);
        }
        let parsed: Value = serde_json::from_slice(&manifest)?;
        checked_current("manifest", &parsed)?;
        let provenance = coglet_proto::wire::decode(record).map_err(|_| Error::Invalid)?;
        checked_current("hub-build-record", &provenance)?;
        if parsed["id"] != self.target.coglet
            || provenance["version"] != "2.0"
            || provenance["source_tree"] != request.source_tree
            || provenance["rewritten_sha256"] != hash(&wasm)
        {
            return Err(Error::Denied);
        }
        admit(
            &wasm,
            parsed["budgets"]["memory_pages"]
                .as_u64()
                .ok_or(Error::Invalid)?,
        )?;
        // Unlike integer-WAT, preserve original compiled provenance/configs
        // byte-for-byte. Router recipes must not relabel a Rust build as WAT.
        Ok(Candidate {
            signing_invocations: SigningInvocations::default(),
            target: self.target.clone(),
            profile: self.profile.clone(),
            request: request.clone(),
            source: Vec::new(),
            source_files: files,
            manifest,
            original: Vec::new(),
            wasm,
            provenance,
            r3: None,
            #[cfg(feature = "optimizer-operator")]
            installed_r3: None,
        })
    }
}
