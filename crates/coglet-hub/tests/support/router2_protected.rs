//! Opt-in real protected publication in the receiving router's sole Store.
//! This is composition proof, not the neutral full hub acceptance gate or hosted
//! paired-native replay. Never call the dev-only installed-publication helper.
use super::*;
use coglet_hub::{Store, build::R3Config};
use coglet_proto::{authority::Scope, manage_patch::Patch};
use std::{io::Write, os::unix::fs::OpenOptionsExt};
#[path = "router2_publication_refusal.rs"]
mod refusals;
#[path = "../../../coglet-mock/examples/support/router2_sql_snapshot.rs"]
mod sql;
pub use refusals::{baseline, verify_refusal};
#[path = "router2_publication_device.rs"]
mod device;
#[path = "../build/r3_guest.rs"]
mod observable_guest;
#[path = "router2_publication_replay.rs"]
mod replay;
pub fn guest() -> String {
    if rewrite_failure() || gate_failure() {
        failure_guest(rewrite_failure())
    } else {
        observable_guest::wat()
    }
}
fn failure_guest(rewrite: bool) -> String {
    let source = observable_guest::wat();
    if rewrite {
        // Valid core Wasm, forbidden by the qualified transform profile.
        // Keep the observable body so missing ABI exports cannot mask it.
        source.replacen("(memory", "(func $init) (start $init) (memory", 1)
    } else {
        source.replace(
            "local.get $step i64.const 2 i64.eq if unreachable end",
            "local.get $step i64.const 0 i64.eq if unreachable end",
        )
    }
}
pub fn rewrite_failure() -> bool {
    std::env::var(CHILD)
        .unwrap_or_default()
        .ends_with("_rewrite_failure")
}
pub fn gate_failure() -> bool {
    std::env::var(CHILD)
        .unwrap_or_default()
        .ends_with("_gate_failure")
}

