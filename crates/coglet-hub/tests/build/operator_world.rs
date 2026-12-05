//! Fresh-world/Operator join using real protected CI acquisition. These are
//! component custody controls, NOT the six final installed M3 acceptance gates.
use coglet_hub::{
    Store,
    build::{Builder, Profile, R3Config, Target},
};
use serde_json::{Value, json};
use std::{fs, io::Write, os::unix::fs::OpenOptionsExt};
use tempfile::TempDir;
#[path = "fixture.rs"]
mod fixture;
use fixture::{Fixture, WAT, hash, source_tree};
#[path = "operator_world_faults.rs"]
mod faults;
fn fixture() -> Fixture {
    fixture::fixture_with_version(WAT, None, "1.0")
}
fn profile(f: &Fixture, config: R3Config) -> (Target, Profile) {
    let source = fs::read(f.dir.path().join("guest.wat")).unwrap();
    let manifest = fs::read(f.dir.path().join("manifest.json")).unwrap();
    let output = coglet_transform::rewrite(
        &wat::parse_bytes(&source).unwrap(),
        &coglet_transform::Pins::default(),
    )
    .unwrap()
    .output;
    (
        Target {
            source_root: f.dir.path().into(),
            coglet: format!("coglet:{}", iroh::SecretKey::from_bytes(&[7; 32]).public()),
            device: iroh::SecretKey::from_bytes(&[9; 32]).public().to_string(),
        },
        Profile::r3_wat(
            "r3-live-reviewed",
            hash(&source),
            hash(&manifest),
            hash(&output),
            config,
        ),
    )
}
use coglet_hub::build::operator::{
    AuthorityEpoch, NativeWorldSuite, Operator, OperatorPin, WorldCase, WorldDeployment,
};
use coglet_hub::kernel::promotion::{GateAuthority, GateBinding, GateKind, PromotionAuthority};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

