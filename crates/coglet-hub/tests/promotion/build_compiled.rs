//! Real publication/Store custody tests. Keys below are TEST-ONLY and never
//! provision a deployment; compiled artifacts can be supplied explicitly.
#[path = "../build/signing_fixture.rs"]
mod signing_fixture;
use coglet_hub::{
    Store,
    build::{BuildRequest, Builder, CompiledInputs, Profile, Target},
};
use coglet_proto::manage_patch::code_tree_hash;
use serde_json::json;
use sha2::{Digest, Sha256};
use signing_fixture::Signing;
use std::{collections::BTreeMap, fs};
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
struct Prepared {
    root: tempfile::TempDir,
    target: Target,
    profile: Profile,
    request: BuildRequest,
    files: BTreeMap<String, String>,
}
impl Prepared {
    fn new(wasm: Vec<u8>, signing: &Signing) -> Self {
        let root = tempfile::tempdir().unwrap();
        let evidence = root.path().join("evidence");
        fs::create_dir_all(evidence.join("inputs")).unwrap();
        let mut input_pins = BTreeMap::new();
        for (name, bytes) in [
            (
                "recipe",
                b"TEST-ONLY compiler recipe and toolchain lock".as_slice(),
            ),
            ("policy", b"TEST-ONLY policy".as_slice()),
            ("transform", b"TEST-ONLY transform".as_slice()),
            ("original", wasm.as_slice()),
            ("rewritten", wasm.as_slice()),
        ] {
            let pin = hash(bytes);
            fs::write(evidence.join("inputs").join(&pin), bytes).unwrap();
            input_pins.insert(name, pin);
        }
        let input_index = serde_json::to_vec(&input_pins).unwrap();
        fs::write(evidence.join("inputs.json"), &input_index).unwrap();
        let source = "17".repeat(32);
        let manifest = json!({"version":"1.0","id":signing.provision.signed["statement"]["coglet"],
            "subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],
            "budgets":{"compute_mode":"wamr-2.4.3-fast-cumulative-v1","compute":100000000,"memory_pages":1024,
            "wall_time_us":5000000,"max_events":16,"host_bytes":1000000}});
        let record = json!({"version":"2.0","source_tree":source,"recipe_sha256":input_pins["recipe"],
            "policy_sha256":input_pins["policy"],"transform_sha256":input_pins["transform"],
            "original_sha256":hash(&wasm),"rewritten_sha256":hash(&wasm)});
        let manifest = serde_json::to_vec(&manifest).unwrap();
        let record = coglet_proto::wire::encode(&record).unwrap();
        let files: BTreeMap<String, String> = [
            ("manifest.json".into(), hex::encode(&manifest)),
            ("bin/step.wasm".into(), hex::encode(&wasm)),
            ("build/provenance.cbor".into(), hex::encode(&record)),
            (
                "face/config.json".into(),
                hex::encode(b"{\"original\":true}"),
            ),
        ]
        .into();
        for (name, raw) in &files {
            let p = root.path().join("code").join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, hex::decode(raw).unwrap()).unwrap();
        }
        let profile = Profile::reviewed_compiled(
            "compiled",
            source.clone(),
            hash(&manifest),
            hash(&wasm),
            code_tree_hash(&files).unwrap(),
            hash(&record),
            CompiledInputs {
                root: evidence,
                index_sha256: hash(&input_index),
            },
        );
        let target = Target {
            source_root: root.path().join("code"),
            coglet: signing.provision.signed["statement"]["coglet"]
                .as_str()
                .unwrap()
                .into(),
            device: signing.provision.signed["statement"]["device"]
                .as_str()
                .unwrap()
                .into(),
        };
        Self {
            root,
            target,
            profile,
            request: BuildRequest {
                source_tree: source,
                profile_id: "compiled".into(),
            },
            files,
        }
    }
    fn compile(&self) -> coglet_hub::Result<coglet_hub::build::Candidate> {
        Builder::new(self.target.clone(), self.profile.clone())?.compile(&self.request)
    }
}
fn wasm() -> Vec<u8> {
    wat::parse_str("(module (memory (export \"memory\") 1 1) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))").unwrap()
}
#[test]
fn compiled_preparation_preserves_exact_tree_but_cannot_authorize_publication() {
    let mut s = Signing::new();
    let f = Prepared::new(wasm(), &s);
    let candidate = f.compile().unwrap();
    assert_eq!(
        candidate.code_revision().unwrap(),
        code_tree_hash(&f.files).unwrap()
    );
    let invocations = candidate.signing_invocations();
    assert!(matches!(
        s.sign(candidate, || Some(100)),
        Err(coglet_hub::Error::Denied)
    ));
    assert_eq!(invocations.count(), 0);
    s.absent();
    // Self-consistent inputs (including a no-op original/output) are not gate
    // evidence. Refusal survives retry and an independent Store connection.
    let reopened = Store::open(s.root.path().join("kernel.db")).unwrap();
    assert!(
        reopened
            .build_artifact(42, &s.request.operation_id)
            .unwrap()
            .is_none()
    );
    let index: BTreeMap<String, String> =
        serde_json::from_slice(&fs::read(f.root.path().join("evidence/inputs.json")).unwrap())
            .unwrap();
    for pin in index.values() {
        assert!(reopened.build_evidence(pin).unwrap().is_none());
    }
    assert!(matches!(
        s.sign(f.compile().unwrap(), || Some(100)),
        Err(coglet_hub::Error::Denied)
    ));
    s.absent();
}
#[test]
fn compiled_installed_publication_cannot_bypass_qualification() {
    let mut s = Signing::new();
    let f = Prepared::new(wasm(), &s);
    let mut old_files = f.files.clone();
    old_files.insert("face/config.json".into(), hex::encode(b"{}"));
    let staged = coglet_hub::build::StagedCodeSnapshot {
        tree: code_tree_hash(&old_files).unwrap(),
        files: old_files,
        generation_high_water: 1,
    };
    s.request.base = Some(staged.tree.clone());
    s.request.generation = 2;
    let candidate = f.compile().unwrap();
    let invocations = candidate.signing_invocations();
    assert!(matches!(
        candidate.sign_installed_and_retain(
            &mut s.store,
            &s.request,
            &staged,
            &s.provision,
            &s.hub,
            &s.authority,
            || Some(100)
        ),
        Err(coglet_hub::Error::Denied)
    ));
    assert_eq!(invocations.count(), 0);
    s.absent();
}
#[test]
fn compiled_unqualified_publication_also_refuses_expired_delegation() {
    let mut s = Signing::new();
    let f = Prepared::new(wasm(), &s);
    let c = f.compile().unwrap();
    let invocations = c.signing_invocations();
    assert!(s.sign(c, || Some(1000)).is_err());
    assert_eq!(invocations.count(), 0);
    s.absent();
}
#[test]
fn compiled_profile_cannot_select_the_bounded_r3_wat_policy() {
    let s = Signing::new();
    let f = Prepared::new(wasm(), &s);
    let pins: serde_json::Value =
        serde_json::from_str(include_str!("../build/qualified-ci.json")).unwrap();
    let mut profile = serde_json::to_value(&f.profile).unwrap();
    profile["r3"] = json!({
        "trust": pins["trust"], "run_id": pins["run_id"], "run_attempt": pins["run_attempt"],
        // Deliberately absent: refusal must precede issuer access/CI fetch.
        "issuer_secret_file": f.root.path().join("absent-issuer"),
        "issuer": "00".repeat(32), "engine_gate_sha256": pins["engine_gates"]["x86_64"]
    });
    let profile = serde_json::from_value(profile).unwrap();
    assert!(matches!(
        Builder::new(f.target, profile),
        Err(coglet_hub::Error::Denied)
    ));
    s.absent();
}
#[test]
fn compiled_inputs_missing_changed_extra_aliased_or_bad_index_fail_before_signing() {
    let s = Signing::new();
    for name in ["recipe", "policy", "transform", "original", "rewritten"] {
        for missing in [false, true] {
            let f = Prepared::new(wasm(), &s);
            let root = f.root.path().join("evidence");
            let index: BTreeMap<String, String> =
                serde_json::from_slice(&fs::read(root.join("inputs.json")).unwrap()).unwrap();
            let path = root.join("inputs").join(&index[name]);
            if missing {
                fs::remove_file(path).unwrap();
            } else {
                fs::write(path, b"changed").unwrap();
            }
            assert!(f.compile().is_err(), "{name}, missing={missing}");
            s.absent();
        }
    }
    let f = Prepared::new(wasm(), &s);
    fs::write(f.root.path().join("evidence/extra"), b"not indexed").unwrap();
    assert!(f.compile().is_err());
    fs::remove_file(f.root.path().join("evidence/extra")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("inputs.json", f.root.path().join("evidence/alias")).unwrap();
        assert!(f.compile().is_err());
    }
    // Isolate the index-pin refusal from the filesystem faults above.
    let f = Prepared::new(wasm(), &s);
    f.compile().unwrap();
    let mut value = serde_json::to_value(&f.profile).unwrap();
    value["compiled"]["inputs"]["index_sha256"] = json!("00".repeat(32));
    let p = serde_json::from_value(value).unwrap();
    assert!(
        Builder::new(f.target, p)
            .unwrap()
            .compile(&f.request)
            .is_err()
    );
    s.absent();
}
#[test]
fn compiled_profile_refuses_changed_configs_provenance_target_and_output() {
    let s = Signing::new();
    let mut f = Prepared::new(wasm(), &s);
    fs::write(f.target.source_root.join("face/config.json"), b"{}").unwrap();
    assert!(f.compile().is_err());
    fs::write(
        f.target.source_root.join("face/config.json"),
        hex::decode(&f.files["face/config.json"]).unwrap(),
    )
    .unwrap();
    f.target.coglet = format!("coglet:{}", "00".repeat(32));
    assert!(f.compile().is_err());
    f.target.coglet = s.provision.signed["statement"]["coglet"]
        .as_str()
        .unwrap()
        .into();
    let mut value = serde_json::to_value(&f.profile).unwrap();
    for field in ["manifest_sha256", "output_sha256"] {
        let original = value[field].clone();
        value[field] = json!("00".repeat(32));
        f.profile = serde_json::from_value(value.clone()).unwrap();
        assert!(f.compile().is_err());
        value[field] = original;
    }
    value["compiled"]["provenance_sha256"] = json!("00".repeat(32));
    f.profile = serde_json::from_value(value).unwrap();
    assert!(f.compile().is_err());
}
#[test]
fn compiled_profile_rejects_re_pinned_invalid_provenance_and_non_guest_module() {
    let s = Signing::new();
    for case in ["legacy", "wrong-source", "wrong-rewritten", "non-guest"] {
        let mut f = Prepared::new(wasm(), &s);
        let mut record =
            coglet_proto::wire::decode(&hex::decode(&f.files["build/provenance.cbor"]).unwrap())
                .unwrap();
        match case {
            "legacy" => record["version"] = json!("0.1"),
            "wrong-source" => record["source_tree"] = json!("00".repeat(32)),
            "wrong-rewritten" => record["rewritten_sha256"] = json!("00".repeat(32)),
            "non-guest" => {
                let raw = wat::parse_str("(module)").unwrap();
                fs::write(f.target.source_root.join("bin/step.wasm"), &raw).unwrap();
                f.files.insert("bin/step.wasm".into(), hex::encode(&raw));
                record["rewritten_sha256"] = json!(hash(&raw));
            }
            _ => unreachable!(),
        }
        let raw = coglet_proto::wire::encode(&record).unwrap();
        fs::write(f.target.source_root.join("build/provenance.cbor"), &raw).unwrap();
        f.files
            .insert("build/provenance.cbor".into(), hex::encode(&raw));
        let mut p = serde_json::to_value(&f.profile).unwrap();
        p["compiled"]["code_tree"] = json!(code_tree_hash(&f.files).unwrap());
        p["compiled"]["provenance_sha256"] = json!(hash(&raw));
        p["output_sha256"] = json!(hash(&hex::decode(&f.files["bin/step.wasm"]).unwrap()));
        f.profile = serde_json::from_value(p).unwrap();
        assert!(f.compile().is_err(), "{case} is not admission");
    }
}