#[test]
fn observable_source_matches_neutral_request_tree() {
    let root = tempfile::tempdir().unwrap();
    let target = format!("coglet:{}", SecretKey::from_bytes(&[73; 32]).public());
    let manifest = json!({"version":"1.0","id":target,
        "subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],
        "budgets":{"compute":10000,"compute_mode":"wamr-2.4.3-fast-cumulative-v1",
        "memory_pages":2,"wall_time_us":5_000_000,"max_events":16,"host_bytes":65536}});
    std::fs::write(root.path().join("guest.wat"), guest()).unwrap();
    std::fs::write(
        root.path().join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let tree = source_tree(root.path());
    for raw in [
        include_str!("../../../../conformance/hub2-publication/protected-initial-deploy.json"),
        include_str!("../../../../conformance/hub2-publication/protected-source-substitution.json"),
        include_str!(
            "../../../../conformance/hub2-publication/protected-output-pin-substitution.json"
        ),
    ] {
        let case: Value = serde_json::from_str(raw).unwrap();
        assert_eq!(case["steps"][0]["send"]["params"]["source_tree"], tree);
    }
}

#[test]
fn failure_sources_match_neutral_request_trees() {
    let target = format!("coglet:{}", SecretKey::from_bytes(&[73; 32]).public());
    let manifest = json!({"version":"1.0","id":target,
        "subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],
        "budgets":{"compute":10000,"compute_mode":"wamr-2.4.3-fast-cumulative-v1",
        "memory_pages":2,"wall_time_us":5_000_000,"max_events":16,"host_bytes":65536}});
    for (rewrite, raw) in [
        (
            true,
            include_str!("../../../../conformance/hub2-publication/protected-rewrite-failure.json"),
        ),
        (
            false,
            include_str!("../../../../conformance/hub2-publication/protected-gate-failure.json"),
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let source = failure_guest(rewrite);
        let original = wat::parse_str(&source).unwrap();
        wasmparser::Validator::new()
            .validate_all(&original)
            .unwrap();
        let result = coglet_transform::rewrite(&original, &coglet_transform::Pins::default());
        if rewrite {
            assert_eq!(
                result.unwrap_err(),
                coglet_transform::Refuse::Unsupported("start")
            );
        } else {
            let output = result.unwrap().output;
            assert_ne!(original, output);
        }
        std::fs::write(root.path().join("guest.wat"), source).unwrap();
        std::fs::write(
            root.path().join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let case: Value = serde_json::from_str(raw).unwrap();
        assert_eq!(
            case["steps"][0]["send"]["params"]["source_tree"],
            source_tree(root.path())
        );
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reference_protected_publication_native_deploy_and_retry() {
    run_fixture(
        "protected::reference_protected_publication_native_deploy_and_retry",
        "reference",
    )
    .await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mock_protected_publication_native_deploy_and_retry() {
    run_fixture(
        "protected::mock_protected_publication_native_deploy_and_retry",
        "mock",
    )
    .await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reference_protected_source_substitution() {
    run_fixture(
        "protected::reference_protected_source_substitution",
        "reference",
    )
    .await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mock_protected_source_substitution() {
    run_fixture("protected::mock_protected_source_substitution", "mock").await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reference_protected_output_pin_substitution() {
    run_fixture(
        "protected::reference_protected_output_pin_substitution",
        "reference",
    )
    .await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mock_protected_output_pin_substitution() {
    run_fixture("protected::mock_protected_output_pin_substitution", "mock").await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reference_protected_rewrite_failure() {
    run_fixture(
        "protected::reference_protected_rewrite_failure",
        "reference",
    )
    .await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mock_protected_rewrite_failure() {
    run_fixture("protected::mock_protected_rewrite_failure", "mock").await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reference_protected_gate_failure() {
    run_fixture("protected::reference_protected_gate_failure", "reference").await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mock_protected_gate_failure() {
    run_fixture("protected::mock_protected_gate_failure", "mock").await;
}
/// Finite recovery driver, not production Service::run retry qualification.
/// Socket admission and every Builder/Session/Store call remain real.
pub async fn bounded_passes(
    router: &Backend,
    executor: &Executor,
    provisioning: &Provisioning,
    deploy: &Value,
) {
    tokio::time::timeout(Duration::from_secs(115), async {
        let request = loop {
            let pending = router
                .kernel()
                .saga_pending(provisioning.uid)
                .await
                .unwrap();
            if !pending.is_empty() {
                assert_eq!(pending.len(), 1);
                assert_eq!(pending[0].value()["operation_id"], deploy["operation_id"]);
                break pending[0].clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let device = deploy["params"]["device"].as_str().unwrap();
        let peer = coglet_hub::operator::PeerIdentity {
            uid: provisioning.uid,
            gid: None,
            pid: None,
        };
        for _ in 0..2 {
            let session = router.session(device.parse().unwrap()).await.unwrap();
            let result = router
                .kernel()
                .saga_pass(
                    peer,
                    request.clone(),
                    provisioning.clone(),
                    executor.clone(),
                    BTreeMap::from([(device.to_owned(), session)]),
                )
                .await;
            assert!(matches!(result, Err(coglet_hub::Error::Full)), "{result:?}");
        }
        // Public diagnostics, no synthesized response or producer state writes.
        std::fs::write(
            std::path::PathBuf::from(std::env::var_os(ROOT).unwrap()).join("bounded-attempts.json"),
            br#"{"attempts":2,"error":"Full","automatic_executor":"retired-before-admission"}"#,
        )
        .unwrap();
    })
    .await
    .expect("bounded real build attempts; failure reaps isolated child");
}
pub fn refusal() -> bool {
    let test = std::env::var(CHILD).unwrap();
    test.ends_with("_source_substitution")
        || test.ends_with("_output_pin_substitution")
        || rewrite_failure()
        || gate_failure()
}
fn pins() -> Value {
    serde_json::from_str(include_str!("../build/qualified-ci.json")).unwrap()
}
pub fn profile(root: &Path, source: &str, manifest: &[u8]) -> Profile {
    let pins = pins();
    let mut trust: coglet_transform::TrustRoot =
        serde_json::from_value(pins["trust"].clone()).unwrap();
    if let Some(client) = std::env::var_os("COGLET_R3_GITHUB_CLIENT") {
        trust.github_client = client.into();
    }
    // Protected configuration lives outside source; the builder receives no
    // coglet private key. This issuer is not the router's patch signing key.
    let issuer = ed25519_dalek::SigningKey::from_bytes(&SecretKey::generate().to_bytes());
    let path = root.join("issuer.secret");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    file.write_all(&issuer.to_bytes()).unwrap();
    drop(file);
    let original = wat::parse_str(source).unwrap();
    let rewritten = coglet_transform::rewrite(&original, &coglet_transform::Pins::default());
    let output = if rewrite_failure() {
        wasmparser::Validator::new()
            .validate_all(&original)
            .unwrap();
        assert_eq!(
            rewritten.unwrap_err(),
            coglet_transform::Refuse::Unsupported("start")
        );
        // No output exists. This configured digest is only syntactically valid;
        // syscall proof must establish actual rewrite rejection before its check.
        None
    } else {
        let output = rewritten.unwrap().output;
        assert_ne!(original, output, "fixture must actually rewrite");
        std::fs::write(root.join("fixture-rewritten.wasm"), &output).unwrap();
        Some(output)
    };
    std::fs::write(root.join("fixture-original.wasm"), &original).unwrap();
    let expected_output = if std::env::var(CHILD)
        .unwrap()
        .ends_with("_output_pin_substitution")
    {
        // Valid digest syntax, deliberately not the independently computed
        // rewritten bytes. Acquisition/transform still run normally.
        let wrong = hash(b"not the qualified rewritten output");
        assert_ne!(wrong, hash(output.as_ref().unwrap()));
        wrong
    } else {
        output
            .as_ref()
            .map(|b| hash(b))
            .unwrap_or_else(|| hash(b"no rewritten output"))
    };
    std::fs::write(
        root.join("publication-pins.json"),
        serde_json::to_vec(&json!({
            "source_sha256":hash(source.as_bytes()), "manifest_sha256":hash(manifest),
            "original_sha256":hash(&original), "rewritten_sha256":output.as_ref().map(|b| hash(b)),
            "configured_output_sha256":expected_output
        }))
        .unwrap(),
    )
    .unwrap();
    Profile::r3_wat(
        "fixture",
        hash(source.as_bytes()),
        hash(manifest),
        expected_output,
        R3Config {
            trust,
            run_id: pins["run_id"].as_u64().unwrap(),
            run_attempt: pins["run_attempt"].as_u64().unwrap(),
            issuer_secret_file: path,
            issuer: hex::encode(issuer.verifying_key().as_bytes()),
            engine_gate_sha256: pins["engine_gates"]["x86_64"].as_str().unwrap().into(),
        },
    )
}
#[allow(clippy::too_many_arguments)]
pub async fn verify(
    router: &Backend,
    handler: &DeviceHandler,
    root: &Path,
    uid: u32,
    deploy: &Value,
    result: &Value,
    observed: &LoseAck,
    session: &Session,
) {
    let id = deploy["operation_id"].as_str().unwrap();
    let target = deploy["params"]["target"].as_str().unwrap();
    let hub = SecretKey::from_bytes(&[2; 32]).public();
    let store = Store::open(router.state_path().join("kernel.db")).unwrap();
    let artifact = store.build_artifact(uid, id).unwrap().unwrap();
    let expected_audit = json!({"method":"local.build.retain","uid":uid,"operation_id":id,
        "patch_sha256":hash(&artifact.patch),"tree":artifact.signed["revision"],"generation":1});
    let build_audit = |s: &Store| {
        s.audit()
            .unwrap()
            .into_iter()
            .filter(|r| r["method"] == "local.build.retain" && r["operation_id"] == id)
            .collect::<Vec<_>>()
    };
    assert_eq!(build_audit(&store), vec![expected_audit.clone()]);
    let patch = Patch::decode(&artifact.patch).unwrap();
    assert_eq!(patch.value(), &artifact.signed);
    patch.verify(&hub.to_string(), target).unwrap();
    assert!(artifact.signed.get("base").is_none());
    assert_eq!(artifact.signed["generation"], 1);
    assert_eq!(artifact.reproduction["target"]["coglet"], target);
    assert_eq!(
        artifact.reproduction["target"]["device"],
        deploy["params"]["device"]
    );
    assert_eq!(
        artifact.reproduction["request"]["source_tree"],
        deploy["params"]["source_tree"]
    );
    assert_eq!(artifact.reproduction["request"]["profile_id"], "fixture");
    let evidence = &artifact.reproduction["evidence"];
    let pins = pins();
    for field in ["run_id", "run_attempt"] {
        assert_eq!(evidence["ci"][field], pins[field]);
    }
    assert_eq!(evidence["ci"]["head_sha"], pins["trust"]["head_sha"]);
    let export = root.join("publication");
    std::fs::create_dir(&export).unwrap();
    let blobs = export.join("evidence");
    std::fs::create_dir(&blobs).unwrap();
    let mut inputs = BTreeMap::new();
    for (name, digest) in evidence["blobs"].as_object().unwrap() {
        let digest = digest.as_str().unwrap();
        let bytes = store
            .build_evidence(digest)
            .unwrap()
            .expect("retained public evidence");
        assert_eq!(hash(&bytes), digest, "{name}");
        std::fs::write(blobs.join(digest), &bytes).unwrap();
        inputs.insert(name.clone(), bytes);
    }
    for (name, pin) in pins["trust"]["artifacts"].as_object().unwrap() {
        assert_eq!(
            hash(&inputs[&format!("artifact/{name}.zip")]),
            pin["archive_sha256"]
        );
    }
    assert_ne!(inputs["original"], inputs["rewritten"]);
    assert_eq!(
        inputs["source"],
        std::fs::read(root.join("source/guest.wat")).unwrap()
    );
    assert_eq!(
        evidence["gates"]["output_sha256"],
        hash(&inputs["rewritten"])
    );
    assert_eq!(
        evidence["gates"]["compute_mode"],
        "wamr-2.4.3-fast-cumulative-v1"
    );
    assert_eq!(evidence["gates"]["exact_output"], true);
    for (field, name) in [
        ("source_tree", ""),
        ("original_sha256", "original"),
        ("rewritten_sha256", "rewritten"),
        ("policy_sha256", "policy"),
    ] {
        if name.is_empty() {
            assert_eq!(artifact.provenance[field], deploy["params"][field]);
        } else {
            assert_eq!(artifact.provenance[field], hash(&inputs[name]));
        }
    }
    let manifest_digest = artifact.reproduction["evidence_manifest_sha256"]
        .as_str()
        .unwrap();
    let manifest_bytes = store.build_evidence(manifest_digest).unwrap().unwrap();
    assert_eq!(hash(&manifest_bytes), manifest_digest);
    assert_eq!(
        serde_json::from_slice::<Value>(&manifest_bytes).unwrap(),
        *evidence
    );
    let db = rusqlite::Connection::open_with_flags(
        router.state_path().join("kernel.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let progress: String = db
        .query_row(
            "SELECT progress FROM operator_sagas WHERE uid=?1 AND id=?2",
            rusqlite::params![uid, id],
            |r| r.get(0),
        )
        .unwrap();
    let progress: Value = serde_json::from_str(&progress).unwrap();
    let children = progress["children"].as_array().unwrap();
    assert_eq!(
        children
            .iter()
            .map(|c| c["method"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "hub.status",
            "manage.patch",
            "hub.install",
            "hub.start",
            "hub.status"
        ]
    );
    let operation = children[1]["correlation_id"].as_str().unwrap();
    for (index, suffix) in ["preflight", "patch", "install", "start", "running"]
        .iter()
        .enumerate()
    {
        let digest = Sha256::digest(format!("local-1/saga/{uid}/{id}/{suffix}"));
        assert_eq!(
            children[index]["correlation_id"],
            hex::encode(&digest[..16])
        );
        assert_eq!(children[index]["target"], target);
        assert_eq!(
            children[index]["context"],
            json!({"actor":format!("hub:{hub}")})
        );
        assert_eq!(progress["attempted"][index], true);
        assert_eq!(progress["outcomes"][index]["state"], "applied");
    }
    assert_eq!(progress["outcomes"][4]["observation"]["state"], "running");
    assert_eq!(
        progress["outcomes"][4]["observation"]["live_tree"],
        artifact.signed["revision"]
    );
    assert_eq!(children[1]["params"]["sha256"], hash(&artifact.patch));
    assert_eq!(children[1]["params"]["size"], artifact.patch.len());
    assert_eq!(
        children[2]["params"]["initial"],
        artifact.signed["revision"]
    );
    assert_eq!(
        *observed.patches.lock().unwrap(),
        vec![operation.to_owned()]
    );
    // Independent read-only receiving-device custody: exact signed transfer
    // bytes, not just an observer of the outbound request envelope.
    let device_db = rusqlite::Connection::open_with_flags(
        root.join("device.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let (request, bytes, receipt): (String, Vec<u8>, String) = device_db.query_row("SELECT request,patch,receipt FROM proto_patch_operations WHERE peer=?1 AND operation_id=?2 AND target=?3", rusqlite::params![hub.to_string(),operation,target], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(bytes, artifact.patch);
    assert_eq!(
        serde_json::from_str::<Value>(&request).unwrap(),
        children[1]
    );
    assert_eq!(
        serde_json::from_str::<Value>(&receipt).unwrap()["state"],
        "applied"
    );
    let basis = handler
        .installed_patch_basis(
            target,
            &Scope {
                actor: format!("hub:{hub}"),
                ticket: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(basis.tree(), artifact.signed["revision"].as_str().unwrap());
    assert_eq!(basis.applied_generation(), 1);
    assert_eq!(basis.router(), hub.to_string());
    assert_eq!(basis.device(), deploy["params"]["device"].as_str().unwrap());
    assert_eq!(basis.target(), target);
    assert_eq!(basis.applied()["code"]["operation_id"], operation);
    assert_eq!(basis.applied()["code"]["patch"], artifact.signed);
    let prepared = patch
        .prepare(
            &hub.to_string(),
            target,
            &BTreeMap::new(),
            None,
            0,
            |files| coglet_proto::manage_code::validate_code(files, 64 * 1024 * 1024),
        )
        .unwrap();
    assert_eq!(basis.files(), prepared.files());
    assert_eq!(
        basis.files()["bin/step.wasm"],
        hex::encode(&inputs["rewritten"])
    );
    assert_eq!(
        basis.files()["build/evidence.json"],
        hex::encode(&manifest_bytes)
    );
    let status = session.request(json!({"method":"hub.status","target":target,"timeout_ms":2000,"correlation_id":"ac".repeat(16),"params":{},"context":{"actor":format!("hub:{hub}")}})).await.unwrap();
    assert_eq!(status["result"]["state"], "running", "{status}");
    assert_eq!(status["result"]["generation"], 1);
    assert_eq!(status["result"]["live_tree"], artifact.signed["revision"]);
    // Reexecute exactly the installed, protected rewritten bytes. This local
    // replay has its own labelled WAL and does not masquerade as device wakes.
    let replay_files = basis.files().clone();
    let replay_wasm = inputs["rewritten"].clone();
    let replay_export = export.clone();
    let replay_target = target.to_owned();
    tokio::task::spawn_blocking(move || {
        replay::verify(&replay_export, &replay_files, &replay_target, &replay_wasm)
    })
    .await
    .unwrap();
    // Real encrypted mutations, the original DeviceHandler WAL and native
    // replay of those exact device records, separately from the local control.
    device::verify(
        handler,
        root,
        &export,
        target,
        session,
        basis.files(),
        &inputs["rewritten"],
    )
    .await;
    // A same-ID terminal retry cannot require rebuilding or fresh issuer access.
    std::fs::rename(root.join("source"), root.join("source-retired")).unwrap();
    std::fs::remove_file(root.join("issuer.secret")).unwrap();
    let retry = call(router.state_path(), deploy).await;
    assert_eq!(&retry, result);
    assert_eq!(
        Store::open(router.state_path().join("kernel.db"))
            .unwrap()
            .build_artifact(uid, id)
            .unwrap()
            .unwrap(),
        artifact
    );
    assert_eq!(
        build_audit(&Store::open(router.state_path().join("kernel.db")).unwrap()),
        vec![expected_audit]
    );
    assert_eq!(
        *observed.patches.lock().unwrap(),
        vec![operation.to_owned()]
    );
    std::fs::write(
        export.join("publication.json"),
        serde_json::to_vec(&artifact).unwrap(),
    )
    .unwrap();
    std::fs::write(export.join("publication.patch"), &artifact.patch).unwrap();
    std::fs::write(
        export.join("saga.json"),
        serde_json::to_vec(&progress).unwrap(),
    )
    .unwrap();
    std::fs::write(
        export.join("status.json"),
        serde_json::to_vec(&status).unwrap(),
    )
    .unwrap();
    std::fs::write(
        export.join("receipt.json"),
        serde_json::to_vec(result).unwrap(),
    )
    .unwrap();
    // Optional caller-owned evidence directory retains only public artifacts,
    // never private router/coglet/issuer keys or protected configuration.
    if let Some(out) = std::env::var_os("COGLET_ROUTER2_PUBLICATION_DIR") {
        let out = std::path::PathBuf::from(out).join(if matches!(router, Backend::Reference(_)) {
            "reference"
        } else {
            "mock"
        });
        std::fs::create_dir_all(&out).unwrap();
        for entry in std::fs::read_dir(&export).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                std::fs::copy(entry.path(), out.join(entry.file_name())).unwrap();
            }
        }
        std::fs::create_dir(out.join("replay")).unwrap();
        for entry in std::fs::read_dir(export.join("replay")).unwrap() {
            let entry = entry.unwrap();
            assert!(entry.file_type().unwrap().is_file());
            std::fs::copy(entry.path(), out.join("replay").join(entry.file_name())).unwrap();
        }
        std::fs::create_dir(out.join("device")).unwrap();
        for entry in std::fs::read_dir(export.join("device")).unwrap() {
            let entry = entry.unwrap();
            assert!(entry.file_type().unwrap().is_file());
            std::fs::copy(entry.path(), out.join("device").join(entry.file_name())).unwrap();
        }
        std::fs::create_dir(out.join("evidence")).unwrap();
        for entry in std::fs::read_dir(blobs).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), out.join("evidence").join(entry.file_name())).unwrap();
        }
    }
}