fn deployment() -> WorldDeployment {
    let python = std::path::PathBuf::from(
        std::env::var_os("COGLET_WORLD_PYTHON").expect("protected dedicated Python venv required"),
    );
    let mut tools = WorldDeployment {
        root: std::env::var_os("COGLET_WORLD_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../..")
                    .canonicalize()
                    .unwrap()
            }),
        environment: python.parent().unwrap().parent().unwrap().into(),
        python,
        daemon: std::env::var_os("COGLET_SANDBOX_DAEMON")
            .expect("actual native daemon required")
            .into(),
        proof: std::env::var_os("COGLET_SANDBOX_PROOF")
            .expect("actual independent replay required")
            .into(),
        sha256: String::new(),
    };
    // Test-owned protected provisioning, not a request-selected identity.
    tools.sha256 = tools.identity().unwrap();
    tools
}
fn suite(tools: WorldDeployment, world: &str, minimum_actions: u32) -> NativeWorldSuite {
    NativeWorldSuite::new(
        "native-world-v1".into(),
        tools,
        WorldCase {
            world: world.into(),
            seed: 42,
            max_steps: 16,
            minimum_actions,
        },
    )
    .unwrap()
}
fn live_build(world: &str) -> (Fixture, TempDir) {
    let mut f = fixture();
    let protected = tempfile::tempdir().unwrap();
    let manifest: Value =
        serde_json::from_slice(&fs::read(f.dir.path().join("manifest.json")).unwrap()).unwrap();
    let source_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sim/guests/bounded_pilot.rs");
    fs::copy(&source_path, f.dir.path().join("pilot.rs")).unwrap();
    let compiler = std::process::Command::new("rustc")
        .arg("-vV")
        .output()
        .unwrap();
    assert!(compiler.status.success());
    fs::write(f.dir.path().join("pilot-rustc.txt"), compiler.stdout).unwrap();
    let wasm_path = protected.path().join("pilot.wasm");
    let arguments = [
        "--edition",
        "2024",
        "--crate-type=cdylib",
        "--target",
        "wasm32-unknown-unknown",
        "-C",
        "opt-level=z",
        "-C",
        "lto=fat",
        "-C",
        "panic=abort",
        "-C",
        "strip=symbols",
        "-C",
        "link-arg=--max-memory=131072",
        "-C",
        "link-arg=-zstack-size=16384",
    ];
    fs::write(
        f.dir.path().join("pilot-recipe.json"),
        serde_json::to_vec(&json!({
            "compiler":"pilot-rustc.txt","arguments":arguments,"source":"pilot.rs",
            "output":"guest.wat","COGLET_PILOT_ID":manifest["id"]
        }))
        .unwrap(),
    )
    .unwrap();
    let compiled = std::process::Command::new("rustc")
        .args(arguments)
        .arg(f.dir.path().join("pilot.rs"))
        .arg("-o")
        .arg(&wasm_path)
        .env("COGLET_PILOT_ID", manifest["id"].as_str().unwrap())
        .status()
        .unwrap();
    assert!(compiled.success(), "actual bounded Rust source compilation");
    let wasm = fs::read(wasm_path).unwrap();
    assert!(wasm.starts_with(b"\0asm") && wasm.len() <= 65536);
    fs::write(f.dir.path().join("guest.wat"), wasm).unwrap();
    let mut manifest: Value =
        serde_json::from_slice(&fs::read(f.dir.path().join("manifest.json")).unwrap()).unwrap();
    manifest["subscriptions"] = json!([format!("sim.{world}_state")]);
    manifest["required_capabilities"] = json!([format!(
        "sim.{world}_{}",
        if world == "gridbot" { "move" } else { "force" }
    )]);
    manifest["exclusive_outputs"] = json!([]);
    manifest["budgets"]["compute_mode"] = json!("wamr-2.4.3-fast-cumulative-v1");
    manifest["budgets"]["compute"] = json!(100_000_000);
    manifest["budgets"]["wall_time_us"] = json!(2_000_000);
    manifest["budgets"]["host_bytes"] = json!(1_000_000);
    fs::write(
        f.dir.path().join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    f.request.source_tree = source_tree(f.dir.path());
    f.request.profile_id = "r3-live-reviewed".into();
    let pins: Value = serde_json::from_str(include_str!("qualified-ci.json")).unwrap();
    let mut trust: coglet_transform::TrustRoot =
        serde_json::from_value(pins["trust"].clone()).unwrap();
    if let Some(client) = std::env::var_os("COGLET_R3_GITHUB_CLIENT") {
        trust.github_client = client.into();
    }
    let issuer = ed25519_dalek::SigningKey::from_bytes(&iroh::SecretKey::generate().to_bytes());
    let secret_path = protected.path().join("issuer.secret");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&secret_path)
        .unwrap();
    file.write_all(&issuer.to_bytes()).unwrap();
    drop(file);
    let config = R3Config {
        trust,
        run_id: pins["run_id"].as_u64().unwrap(),
        run_attempt: 1,
        issuer_secret_file: secret_path,
        issuer: hex::encode(issuer.verifying_key().as_bytes()),
        engine_gate_sha256: pins["engine_gates"]["x86_64"].as_str().unwrap().into(),
    };
    let (target, profile) = profile(&f, config);
    f.builder = Builder::new(target, profile).expect("genuine pinned CI, not fixture evidence");
    (f, protected)
}

