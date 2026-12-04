#![cfg(target_os = "linux")]
#[path = "build/r3.rs"]
mod r3;
use coglet_hub::{
    Error, Store,
    build::{Artifact, Builder, Candidate, Delegation, Profile, SignRequest, Target},
};
use coglet_proto::{authority::Authority, manage_patch::Patch};
use serde_json::json;
use std::{fs, process::Command};
use tempfile::TempDir;
#[path = "build/fixture.rs"]
pub mod build_fixture;
use build_fixture::{Fixture, WAT, fixture_with_version, hash, source_tree};

fn fixture() -> Fixture {
    fixture_with(WAT, None)
}
fn fixture_with(wat: &str, output_pin: Option<&str>) -> Fixture {
    fixture_with_version(wat, output_pin, "1.0")
}

struct Signing {
    root: TempDir,
    store: Store,
    authority: Authority,
    hub: iroh::SecretKey,
    provision: Delegation,
    request: SignRequest,
}
impl Signing {
    fn new() -> Self {
        let hub = iroh::SecretKey::from_bytes(&[8; 32]);
        // Coglet key exists ONLY in fixture provisioning; never passed to builder.
        let key = iroh::SecretKey::from_bytes(&[7; 32]);
        let statement = json!({"purpose":"delegation","hub":hub.public().to_string(),"coglet":format!("coglet:{}",key.public()),"device":iroh::SecretKey::from_bytes(&[9;32]).public().to_string(),"generation":1,"expires":1000,"methods":["manage.patch","hub.install","hub.start"]});
        let signature =
            key.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
        let provision = Delegation {
            id: "fixture-delegation".into(),
            signed: json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())}),
        };
        drop(key);
        let request = SignRequest {
            uid: 42,
            operation_id: "ab".repeat(16),
            delegation_id: provision.id.clone(),
            base: None,
            generation: 1,
        };
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("kernel.db");
        let store = Store::open(&database).unwrap();
        let authority = Authority::open(&database).unwrap();
        authority
            .accept_delegation(
                hub.public(),
                iroh::SecretKey::from_bytes(&[9; 32]).public(),
                provision.signed["statement"]["coglet"].as_str().unwrap(),
                &provision.signed,
                || Some(100),
            )
            .unwrap();
        Self {
            root,
            store,
            authority,
            hub,
            provision,
            request,
        }
    }
    fn sign(
        &mut self,
        candidate: Candidate,
        clock: impl Fn() -> Option<u64>,
    ) -> coglet_hub::Result<Artifact> {
        candidate.sign_and_retain(
            &mut self.store,
            &self.request,
            &self.provision,
            &self.hub,
            &self.authority,
            clock,
        )
    }
    fn absent(&self) {
        assert!(
            self.store
                .build_artifact(self.request.uid, &self.request.operation_id)
                .unwrap()
                .is_none()
        );
    }
}
#[test]
fn digest_addressed_build_evidence_roundtrip() {
    let f = fixture();
    let mut s = Signing::new();
    let candidate = f.builder.compile(&f.request).unwrap();
    let a = s.sign(candidate, || Some(100)).unwrap();
    let bytes = s
        .store
        .build_evidence(a.provenance["original_sha256"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(bytes, wat::parse_str(WAT).unwrap());

    assert_eq!(s.store.build_evidence(&"00".repeat(32)).unwrap(), None);
}
#[test]
fn compact_tree_retains_exact_recipe_in_sole_store_across_reopen() {
    let f = fixture();
    let mut s = Signing::new();
    let a = s
        .sign(f.builder.compile(&f.request).unwrap(), || Some(100))
        .unwrap();
    let recipe = hex::decode(a.reproduction["recipe"].as_str().unwrap()).unwrap();
    let digest = a.provenance["recipe_sha256"].as_str().unwrap();
    assert_eq!(hash(&recipe), digest);
    assert!(
        recipe.len() > 65536,
        "exercise real full lock/toolchain recipe"
    );
    let files = a.signed["files"].as_array().unwrap();
    assert!(
        !files.iter().any(|file| file["path"] == "build/recipe.lock"),
        "recipe custody belongs to build service, not runtime code"
    );
    assert_eq!(s.store.build_evidence(digest).unwrap().unwrap(), recipe);
    let database = s.root.path().join("kernel.db");
    drop(s.store);
    let reopened = Store::open(database).unwrap();
    assert_eq!(reopened.build_evidence(digest).unwrap().unwrap(), recipe);
    assert_eq!(
        reopened
            .build_artifact(42, &s.request.operation_id)
            .unwrap()
            .unwrap(),
        a
    );
}
#[test]
fn embedded_recipe_historical_fixture_recovers_without_compaction() {
    let f = fixture();
    let mut s = Signing::new();
    let mut historical = s
        .sign(f.builder.compile(&f.request).unwrap(), || Some(100))
        .unwrap();
    // Reconstruct the previous publication layout under fixture identities. This
    // is an explicitly labelled historical-format control, not production proof.
    let mut files: std::collections::BTreeMap<String, String> = historical.signed["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            (
                file["path"].as_str().unwrap().to_owned(),
                file["bytes"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    files.insert(
        "build/recipe.lock".into(),
        historical.reproduction["recipe"]
            .as_str()
            .unwrap()
            .to_owned(),
    );
    historical.signed["files"] = json!(
        files
            .iter()
            .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
            .collect::<Vec<_>>()
    );
    historical.signed["revision"] =
        json!(coglet_proto::manage_patch::code_tree_hash(&files).unwrap());
    let unsigned = Patch::from_value(historical.signed.clone()).unwrap();
    let coglet = s.provision.signed["statement"]["coglet"].as_str().unwrap();
    historical.signed["signature"] = json!(hex::encode(
        s.hub
            .sign(
                &unsigned
                    .preimage(&s.hub.public().to_string(), coglet)
                    .unwrap()
            )
            .to_bytes()
    ));
    historical.patch = coglet_proto::wire::encode(&historical.signed).unwrap();
    Patch::decode(&historical.patch)
        .unwrap()
        .verify(&s.hub.public().to_string(), coglet)
        .unwrap();
    let database = s.root.path().join("historical.db");
    drop(Store::open(&database).unwrap());
    let metadata = serde_json::to_vec(&historical).unwrap();
    let db = rusqlite::Connection::open(&database).unwrap();
    db.execute(
        "INSERT INTO build_artifacts VALUES(?1,?2,?3,?4,?5,?6)",
        rusqlite::params![
            42,
            s.request.operation_id,
            "historical-fixture-intent",
            metadata,
            historical.patch,
            hash(&historical.patch)
        ],
    )
    .unwrap();
    drop(db);
    let reopened = Store::open(&database).unwrap();
    assert_eq!(
        reopened
            .build_artifact(42, &s.request.operation_id)
            .unwrap()
            .unwrap(),
        historical
    );
    let db = rusqlite::Connection::open(&database).unwrap();
    let stored: (Vec<u8>, Vec<u8>) = db
        .query_row("SELECT metadata,bundle FROM build_artifacts", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(stored, (metadata, historical.patch));
}
#[test]
fn real_pinned_integer_fixture_compiles_with_exact_provenance() {
    let f = fixture();
    let artifact = f.builder.compile(&f.request).unwrap();
    assert_eq!(artifact.wasm(), wat::parse_str(WAT).unwrap());
    assert_eq!(artifact.provenance()["source_tree"], f.request.source_tree);
    assert_eq!(artifact.provenance()["version"], "2.0");
    assert!(artifact.provenance().get("source_commit").is_none());
    assert_eq!(
        artifact.provenance()["original_sha256"],
        hash(artifact.wasm())
    );
    assert_eq!(
        artifact.provenance()["rewritten_sha256"],
        hash(artifact.wasm())
    );
    assert!(
        !f.dir.path().join("bin/step.wasm").exists(),
        "source repository stays untouched"
    );
}
#[test]
fn verified_fixture_is_signed_and_restart_returns_identical_artifact() {
    if let Some(root) = std::env::var_os("COGLET_BUILD_REOPEN_FIXTURE") {
        let root = std::path::PathBuf::from(root);
        let artifact = Store::open(root.join("kernel.db"))
            .unwrap()
            .build_artifact(42, &"ab".repeat(16))
            .unwrap()
            .unwrap();
        fs::write(root.join("reopened.bundle"), &artifact.patch).unwrap();
        fs::write(
            root.join("reopened.metadata"),
            serde_json::to_vec(&artifact).unwrap(),
        )
        .unwrap();
        return;
    }
    let f = fixture();
    let mut s = Signing::new();
    let retained = s
        .sign(f.builder.compile(&f.request).unwrap(), || Some(100))
        .unwrap();
    // The artifact is a real signed ADR-0031 Patch the receiver will accept:
    // pinned router signer, absent base, strict generation, exact revision.
    let patch = Patch::decode(&retained.patch).unwrap();
    assert_eq!(patch.value(), &retained.signed);
    let coglet = s.provision.signed["statement"]["coglet"].as_str().unwrap();
    patch.verify(&s.hub.public().to_string(), coglet).unwrap();
    assert!(
        patch
            .verify(
                &s.hub.public().to_string(),
                &format!("coglet:{}", "00".repeat(32))
            )
            .is_err()
    );
    assert!(retained.signed.get("base").is_none());
    assert_eq!(retained.signed["generation"], 1);
    let candidate = patch
        .prepare(
            &s.hub.public().to_string(),
            coglet,
            &Default::default(),
            None,
            0,
            |_| Ok(()),
        )
        .unwrap();
    assert!(
        patch
            .prepare(
                &s.hub.public().to_string(),
                coglet,
                &Default::default(),
                None,
                1,
                |_| Ok(())
            )
            .is_err()
    );
    let tree = candidate.files();
    for path in [
        "bin/step.wasm",
        "manifest.json",
        "build/provenance.cbor",
        "build/policy.txt",
        "source/guest.wat",
        "source/manifest.json",
    ] {
        assert!(tree.contains_key(path), "{path}");
    }
    assert!(
        tree.keys().all(|p| !p.contains("admission")),
        "token stays outside the signed tree"
    );
    let record =
        coglet_proto::wire::decode(&hex::decode(&tree["build/provenance.cbor"]).unwrap()).unwrap();
    assert_eq!(record, retained.provenance);
    assert_eq!(record["source_tree"], f.request.source_tree);
    assert_eq!(
        record["rewritten_sha256"],
        hash(&hex::decode(&tree["bin/step.wasm"]).unwrap())
    );
    assert_eq!(candidate.revision(), retained.signed["revision"]);
    assert!(!retained.patch.is_empty());
    let database = s.root.path().join("kernel.db");
    drop(s.store);
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "verified_fixture_is_signed_and_restart_returns_identical_artifact",
            "--nocapture",
        ])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", s.root.path())
        .env("COGLET_BUILD_REOPEN_FIXTURE", s.root.path())
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{} {}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    assert_eq!(
        retained.patch,
        fs::read(s.root.path().join("reopened.bundle")).unwrap()
    );
    assert_eq!(
        serde_json::to_vec(&retained).unwrap(),
        fs::read(s.root.path().join("reopened.metadata")).unwrap()
    );
    s.store = Store::open(&database).unwrap();
    let recovered = Store::open(database)
        .unwrap()
        .build_artifact(42, &s.request.operation_id)
        .unwrap()
        .unwrap();
    assert_eq!(retained, recovered);
    for (field, input) in [
        ("recipe_sha256", "recipe"),
        ("policy_sha256", "policy"),
        ("transform_sha256", "transform"),
        ("original_sha256", "original"),
        ("rewritten_sha256", "rewritten"),
    ] {
        let bytes = hex::decode(retained.reproduction[input].as_str().unwrap()).unwrap();
        assert_eq!(retained.provenance[field], hash(&bytes), "{field}");
        assert_eq!(
            s.store
                .build_evidence(retained.provenance[field].as_str().unwrap())
                .unwrap()
                .unwrap(),
            bytes,
            "digest custody: {field}"
        );
    }
    // Identical retry returns the retained bytes even after expiry; this is
    // retrieval, never fresh signing or dispatch authority.
    assert_eq!(
        retained,
        s.sign(f.builder.compile(&f.request).unwrap(), || None)
            .unwrap()
    );
    assert!(
        s.store
            .build_artifact(43, &s.request.operation_id)
            .unwrap()
            .is_none()
    );
    s.request.generation += 1;
    assert!(matches!(
        s.sign(f.builder.compile(&f.request).unwrap(), || Some(100)),
        Err(Error::Conflict(_))
    ));
}
#[test]
fn tampered_pinned_source_and_manifest_are_denied_before_compilation() {
    for name in ["guest.wat", "manifest.json"] {
        let mut f = fixture();
        let mut bytes = fs::read(f.dir.path().join(name)).unwrap();
        bytes.push(b' ');
        fs::write(f.dir.path().join(name), bytes).unwrap();
        // Honestly re-pinned tampered tree: the exact profile pins still deny it.
        f.request.source_tree = source_tree(f.dir.path());
        assert!(
            matches!(f.builder.compile(&f.request), Err(Error::Denied)),
            "{name}"
        );
    }
}
#[test]
fn stale_wrong_or_non_plain_source_trees_are_denied() {
    let mut f = fixture();
    // Pin of a different tree (and a Git-style 40-hex oid) never selects source.
    f.request.source_tree = "00".repeat(32);
    assert!(matches!(f.builder.compile(&f.request), Err(Error::Denied)));
    f.request.source_tree = "ab".repeat(20);
    assert!(f.builder.compile(&f.request).is_err());
    // Mutating the tree after pinning is denied; nothing mutable is trusted.
    let f = fixture();
    fs::write(f.dir.path().join("extra.txt"), b"x").unwrap();
    assert!(matches!(f.builder.compile(&f.request), Err(Error::Denied)));
    // Links, repository metadata and executables-by-name never become source.
    for entry in [".git", "link"] {
        let mut f = fixture();
        if entry == ".git" {
            fs::create_dir(f.dir.path().join(".git")).unwrap();
        } else {
            std::os::unix::fs::symlink("guest.wat", f.dir.path().join(entry)).unwrap();
        }
        f.request.source_tree = "00".repeat(32);
        assert!(
            matches!(f.builder.compile(&f.request), Err(Error::Denied)),
            "{entry}"
        );
    }
}
#[test]
fn unqualified_profile_and_wrong_output_gate_pin_are_denied() {
    let mut f = fixture();
    f.request.profile_id = "caller-selected-unqualified".into();
    assert!(matches!(f.builder.compile(&f.request), Err(Error::Denied)));
    let f = fixture_with(WAT, Some(&"00".repeat(32)));
    assert!(matches!(f.builder.compile(&f.request), Err(Error::Denied)));
}
#[test]
fn pinned_float_simd_and_ambient_import_sources_remain_unqualified() {
    for addition in [
        "(func (result f32) f32.const 0)",
        "(func (result v128) v128.const i32x4 0 0 0 0)",
    ] {
        let wat = format!("{} {addition})", &WAT[..WAT.len() - 1]);
        let f = fixture_with(&wat, None);
        assert!(matches!(f.builder.compile(&f.request), Err(Error::Denied)));
    }
    let wat=WAT.replacen("(module", "(module (import \"wasi_snapshot_preview1\" \"clock_time_get\" (func (param i32 i64 i32) (result i32)))",1);
    let f = fixture_with(&wat, None);
    assert!(matches!(f.builder.compile(&f.request), Err(Error::Denied)));
}
#[test]
fn expired_unknown_and_revoked_delegations_never_retain_signed_output() {
    for variant in [
        "expiry",
        "clock-loss",
        "revoked",
        "wrong-ref",
        "tampered-delegation",
        "base-present",
        "zero-generation",
        "no-manage-patch",
    ] {
        let f = fixture();
        let mut s = Signing::new();
        match variant {
            "revoked" => s
                .authority
                .revoke_delegation(
                    s.hub.public(),
                    s.provision.signed["statement"]["coglet"].as_str().unwrap(),
                )
                .unwrap(),
            "wrong-ref" => s.request.delegation_id = "unknown".into(),
            "tampered-delegation" => s.provision.signed["statement"]["expires"] = json!(2000),
            "base-present" => s.request.base = Some("00".repeat(32)),
            "zero-generation" => s.request.generation = 0,
            "no-manage-patch" => {
                // A delegation that lacks manage.patch cannot publish.
                let hub = s.hub.public();
                let coglet = s.provision.signed["statement"]["coglet"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                let key = iroh::SecretKey::from_bytes(&[7; 32]);
                let mut statement = s.provision.signed["statement"].clone();
                statement["methods"] = json!(["hub.install", "hub.start"]);
                statement["generation"] = json!(2);
                let signature =
                    key.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
                s.provision.signed = json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())});
                s.authority
                    .replace_delegation(
                        hub,
                        iroh::SecretKey::from_bytes(&[9; 32]).public(),
                        &coglet,
                        &s.provision.signed,
                        || Some(100),
                    )
                    .unwrap();
            }
            _ => {}
        }
        let now = match variant {
            "expiry" => Some(1000),
            "clock-loss" => None,
            _ => Some(100),
        };
        assert!(
            s.sign(f.builder.compile(&f.request).unwrap(), || now)
                .is_err(),
            "{variant}"
        );
        s.absent();
    }
}
#[test]
fn current_generation_delegation_requires_manage_patch_method() {
    for authorized in [false, true] {
        let f = fixture();
        let mut s = Signing::new();
        let key = iroh::SecretKey::from_bytes(&[7; 32]);
        let mut statement = s.provision.signed["statement"].clone();
        statement["generation"] = json!(2);
        statement["methods"] = if authorized {
            json!(["manage.patch", "hub.install", "hub.start"])
        } else {
            json!(["hub.install", "hub.start"])
        };
        let signature =
            key.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
        s.provision.signed = json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())});
        s.authority
            .replace_delegation(
                s.hub.public(),
                iroh::SecretKey::from_bytes(&[9; 32]).public(),
                s.provision.signed["statement"]["coglet"].as_str().unwrap(),
                &s.provision.signed,
                || Some(100),
            )
            .unwrap();
        let result = s.sign(f.builder.compile(&f.request).unwrap(), || Some(100));
        if authorized {
            assert!(
                result.is_ok(),
                "otherwise identical current-generation positive control: {result:?}"
            );
        } else {
            assert!(
                matches!(result, Err(Error::Denied)),
                "missing method, not stale delegation: {result:?}"
            );
            s.absent();
        }
    }
}
#[test]
fn delegation_revocation_during_validation_is_rechecked_before_router_signing() {
    let f = fixture();
    let mut s = Signing::new();
    let authority = s.authority.clone();
    let hub = s.hub.public();
    let coglet = s.provision.signed["statement"]["coglet"]
        .as_str()
        .unwrap()
        .to_owned();
    let calls = std::cell::Cell::new(0);
    assert!(
        s.sign(f.builder.compile(&f.request).unwrap(), || {
            let call = calls.get() + 1;
            calls.set(call);
            if call == 3 {
                authority.revoke_delegation(hub, &coglet).unwrap();
            }
            Some(100)
        })
        .is_err()
    );
    assert_eq!(calls.get(), 3);
    s.absent();
}
#[test]
fn final_publication_authority_is_checked_inside_retention_transaction() {
    let f = fixture();
    let mut s = Signing::new();
    let database = s.root.path().join("kernel.db");
    let calls = std::cell::Cell::new(0);
    let fenced = std::cell::Cell::new(false);
    s.sign(f.builder.compile(&f.request).unwrap(), || {
        let call = calls.get() + 1;
        calls.set(call);
        if call >= 3 {
            let probe = rusqlite::Connection::open(&database).unwrap();
            probe.busy_timeout(std::time::Duration::ZERO).unwrap();
            let blocked = probe.execute_batch("BEGIN IMMEDIATE").is_err();
            if !blocked {
                probe.execute_batch("ROLLBACK").unwrap();
            }
            fenced.set(blocked);
        }
        Some(100)
    })
    .unwrap();
    assert!(
        fenced.get(),
        "final authority sampling must hold the Store write fence"
    );
}
#[test]
fn key_isolation_source_scripts_and_repository_hooks_cannot_run() {
    let mut f = fixture();
    let mut s = Signing::new();
    let marker = s.root.path().join("leaked-key");
    let script = format!("#!/bin/sh\nprintf leaked > '{}'\n", marker.display());
    // This executable is malicious fixture source, not a trusted build recipe.
    fs::write(f.dir.path().join("build.sh"), &script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(
        f.dir.path().join("build.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    // The script is pinned as inert source data only.
    f.request.source_tree = source_tree(f.dir.path());
    let artifact = s
        .sign(f.builder.compile(&f.request).unwrap(), || Some(100))
        .unwrap();
    assert!(!marker.exists(), "no source scripts execute");
    // Publication holds only public delegation bytes, never the coglet secret.
    assert!(artifact.reproduction["delegation"]["signed"]["signature"].is_string());
    let coglet_secret = hex::encode([7u8; 32]);
    assert!(
        !serde_json::to_string(&artifact.reproduction)
            .unwrap()
            .contains(&coglet_secret)
    );
    assert!(
        !artifact
            .patch
            .windows(coglet_secret.len())
            .any(|w| w == coglet_secret.as_bytes())
    );
}
#[test]
fn retained_artifact_cannot_be_replaced_with_sql_replace() {
    let f = fixture();
    let mut s = Signing::new();
    let artifact = s
        .sign(f.builder.compile(&f.request).unwrap(), || Some(100))
        .unwrap();
    let db = rusqlite::Connection::open(s.root.path().join("kernel.db")).unwrap();
    let result=db.execute("INSERT OR REPLACE INTO build_artifacts SELECT uid,id,intent,metadata,bundle,bundle_sha256 FROM build_artifacts",[]);
    assert!(
        result.is_err(),
        "REPLACE must not delete and replace retained custody"
    );
    assert_eq!(
        artifact,
        s.store
            .build_artifact(42, &s.request.operation_id)
            .unwrap()
            .unwrap()
    );
}
#[test]
fn artifact_capacity_refuses_new_custody_without_evicting_retained_bytes() {
    let f = fixture();
    let mut s = Signing::new();
    let first = s
        .sign(f.builder.compile(&f.request).unwrap(), || Some(100))
        .unwrap();
    let first_id = s.request.operation_id.clone();
    for index in 0..63 {
        s.request.operation_id = format!("{index:032x}");
        s.sign(f.builder.compile(&f.request).unwrap(), || Some(100))
            .unwrap();
    }
    s.request.operation_id = "cd".repeat(16);
    assert!(matches!(
        s.sign(f.builder.compile(&f.request).unwrap(), || Some(100)),
        Err(Error::Full)
    ));
    s.absent();
    assert_eq!(
        first,
        s.store.build_artifact(42, &first_id).unwrap().unwrap()
    );
}
#[test]
fn encoded_metadata_capacity_refuses_before_retention_and_can_retry() {
    let mut f = fixture();
    let mut s = Signing::new();
    for n in 0..6 {
        fs::write(
            f.dir.path().join(format!("extra{n}.txt")),
            vec![b'x'; 60_000],
        )
        .unwrap();
    }
    f.request.source_tree = source_tree(f.dir.path());
    assert!(matches!(
        s.sign(f.builder.compile(&f.request).unwrap(), || Some(100)),
        Err(Error::Full)
    ));
    s.absent();
    // The finite metadata envelope, not the raw-source budget, is the final
    // publication limit. No immutable operation ID or artifact was consumed.
    for n in 0..6 {
        fs::remove_file(f.dir.path().join(format!("extra{n}.txt"))).unwrap();
    }
    f.request.source_tree = source_tree(f.dir.path());
    s.sign(f.builder.compile(&f.request).unwrap(), || Some(100))
        .unwrap();
}
#[test]
fn artifact_and_audit_rollback_together_then_exact_retry_succeeds() {
    let f = fixture();
    let mut s = Signing::new();
    let db = rusqlite::Connection::open(s.root.path().join("kernel.db")).unwrap();
    db.execute_batch("CREATE TRIGGER injected_build_audit_failure BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
    assert!(matches!(
        s.sign(f.builder.compile(&f.request).unwrap(), || Some(100)),
        Err(Error::Storage(_))
    ));
    s.absent();
    assert_eq!(
        db.query_row("SELECT count(*) FROM build_evidence", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0,
        "audit failure rolls back recipe and all evidence too"
    );
    db.execute_batch("DROP TRIGGER injected_build_audit_failure;")
        .unwrap();
    let artifact = s
        .sign(f.builder.compile(&f.request).unwrap(), || Some(100))
        .unwrap();
    assert_eq!(
        artifact,
        s.store
            .build_artifact(42, &s.request.operation_id)
            .unwrap()
            .unwrap()
    );
}