#[test]
fn compiled_profile_never_falls_back_to_integer_wat_or_aliases() {
    let s = Signing::new();
    let f = Prepared::new(wasm(), &s);
    let mut value = serde_json::to_value(&f.profile).unwrap();
    value.as_object_mut().unwrap().remove("compiled");
    let p: Profile = serde_json::from_value(value).unwrap();
    assert!(
        Builder::new(f.target.clone(), p)
            .unwrap()
            .compile(&f.request)
            .is_err()
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("config.json", f.target.source_root.join("face/alias")).unwrap();
        assert!(f.compile().is_err());
    }
}
#[test]
#[ignore = "requires actual compiled Face and browser-work artifacts; not qualification"]
fn actual_compiled_pair_preparation_does_not_authorize_signing() {
    for var in ["COGLET_FACE_WASM", "COGLET_BROWSER_WORK_WASM"] {
        let path = std::env::var_os(var).expect(var);
        let mut s = Signing::new();
        let f = Prepared::new(fs::read(path).unwrap(), &s);
        let candidate = f.compile().unwrap();
        assert_eq!(
            candidate.code_revision().unwrap(),
            code_tree_hash(&f.files).unwrap()
        );
        let invocations = candidate.signing_invocations();
        assert!(matches!(
            s.sign(candidate, || Some(100)),
            Err(coglet_hub::Error::Denied)
        ));
        assert_eq!(invocations.count(), 0);
        s.absent();
        println!("{var}: exact compiled preparation checked; unqualified signature refused");
    }
}

