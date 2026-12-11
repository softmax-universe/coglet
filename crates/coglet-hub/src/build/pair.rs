//! Trusted-local preparation for the compiled Face/browser-work deployment pair.
//! This creates protected recipes, not installation receipts or runtime authority.
use super::*;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairInput {
    pub face: MemberInput,
    pub browser: MemberInput,
    pub qualification: R3Config,
    pub output: PathBuf,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberInput {
    /// Plain compiled /code preparation. No WAL, setup or fixture is imported.
    pub code_root: PathBuf,
    /// Exact source closure, including dependency/toolchain locks and compiler recipe.
    pub source_root: PathBuf,

    pub device: String,
    pub coglet: String,
    pub profile_id: String,
    pub generation: u64,
    pub delegation: Delegation,
}
fn private_write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut file = io(std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path))?;
    io(file.write_all(bytes))?;
    io(file.sync_all())
}
fn directory(path: &Path) -> Result<()> {
    io(std::fs::DirBuilder::new().recursive(true).create(path))?;
    io(std::fs::set_permissions(
        path,
        std::fs::Permissions::from_mode(0o700),
    ))
}
fn write_tree(root: &Path, files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    for (name, bytes) in files {
        let path = root.join(name);
        directory(path.parent().ok_or(Error::Invalid)?)?;
        private_write(&path, bytes)?;
    }
    Ok(())
}
fn read_json(files: &BTreeMap<String, Vec<u8>>, name: &str) -> Result<Value> {
    Ok(serde_json::from_slice(
        files.get(name).ok_or(Error::Denied)?,
    )?)
}
/// Pair consistency is independent of authority. Runtime recovery MUST still
/// authenticate signed code history and current delegation before using it.
fn pair_binding(
    face: &BTreeMap<String, Vec<u8>>,
    browser: &BTreeMap<String, Vec<u8>>,
    face_id: &str,
    browser_id: &str,
    wasm: &[u8],
) -> Result<()> {
    let f = read_json(face, "face/work.json")?;
    let b = read_json(browser, "browser-work/config.json")?;
    let binding: coglet_runtime::browser_work::BrowserBinding =
        serde_json::from_value(b["binding"].clone())?;
    if !binding.valid()
        || face_id == browser_id
        || b["owner"] != face_id
        || binding.browser_executor != browser_id
        || binding.wasm_sha256 != hash(wasm)
        || f["browser"] != b["binding"]
        || f["executor"] != browser_id
        || f["catalog_sha256"] != binding.intent_catalog_sha256
        || f["router_source"] != b["router_source"]
        || f["speech_source"] == b["router_source"]
        || b["router_source"] == binding.browser_adapter
    {
        return Err(Error::Denied);
    }
    let identity = read_json(face, "face/identity.json")?;
    if identity["coglet"] != face_id {
        return Err(Error::Denied);
    }
    Ok(())
}
fn check_member(input: &MemberInput, files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    checked("node-id", &json!(input.device))?;
    checked("coglet-id", &json!(input.coglet))?;
    if input.generation == 0
        || input.profile_id.is_empty()
        || input.profile_id.len() > 64
        || !input
            .profile_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        || !input.code_root.is_absolute()
        || !input.source_root.is_absolute()
    {
        return Err(Error::Invalid);
    }
    let manifest = read_json(files, "manifest.json")?;
    checked_current("manifest", &manifest)?;
    if manifest["id"] != input.coglet {
        return Err(Error::Denied);
    }
    // Delegation remains unforgeable: validate its key-backed signature now;
    // the builder rechecks authority and expiry at actual signing boundaries.
    let signed = &input.delegation.signed;
    coglet_proto::signing::delegation_methods(
        signed,
        &input.coglet[7..],
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs()),
    )
    .map_err(|_| Error::Denied)?;
    if signed["statement"]["device"] != input.device {
        return Err(Error::Denied);
    }
    Ok(())
}
fn admit_member(files: &BTreeMap<String, Vec<u8>>, rewritten: &[u8]) -> Result<()> {
    let manifest = read_json(files, "manifest.json")?;
    checked_current("manifest", &manifest)?;
    compiled::admit(
        rewritten,
        manifest["budgets"]["memory_pages"]
            .as_u64()
            .ok_or(Error::Invalid)?,
    )
}
// Keep the reproduction closure beside, never inside, the closed input root.
fn retain_inputs(
    root: &Path,
    source: &BTreeMap<String, Vec<u8>>,
    inputs: &BTreeMap<&str, Vec<u8>>,
) -> Result<CompiledInputs> {
    let pins: BTreeMap<_, _> = inputs
        .iter()
        .map(|(name, bytes)| (*name, hash(bytes)))
        .collect();
    let index = serde_json::to_vec(&pins)?;
    let evidence = root.join("evidence");
    directory(&evidence.join("inputs"))?;
    write_tree(&root.join("source"), source)?;
    private_write(&evidence.join("inputs.json"), &index)?;
    // Original and rewritten may coincide; content-addressed entries are unique.
    let blobs: BTreeMap<_, _> = inputs.values().map(|b| (hash(b), b.clone())).collect();
    for (pin, bytes) in blobs {
        private_write(&evidence.join("inputs").join(pin), &bytes)?;
    }
    Ok(CompiledInputs {
        root: evidence,
        index_sha256: hash(&index),
    })
}
fn member(
    input: &MemberInput,
    mut files: BTreeMap<String, Vec<u8>>,
    wasm: Vec<u8>,
    q: &R3Profile,
    qualification: &R3Config,
    root: &Path,
) -> Result<Value> {
    let source = source::read_compiled(&input.source_root)?;
    let source_tree = code_tree_hash(&hexed(&source)).map_err(patch_error)?;
    let recipe = source.get("recipe.json").ok_or(Error::Denied)?.clone();
    if recipe.is_empty() || recipe.len() > 1024 * 1024 {
        return Err(Error::Full);
    }
    let original = files
        .insert("bin/step.wasm".into(), wasm.clone())
        .ok_or(Error::Denied)?;
    let inputs = BTreeMap::from([
        ("original", original),
        ("rewritten", wasm.clone()),
        ("recipe", recipe),
        ("policy", coglet_transform::profile_bytes().to_vec()),
        ("transform", q.transform_artifact()?),
    ]);
    let pins: BTreeMap<_, _> = inputs.iter().map(|(n, b)| (*n, hash(b))).collect();
    let record = coglet_proto::wire::encode(&json!({"version":"2.0", "source_tree":source_tree,
        "recipe_sha256":pins["recipe"],"policy_sha256":pins["policy"],
        "transform_sha256":pins["transform"],"original_sha256":pins["original"],
        "rewritten_sha256":pins["rewritten"]}))
    .map_err(|_| Error::Invalid)?;
    files.insert("build/provenance.cbor".into(), record.clone());
    let retained = retain_inputs(root, &source, &inputs)?;
    let code = root.join("code");
    write_tree(&code, &files)?;
    let profile = Profile::reviewed_compiled(
        &input.profile_id,
        source_tree.clone(),
        hash(files.get("manifest.json").ok_or(Error::Denied)?),
        hash(&wasm),
        code_tree_hash(&hexed(&files)).map_err(patch_error)?,
        hash(&record),
        retained,
    )
    .with_compiled_qualification(qualification.clone())?;
    Ok(
        json!({"target":Target { source_root:code, coglet:input.coglet.clone(), device:input.device.clone() },
        "profile":profile,"delegation":input.delegation,"generation":input.generation}),
    )
}
/// Materialize both protected recipes atomically in a NEW operator-owned root.
/// No keys, enrollment, grant mutation, runtime setup, install or start occurs.
pub fn prepare(input: PairInput) -> Result<Value> {
    if !input.output.is_absolute()
        || input.output.exists()
        || input.face.device != input.browser.device
        || input.face.delegation.signed["statement"]["hub"]
            != input.browser.delegation.signed["statement"]["hub"]
    {
        return Err(Error::Denied);
    }
    let face = source::read_compiled(&input.face.code_root)?;
    let browser = source::read_compiled(&input.browser.code_root)?;
    check_member(&input.face, &face)?;
    check_member(&input.browser, &browser)?;
    let q = input.qualification.load()?;
    let browser_wasm = q.rewrite_mode(browser.get("bin/step.wasm").ok_or(Error::Denied)?, true)?;
    let face_wasm = q.rewrite_mode(face.get("bin/step.wasm").ok_or(Error::Denied)?, true)?;
    // Preparation must not publish recipes the compiled builder cannot admit.
    // Check the exact rewritten bytes against each member's manifest budget;
    // original Rust output can contain operators removed by the R3 transform.
    admit_member(&face, &face_wasm)?;
    admit_member(&browser, &browser_wasm)?;
    // Do not silently repin operator-reviewed configuration after rewriting.
    pair_binding(
        &face,
        &browser,
        &input.face.coglet,
        &input.browser.coglet,
        &browser_wasm,
    )?;
    let parent = input.output.parent().ok_or(Error::Invalid)?;
    let stage = io(tempfile::Builder::new()
        .prefix(".compiled-pair-")
        .tempdir_in(parent))?;
    // Paths in recipes refer to the final root, not the staging directory.
    let recipes = [
        member(
            &input.face,
            face,
            face_wasm,
            &q,
            &input.qualification,
            &stage.path().join("face"),
        )?,
        member(
            &input.browser,
            browser,
            browser_wasm,
            &q,
            &input.qualification,
            &stage.path().join("browser"),
        )?,
    ];
    let mut recipes = serde_json::to_value(recipes)?;
    for recipe in recipes.as_array_mut().ok_or(Error::Invalid)? {
        for pointer in ["/target/source_root", "/profile/compiled/inputs/root"] {
            let path = PathBuf::from(
                recipe
                    .pointer(pointer)
                    .and_then(Value::as_str)
                    .ok_or(Error::Invalid)?,
            );
            let relative = path
                .strip_prefix(stage.path())
                .map_err(|_| Error::Invalid)?;
            *recipe.pointer_mut(pointer).ok_or(Error::Invalid)? =
                json!(input.output.join(relative));
        }
    }
    let result = json!({"recipes":recipes,"signed":false,"installed":false,
        "runtime_authority_installed":false});
    private_write(
        &stage.path().join("pair.json"),
        &serde_json::to_vec(&result)?,
    )?;
    // reserve without clobbering another operator's destination, then move only
    // our complete files. No successful receipt exists until final rename.
    io(std::fs::create_dir(&input.output))?;
    io(std::fs::set_permissions(
        &input.output,
        std::fs::Permissions::from_mode(0o700),
    ))?;
    for name in ["face", "browser", "pair.json"] {
        io(std::fs::rename(
            stage.path().join(name),
            input.output.join(name),
        ))?;
    }
    io(std::fs::File::open(&input.output).and_then(|f| f.sync_all()))?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pair_preflight_uses_manifest_bound_and_exact_rewritten_bytes() {
        let mut manifest: Value =
            serde_json::from_slice(include_bytes!("../../../../coglets/face/manifest.json"))
                .unwrap();
        // Same initial size/budget as the retained production failure.
        let module = |maximum: &str| {
            wat::parse_str(format!(
                r#"(module
            (memory (export "memory") 29 {maximum})
            (func (export "abi_alloc") (param i32) (result i32) i32.const 0)
            (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))"#
            ))
            .unwrap()
        };
        let mut files = BTreeMap::from([
            (
                "manifest.json".into(),
                serde_json::to_vec(&manifest).unwrap(),
            ),
            // Preflight must not accidentally admit the original instead.
            ("bin/step.wasm".into(), module("")),
        ]);
        assert!(matches!(
            admit_member(&files, &module("")),
            Err(Error::Denied)
        ));
        assert!(matches!(
            admit_member(&files, &module("257")),
            Err(Error::Denied)
        ));
        assert!(admit_member(&files, &module("256")).is_ok());
        assert!(admit_member(&files, b"not wasm").is_err());
        manifest["budgets"]["memory_pages"] = json!(28);
        files.insert(
            "manifest.json".into(),
            serde_json::to_vec(&manifest).unwrap(),
        );
        assert!(admit_member(&files, &module("256")).is_err());
        files.remove("manifest.json");
        assert!(admit_member(&files, &module("256")).is_err());
    }
    #[test]
    fn pair_retained_inputs_load_with_source_closure_outside_closed_root() {
        // TEST-ONLY bytes: exercise producer/consumer custody, not qualification.
        let root = tempfile::tempdir().unwrap();
        let source = BTreeMap::from([
            ("recipe.json".into(), b"test compiler recipe".to_vec()),
            ("Cargo.lock".into(), b"test dependency closure".to_vec()),
        ]);
        let output = b"test rewritten bytes".to_vec();
        let inputs = BTreeMap::from([
            ("original", b"test original bytes".to_vec()),
            ("rewritten", output.clone()),
            ("recipe", source["recipe.json"].clone()),
            ("policy", b"test policy".to_vec()),
            ("transform", b"test transform".to_vec()),
        ]);
        let retained = retain_inputs(root.path(), &source, &inputs).unwrap();
        let record: Value = inputs
            .iter()
            .map(|(name, bytes)| (format!("{name}_sha256"), json!(hash(bytes))))
            .collect::<serde_json::Map<_, _>>()
            .into();
        assert_eq!(retained.load(&record, &output).unwrap().len(), 6);
        assert_eq!(
            source::read_compiled(&root.path().join("source")).unwrap(),
            source
        );
        assert!(!retained.root.join("source").exists());
        // Mutation restores the reviewed failure: the consumer remains closed.
        write_tree(&retained.root.join("source"), &source).unwrap();
        assert!(matches!(
            retained.load(&record, &output),
            Err(Error::Denied)
        ));
    }
    #[test]
    fn pair_requires_exact_transformed_wasm_and_matching_face_binding() {
        let face_id = format!("coglet:{}", "1".repeat(64));
        let browser_id = format!("coglet:{}", "2".repeat(64));
        let binding = json!({"role":"browser-work/v1", "browser_executor":browser_id,
            "browser_adapter":format!("surface:{}", "3".repeat(64)), "wasm_sha256":hash(b"wasm"),
            "intent_catalog_sha256":coglet_types_current::browser_work::INTENT_PIN,
            "browser_catalog_sha256":coglet_types_current::browser_work::BROWSER_PIN,"generation":1});
        let router = format!("surface:{}", "4".repeat(64));
        let browser = BTreeMap::from([("browser-work/config.json".into(),serde_json::to_vec(&json!({
            "binding":binding,"owner":face_id,"router_source":router,"origins":["https://example.com"]})).unwrap())]);
        let mut face = BTreeMap::from([
            (
                "face/identity.json".into(),
                serde_json::to_vec(&json!({"coglet":face_id})).unwrap(),
            ),
            (
                "face/work.json".into(),
                serde_json::to_vec(&json!({"browser":binding,"executor":browser_id,
                "catalog_sha256":binding["intent_catalog_sha256"],"router_source":router,
                "speech_source":format!("surface:{}", "5".repeat(64))}))
                .unwrap(),
            ),
        ]);
        assert!(pair_binding(&face, &browser, &face_id, &browser_id, b"wasm").is_ok());
        assert!(pair_binding(&face, &browser, &face_id, &browser_id, b"changed").is_err());
        face.insert("face/identity.json".into(), b"{}".to_vec());
        assert!(pair_binding(&face, &browser, &face_id, &browser_id, b"wasm").is_err());
    }
}
