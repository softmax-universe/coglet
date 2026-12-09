//! Real publication/Store custody tests. Keys below are TEST-ONLY and never
//! provision a deployment; compiled artifacts can be supplied explicitly.
#[path = "build/signing_fixture.rs"]
mod signing_fixture;
use coglet_hub::{
    Store,
    build::{BuildRequest, Builder, Profile, Target},
};
use coglet_proto::manage_patch::{Patch, code_tree_hash};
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
        let source = "17".repeat(32);
        let manifest = json!({"version":"1.0","id":signing.provision.signed["statement"]["coglet"],
            "subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],
            "budgets":{"compute_mode":"wamr-2.4.3-fast-cumulative-v1","compute":100000000,"memory_pages":1024,
            "wall_time_us":5000000,"max_events":16,"host_bytes":1000000}});
        let record = json!({"version":"2.0","source_tree":source,"recipe_sha256":"21".repeat(32),
            "policy_sha256":"22".repeat(32),"transform_sha256":"23".repeat(32),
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
            let p = root.path().join(name);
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
        );
        let target = Target {
            source_root: root.path().to_owned(),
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
fn compiled_publication_preserves_exact_tree_and_reopens_original_receipt() {
    let mut s = Signing::new();
    let f = Prepared::new(wasm(), &s);
    let candidate = f.compile().unwrap();
    assert_eq!(
        candidate.code_revision().unwrap(),
        code_tree_hash(&f.files).unwrap()
    );
    let a = s.sign(candidate, || Some(100)).unwrap();
    let p = Patch::decode(&a.patch).unwrap();
    let prepared = p
        .prepare(
            &s.hub.public().to_string(),
            &f.target.coglet,
            &BTreeMap::new(),
            None,
            0,
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(prepared.files(), &f.files);
    assert_eq!(
        a.provenance,
        coglet_proto::wire::decode(&hex::decode(&f.files["build/provenance.cbor"]).unwrap())
            .unwrap()
    );
    let reopened = Store::open(s.root.path().join("kernel.db")).unwrap();
    assert_eq!(
        reopened
            .build_artifact(42, &s.request.operation_id)
            .unwrap()
            .unwrap(),
        a
    );
    assert_eq!(s.sign(f.compile().unwrap(), || Some(100)).unwrap(), a);
}
#[test]
fn compiled_publication_rechecks_existing_delegation_before_signing() {
    let mut s = Signing::new();
    let f = Prepared::new(wasm(), &s);
    let c = f.compile().unwrap();
    let invocations = c.signing_invocations();
    assert!(s.sign(c, || Some(1000)).is_err());
    assert_eq!(invocations.count(), 0);
    s.absent();
}
#[test]
fn compiled_profile_refuses_changed_configs_provenance_target_and_output() {
    let s = Signing::new();
    let mut f = Prepared::new(wasm(), &s);
    fs::write(f.root.path().join("face/config.json"), b"{}").unwrap();
    assert!(f.compile().is_err());
    fs::write(
        f.root.path().join("face/config.json"),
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
                fs::write(f.root.path().join("bin/step.wasm"), &raw).unwrap();
                f.files.insert("bin/step.wasm".into(), hex::encode(&raw));
                record["rewritten_sha256"] = json!(hash(&raw));
            }
            _ => unreachable!(),
        }
        let raw = coglet_proto::wire::encode(&record).unwrap();
        fs::write(f.root.path().join("build/provenance.cbor"), &raw).unwrap();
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
        std::os::unix::fs::symlink("config.json", f.root.path().join("face/alias")).unwrap();
        assert!(f.compile().is_err());
    }
}
#[test]
#[ignore = "requires actual qualified compiled Face and browser-work artifacts"]
fn actual_compiled_pair_is_admitted_signed_and_retained() {
    for var in ["COGLET_FACE_WASM", "COGLET_BROWSER_WORK_WASM"] {
        let path = std::env::var_os(var).expect(var);
        let mut s = Signing::new();
        let f = Prepared::new(fs::read(path).unwrap(), &s);
        let a = s.sign(f.compile().unwrap(), || Some(100)).unwrap();
        let p = Patch::decode(&a.patch).unwrap();
        p.verify(&s.hub.public().to_string(), &f.target.coglet)
            .unwrap();
        assert_eq!(a.signed["revision"], code_tree_hash(&f.files).unwrap());
        let reopened = Store::open(s.root.path().join("kernel.db")).unwrap();
        assert_eq!(
            reopened
                .build_artifact(42, &s.request.operation_id)
                .unwrap()
                .unwrap(),
            a
        );
        assert_eq!(s.sign(f.compile().unwrap(), || Some(100)).unwrap(), a);
        println!("{var}: {} bytes signed/retained/reopened", a.patch.len());
    }
}