#[test]
#[ignore = "requires actual managed preparation; retention only, no publication qualification"]
fn actual_managed_preparation_retains_original_transform_recipe_and_output() {
    let root = std::path::PathBuf::from(
        std::env::var_os("COGLET_PREPARED_PAIR_ROOT").expect("preparation root"),
    );
    let s = Signing::new();
    for name in ["face", "browser"] {
        let root = root.join(name);
        let runtime: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("runtime.json")).unwrap()).unwrap();
        let mut files: BTreeMap<String, String> = runtime["setup"]["initial_files"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(p, b)| {
                (
                    p.strip_prefix("/code/").unwrap().to_owned(),
                    b.as_str().unwrap().to_owned(),
                )
            })
            .collect();
        let manifest = fs::read(root.join("code/manifest.json")).unwrap();
        files.insert("manifest.json".into(), hex::encode(&manifest));
        for (p, raw) in &files {
            assert_eq!(
                fs::read(root.join("code").join(p)).unwrap(),
                hex::decode(raw).unwrap()
            );
        }
        let record = fs::read(root.join("code/build/provenance.cbor")).unwrap();
        let value = coglet_proto::wire::decode(&record).unwrap();
        let source = value["source_tree"].as_str().unwrap().to_owned();
        let revision = code_tree_hash(&files).unwrap();
        let profile = Profile::reviewed_compiled(
            "actual-preparation",
            source.clone(),
            hash(&manifest),
            value["rewritten_sha256"].as_str().unwrap().to_owned(),
            revision.clone(),
            hash(&record),
            CompiledInputs {
                root: root.join("evidence"),
                index_sha256: hash(&fs::read(root.join("evidence/inputs.json")).unwrap()),
            },
        );
        let target = Target {
            source_root: root.join("code"),
            coglet: runtime["setup"]["manifest"]["id"].as_str().unwrap().into(),
            device: s.provision.signed["statement"]["device"]
                .as_str()
                .unwrap()
                .into(),
        };
        let candidate = Builder::new(target, profile)
            .unwrap()
            .compile(&BuildRequest {
                source_tree: source,
                profile_id: "actual-preparation".into(),
            })
            .unwrap();
        assert_eq!(candidate.code_revision().unwrap(), revision);
        assert_eq!(candidate.signing_invocations().count(), 0);
        println!(
            "{name}: actual producer code and retained input chain checked, no signature or qualification claimed"
        );
    }
    s.absent();
}