#[tokio::test]
async fn native_world_operator_exact_build_rejection_and_immutable_custody() {
    let tools = deployment();
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("kernel.db");
    let mut store = Store::open(&database).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let clock = Arc::new(AtomicU64::new(100));
    let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
    for (world, minimum, passed) in [("gridbot", 1, true), ("cartpole", 17, false)] {
        let (f, _protected) = live_build(world);
        let candidate = f.builder.compile(&f.request).unwrap();
        let q = candidate
            .optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16))
            .unwrap();
        let scope = q.scope().clone();
        let make_suite = || suite(tools.clone(), world, minimum);
        let pin = OperatorPin {
            uid: unsafe { libc::geteuid() },
            actor: format!("hub:{}", iroh::SecretKey::from_bytes(&[8; 32]).public()),
            scope: scope.clone(),
            replay: make_suite().pin().unwrap(),
            ticket: None,
            epoch: 1,
            expires_at_ms: 1000,
        };
        let operator = Operator::new(
            pin,
            ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key(),
            epoch.clone(),
            {
                let clock = clock.clone();
                Arc::new(move || Ok(clock.load(Ordering::SeqCst)))
            },
        )
        .unwrap();
        let authority = operator
            .evaluate_world(&mut store, &peer, q, make_suite(), None)
            .unwrap();
        assert_eq!(authority.report().kind, GateKind::HeadlessGame);
        assert_eq!(
            authority.report().status,
            if passed { "passed" } else { "rejected" }
        );
        let binding = GateBinding {
            coglet: scope.coglet.clone(),
            repo: scope.repo.clone(),
            candidate: scope.candidate.clone(),
            base: scope.base.clone(),
            policy_revision: scope.policy_revision.clone(),
            wasm_sha256: scope.wasm_sha256.clone(),
        };
        authority.verify(authority.report(), &binding).unwrap();
        authority.verify(authority.report(), &binding).unwrap();
        let reports: Vec<_> = authority.reports().collect();
        assert_eq!(reports.len(), 2);
        for report in reports {
            authority.verify(report, &binding).unwrap();
        }
        let replay = authority
            .reports()
            .find(|r| r.kind == GateKind::JournalReplay)
            .unwrap();
        assert_eq!(
            replay.status, "passed",
            "actual independent replay, even when world assertion rejects"
        );
        let policy = coglet_hub::kernel::promotion::Policy::parse(&json!({
            "version":"0.1","status":"DRAFT","coglet":scope.coglet,"revision":scope.policy_revision,
            "control_role":"application","human_approval":false,
            "gates":[{"kind":"journal_replay","suite":"native-world-v1","max_age_ms":100},
                     {"kind":"headless_game","suite":"native-world-v1","max_age_ms":100}],
            "probation":{"window_ms":1000,"health_interval_ms":10,"health_timeout_ms":100,
                "max_consecutive_failures":2,"max_step_failures":3,"max_budget_violations":1}
        }), "application").unwrap();
        assert_eq!(
            policy
                .verify_reports(
                    &json!(authority.reports().collect::<Vec<_>>()),
                    &binding,
                    100,
                    &authority
                )
                .is_ok(),
            passed,
            "frozen policy requires BOTH native replay and world evidence without rearming the candidate"
        );
        let mut fake = authority.report().clone();
        fake.status = if passed { "rejected" } else { "passed" }.into();
        assert!(authority.verify(&fake, &binding).is_err());
        let again = || {
            candidate
                .optimizer_build("repo:game", scope.base.clone(), &scope.policy_revision)
                .unwrap()
        };
        assert!(
            operator
                .evaluate_world(&mut store, &peer, again(), make_suite(), None)
                .is_err()
        );
        // Neither an alternate suite/assertion nor the older journal path may
        // obtain a second execution of this exact candidate/executable.
        assert!(
            operator
                .evaluate_world(
                    &mut store,
                    &peer,
                    again(),
                    suite(tools.clone(), world, 1),
                    None
                )
                .is_err()
        );
        let db = rusqlite::Connection::open(&database).unwrap();
        let raw: Vec<u8> = db.query_row("SELECT report FROM optimizer_native_evaluations_v1 WHERE report IS NOT NULL ORDER BY rowid DESC LIMIT 1", [], |r|r.get(0)).unwrap();
        let retained = coglet_proto::wire::decode(&raw).unwrap();
        let evidence = &retained["acquisition"];
        for field in ["request_sha256", "report_sha256", "archive_sha256"] {
            let digest = evidence[field].as_str().unwrap();
            let bytes = Store::open(&database)
                .unwrap()
                .build_evidence(digest)
                .unwrap()
                .unwrap();
            assert_eq!(hash(&bytes), digest);
        }
        assert_eq!(
            evidence["result"]["failure"],
            if passed {
                Value::Null
            } else {
                json!("minimum_actions")
            }
        );
        assert_eq!(evidence["result"]["code_tree"], scope.candidate);
        assert!(
            db.execute("DELETE FROM optimizer_native_evaluations_v1", [])
                .is_err()
        );
        assert!(
            db.execute("UPDATE optimizer_native_evaluations_v1 SET report=NULL", [])
                .is_err()
        );
        if passed {
            faults::controls(&candidate, tools.clone());
            assert!(
                authority
                    .qualify_installed(f.builder.compile(&f.request).unwrap())
                    .is_ok()
            );
        } else {
            assert!(
                authority
                    .qualify_installed(f.builder.compile(&f.request).unwrap())
                    .is_err()
            );
        }
        clock.store(1000, Ordering::SeqCst);
        assert!(authority.now_ms().is_err());
        clock.store(100, Ordering::SeqCst);
        // A backwards observation after expiry permanently poisons the shared
        // clock; it is not revived by a caller's earlier wall-clock value.
        assert!(authority.now_ms().is_err());
        // Each new independently pinned operator here represents a separate
        // world build, not reauthentication of the expired candidate.
    }
}
