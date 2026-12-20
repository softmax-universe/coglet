#![cfg(target_os = "linux")]
#[path = "../build/fixture.rs"]
mod build_fixture;
#[path = "../build/signing_fixture.rs"]
mod signing_fixture;
use build_fixture::{Fixture, WAT, fixture_with_version};
use coglet_hub::{
    Error, Store,
    build::{Artifact, StagedCodeSnapshot},
};
use coglet_proto::manage_patch::{Patch, code_tree_hash};
use serde_json::json;
use signing_fixture::Signing;
use std::collections::BTreeMap;

fn fixture() -> Fixture {
    fixture_with_version(WAT, None, "1.0")
}
fn staged(f: &Fixture, s: &mut Signing) -> StagedCodeSnapshot {
    assert_eq!(
        build_fixture::source_tree(f.dir.path()),
        f.request.source_tree
    );
    let initial = s
        .sign(f.builder.compile(&f.request).unwrap(), || Some(100))
        .unwrap();
    let patch = Patch::decode(&initial.patch).unwrap();
    let candidate = patch
        .prepare(
            &s.hub.public().to_string(),
            s.provision.signed["statement"]["coglet"].as_str().unwrap(),
            &BTreeMap::new(),
            None,
            0,
            |_| Ok(()),
        )
        .unwrap();
    StagedCodeSnapshot {
        files: candidate.files().clone(),
        tree: candidate.revision().into(),
        generation_high_water: 1,
    }
}
fn installed(
    f: &Fixture,
    s: &mut Signing,
    base: &StagedCodeSnapshot,
) -> coglet_hub::Result<Artifact> {
    f.builder
        .compile(&f.request)
        .unwrap()
        .sign_installed_and_retain(
            &mut s.store,
            &s.request,
            base,
            &s.provision,
            &s.hub,
            &s.authority,
            || Some(100),
        )
}
fn select_update(s: &mut Signing, base: &StagedCodeSnapshot) {
    s.request.operation_id = "cd".repeat(16);
    s.request.base = Some(base.tree.clone());
    s.request.generation = 8;
}
fn with_extra(base: &StagedCodeSnapshot) -> StagedCodeSnapshot {
    let mut base = base.clone();
    base.files
        .insert("old/extra.txt".into(), hex::encode(b"staged, not live"));
    base.tree = code_tree_hash(&base.files).unwrap();
    base
}
#[test]
fn installed_diff_uses_staged_tip_deletes_extra_and_prepares_exact_tree() {
    let f = fixture();
    let mut s = Signing::new();
    let live = staged(&f, &mut s);
    let base = with_extra(&live);
    select_update(&mut s, &base);
    let a = installed(&f, &mut s, &base).unwrap();
    assert_eq!(a.signed["base"], base.tree);
    assert_eq!(a.signed["revision"], live.tree);
    assert_eq!(a.signed["generation"], 8);
    assert_eq!(a.signed["files"], json!([{"path":"old/extra.txt"}]));
    assert_eq!(
        a.reproduction["staged"],
        serde_json::to_value(&base).unwrap()
    );
    let p = Patch::decode(&a.patch).unwrap();
    let hub = s.hub.public().to_string();
    let coglet = s.provision.signed["statement"]["coglet"].as_str().unwrap();
    let result = p
        .prepare(&hub, coglet, &base.files, Some(&base.tree), 1, |_| Ok(()))
        .unwrap();
    assert_eq!(result.files(), &live.files);
    assert!(
        p.prepare(&hub, coglet, &live.files, Some(&base.tree), 1, |_| Ok(()))
            .is_err()
    );
    assert!(
        p.prepare(&hub, coglet, &base.files, Some(&live.tree), 1, |_| Ok(()))
            .is_err()
    );
    assert!(
        p.prepare(&hub, coglet, &base.files, Some(&base.tree), 8, |_| Ok(()))
            .is_err()
    );
}
#[test]
fn installed_writes_and_deletes_are_sorted_and_only_differential() {
    let f = fixture();
    let mut s = Signing::new();
    let initial = staged(&f, &mut s);
    let mut base = with_extra(&initial);
    base.files
        .insert("source/guest.wat".into(), hex::encode(b"old source"));
    base.files.remove("build/policy.txt");
    base.tree = code_tree_hash(&base.files).unwrap();
    select_update(&mut s, &base);
    let a = installed(&f, &mut s, &base).unwrap();
    let changes = a.signed["files"].as_array().unwrap();
    assert_eq!(
        changes
            .iter()
            .map(|c| c["path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["build/policy.txt", "old/extra.txt", "source/guest.wat"]
    );
    assert_eq!(changes[0]["bytes"], initial.files["build/policy.txt"]);
    assert!(changes[1].get("bytes").is_none());
    assert_eq!(changes[2]["bytes"], initial.files["source/guest.wat"]);
    let p = Patch::decode(&a.patch).unwrap();
    let out = p
        .prepare(
            &s.hub.public().to_string(),
            s.provision.signed["statement"]["coglet"].as_str().unwrap(),
            &base.files,
            Some(&base.tree),
            1,
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(out.files(), &initial.files);
}
#[test]
fn installed_rejects_bad_snapshot_generation_and_request_base_without_retention() {
    let f = fixture();
    let mut s = Signing::new();
    let initial = staged(&f, &mut s);
    let base = with_extra(&initial);
    select_update(&mut s, &base);
    for generation in [0, 1, 4] {
        let mut snapshot = base.clone();
        snapshot.generation_high_water = 4;
        s.request.generation = generation;
        assert!(installed(&f, &mut s, &snapshot).is_err());
        s.absent();
    }
    s.request.generation = 8;
    let mut bad = base.clone();
    bad.tree = "00".repeat(32);
    assert!(installed(&f, &mut s, &bad).is_err());
    s.absent();
    for (path, bytes) in [
        ("../bad", "00"),
        (".GiT/config", "00"),
        ("good", "FF"),
        ("good", "0"),
        ("good", "zz"),
    ] {
        let mut bad = base.clone();
        bad.files.insert(path.into(), bytes.into());
        assert!(installed(&f, &mut s, &bad).is_err(), "{path}/{bytes}");
        s.absent();
    }
    let mut oversized = base.clone();
    oversized
        .files
        .insert("large".into(), "00".repeat(1024 * 1024));
    assert!(matches!(
        installed(&f, &mut s, &oversized),
        Err(Error::Full)
    ));
    s.absent();
    s.request.base = None;
    assert!(installed(&f, &mut s, &base).is_err());
    s.absent();
    s.request.base = Some(initial.tree);
    assert!(installed(&f, &mut s, &base).is_err());
    s.absent();
    s.request.base = Some(base.tree.clone());
    assert!(matches!(
        s.sign(f.builder.compile(&f.request).unwrap(), || Some(100)),
        Err(Error::Denied)
    ));
    s.absent();
}
#[test]
fn installed_reopen_exact_replay_and_changed_snapshot_conflict() {
    let f = fixture();
    let mut s = Signing::new();
    let live = staged(&f, &mut s);
    let base = with_extra(&live);
    select_update(&mut s, &base);
    let a = installed(&f, &mut s, &base).unwrap();
    let path = s.root.path().join("kernel.db");
    s.store = Store::open(path).unwrap();
    assert_eq!(
        s.store
            .build_artifact(42, &s.request.operation_id)
            .unwrap()
            .unwrap(),
        a
    );
    // Retrieval is not renewed authority: exact original intent replays even at expiry.
    let replay = f
        .builder
        .compile(&f.request)
        .unwrap()
        .sign_installed_and_retain(
            &mut s.store,
            &s.request,
            &base,
            &s.provision,
            &s.hub,
            &s.authority,
            || None,
        )
        .unwrap();
    assert_eq!(replay, a);
    let mut changed = base.clone();
    changed.generation_high_water = 2;
    assert!(matches!(
        installed(&f, &mut s, &changed),
        Err(Error::Conflict(_))
    ));
    let mut changed = base.clone();
    changed
        .files
        .insert("old/extra.txt".into(), hex::encode(b"other bytes"));
    changed.tree = code_tree_hash(&changed.files).unwrap();
    s.request.base = Some(changed.tree.clone());
    assert!(matches!(
        installed(&f, &mut s, &changed),
        Err(Error::Conflict(_))
    ));
    assert_eq!(
        s.store
            .build_artifact(42, &s.request.operation_id)
            .unwrap()
            .unwrap(),
        a
    );
}
#[test]
fn installed_r3_fails_closed_without_reusing_initial_admission() {
    // DEV-ONLY CI envelope, just like the shared initial R3 fixture. This tests
    // refusal, not native qualification or a fabricated runtime proof.
    use coglet_hub::build::{Builder, Profile, R3Profile, Target};
    use coglet_transform::qualification::test_fixtures::evidence_with_tools;
    let mut f = fixture();
    let tool = |name: &str| {
        let exe = std::env::current_exe().unwrap();
        let path = exe
            .ancestors()
            .map(|p| p.join(name))
            .find(|p| p.is_file())
            .expect("parent must build production transform bins first");
        std::fs::read(path).unwrap()
    };
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.dir.path().join("manifest.json")).unwrap())
            .unwrap();
    manifest["budgets"]["compute_mode"] = json!("wamr-2.4.3-fast-cumulative-v1");
    let manifest = serde_json::to_vec(&manifest).unwrap();
    std::fs::write(f.dir.path().join("manifest.json"), &manifest).unwrap();
    f.request.source_tree = build_fixture::source_tree(f.dir.path());
    let original = wat::parse_str(WAT).unwrap();
    let output = coglet_transform::rewrite(&original, &coglet_transform::Pins::default())
        .unwrap()
        .output;
    let profile = Profile::integer_wat(
        "integer-v1",
        build_fixture::hash(WAT.as_bytes()),
        build_fixture::hash(&manifest),
        build_fixture::hash(&output),
    );
    let transform = tool("coglet-transform");
    let engine = tool("coglet-transform-gate");
    let (raw, trust) = evidence_with_tools(transform, engine.clone());
    let issuer = ed25519_dalek::SigningKey::from_bytes(&[31; 32]);
    let r3 = R3Profile::new(
        &raw,
        &trust,
        issuer.clone(),
        issuer.verifying_key().to_bytes(),
        engine.clone(),
        &build_fixture::hash(&engine),
    )
    .unwrap();
    f.builder = Builder::new_r3(
        Target {
            source_root: f.dir.path().into(),
            coglet: format!("coglet:{}", iroh::SecretKey::from_bytes(&[7; 32]).public()),
            device: iroh::SecretKey::from_bytes(&[9; 32]).public().to_string(),
        },
        profile,
        r3,
    )
    .unwrap();
    let mut s = Signing::new();
    let initial = staged(&f, &mut s);
    let base = with_extra(&initial);
    select_update(&mut s, &base);
    assert!(matches!(installed(&f, &mut s, &base), Err(Error::Denied)));
    s.absent();
}

#[test]
fn installed_empty_diff_and_exhausted_generation_fail_without_retention() {
    let f = fixture();
    let mut s = Signing::new();
    let base = staged(&f, &mut s);
    select_update(&mut s, &base);
    // Same complete candidate is not a legal empty manage.patch.
    assert!(installed(&f, &mut s, &base).is_err());
    s.absent();
    let mut exhausted = with_extra(&base);
    exhausted.generation_high_water = u64::MAX;
    s.request.base = Some(exhausted.tree.clone());
    s.request.generation = u64::MAX;
    assert!(matches!(
        installed(&f, &mut s, &exhausted),
        Err(Error::Conflict(_))
    ));
    s.absent();
}

#[test]
fn installed_combined_metadata_bound_refuses_before_retention() {
    let f = fixture();
    let mut s = Signing::new();
    let mut base = staged(&f, &mut s);
    // Valid snapshot below its own 1 MiB bound, but too large when retained
    // together with the full recipe/source/profile reproduction metadata.
    base.files
        .insert("old/large.txt".into(), "00".repeat(475_000));
    base.tree = code_tree_hash(&base.files).unwrap();
    assert!(serde_json::to_vec(&base).unwrap().len() < 1024 * 1024);
    select_update(&mut s, &base);
    assert!(matches!(installed(&f, &mut s, &base), Err(Error::Full)));
    s.absent();
}

#[test]
fn installed_authority_and_audit_failure_leave_no_artifact_or_evidence() {
    let f = fixture();
    let mut s = Signing::new();
    let live = staged(&f, &mut s);
    let base = with_extra(&live);
    select_update(&mut s, &base);
    let expired = f
        .builder
        .compile(&f.request)
        .unwrap()
        .sign_installed_and_retain(
            &mut s.store,
            &s.request,
            &base,
            &s.provision,
            &s.hub,
            &s.authority,
            || Some(1000),
        );
    assert!(expired.is_err());
    s.absent();
    let db = rusqlite::Connection::open(s.root.path().join("kernel.db")).unwrap();
    let count = |table: &str| {
        db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    let artifacts = count("build_artifacts");
    let evidence = count("build_evidence");
    db.execute_batch("CREATE TRIGGER installed_audit_failure BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    assert!(installed(&f, &mut s, &base).is_err());
    s.absent();
    assert_eq!(count("build_artifacts"), artifacts);
    assert_eq!(count("build_evidence"), evidence);
    db.execute_batch("DROP TRIGGER installed_audit_failure;")
        .unwrap();
    installed(&f, &mut s, &base).unwrap();
}
