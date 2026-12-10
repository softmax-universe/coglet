//! Byte-custody validation of a previously compiled /code tree.
//! Review pins alone never authorize signatures. Authenticated R3 tools and
//! their exact-output native gate qualify publication. No device key, local
//! device session, enrollment, grant or consent is created.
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
    pub inputs: Inputs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qualification: Option<R3Config>,
}
/// Protected reproduction custody, never publication permission or gate evidence.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inputs {
    pub root: PathBuf,
    pub index_sha256: String,
}
impl Inputs {
    pub(super) fn load(&self, record: &Value, output: &[u8]) -> Result<Vec<Vec<u8>>> {
        let mut files = source::read_build_inputs(&self.root)?;
        let index = files.remove("inputs.json").ok_or(Error::Denied)?;
        if hash(&index) != self.index_sha256 {
            return Err(Error::Denied);
        }
        let pins: BTreeMap<String, String> = serde_json::from_slice(&index)?;
        let names = ["original", "policy", "recipe", "rewritten", "transform"];
        if pins.len() != names.len() {
            return Err(Error::Denied);
        }
        let mut retained = vec![index];
        let mut expected = BTreeMap::new();
        for name in names {
            let pin = pins.get(name).ok_or(Error::Denied)?;
            checked("hub-hash", &json!(pin))?;
            let path = format!("inputs/{pin}");
            let bytes = files.get(&path).ok_or(Error::Denied)?;
            if bytes.is_empty()
                || hash(bytes) != *pin
                || record[format!("{name}_sha256")] != *pin
                || (name == "rewritten" && bytes != output)
            {
                return Err(Error::Denied);
            }
            expected.insert(path, ());
            retained.push(bytes.clone());
        }
        if expected.len() != files.len() || files.keys().any(|p| !expected.contains_key(p)) {
            return Err(Error::Denied);
        }
        Ok(retained)
    }
}
impl Profile {
    /// Protected CI/tool/key custody; never part of an operator request.
    pub fn with_compiled_qualification(mut self, config: R3Config) -> Result<Self> {
        self.compiled.as_mut().ok_or(Error::Denied)?.qualification = Some(config);
        Ok(self)
    }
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
        inputs: Inputs,
    ) -> Self {
        let mut p = Self::integer_wat(id, source_tree, manifest_sha256, output_sha256);
        p.compiled = Some(Pins {
            code_tree,
            provenance_sha256,
            inputs,
            qualification: None,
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
        if request.source_tree != self.profile.source_sha256 {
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
        let retained_inputs = pins.inputs.load(&provenance, &wasm)?;
        let mut original = Vec::new();
        let r3 = if let Some(qualified) = &self.r3 {
            // load() checked every provenance pin against retained bytes. The
            // policy/tool must additionally be the authenticated qualified ones.
            if retained_inputs[2] != coglet_transform::profile_bytes()
                || !qualified.matches_transform(&retained_inputs[5])
            {
                return Err(Error::Denied);
            }
            original = retained_inputs[1].clone();
            if qualified.rewrite_mode(&original, true)? != wasm {
                return Err(Error::Denied);
            }
            Some(qualified.evidence_mode(
                record,
                &original,
                &wasm,
                retained_inputs[3].clone(),
                true,
            )?)
        } else {
            None
        };
        // Unlike integer-WAT, preserve original compiled provenance/configs
        // byte-for-byte. Router recipes must not relabel a Rust build as WAT.
        Ok(Candidate {
            signing_invocations: SigningInvocations::default(),
            target: self.target.clone(),
            profile: self.profile.clone(),
            request: request.clone(),
            source: Vec::new(),
            source_files: files,
            retained_inputs,
            manifest,
            original,
            wasm,
            provenance,
            r3,
            #[cfg(feature = "optimizer-operator")]
            installed_r3: None,
        })
    }
}
