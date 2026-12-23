//! Joined real native stable history -> signed successor -> automatic retained restore.
//! Initial process handoff is test-owned, with fixture gate/build authority.
//! Empty subscriptions prove code custody and idle health, not guest/world reversal.
use super::*;
#[path = "retained_restore_signer.rs"]
mod signer;
use signer::JoinedSigner;
#[path = "retained_restore_crash.rs"]
mod crash;
#[path = "retained_restore_authority.rs"]
mod unsafe_authority;
use coglet_hub::kernel::promotion::{BoundaryIntent, GateBinding, PromotionBoundary};
use std::sync::atomic::{AtomicUsize, Ordering};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicitly built native COGLET_TEST_COGLETD; real native stable/restore"]
async fn retained_lkg_restore_native() {
    tokio::time::timeout(Duration::from_secs(150), proof(false, false))
        .await
        .expect("bounded native restore proof");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicitly built native COGLET_TEST_COGLETD; crash-before-signature fallback"]
async fn retained_lkg_restore_signer_failure_fences_after_reopen() {
    tokio::time::timeout(Duration::from_secs(150), proof(true, false))
        .await
        .unwrap();
    // Independent fresh Store/attempt, not retry-to-green of the revoked one.
    tokio::time::timeout(Duration::from_secs(150), proof_control(true, false, true))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicitly built native COGLET_TEST_COGLETD; ambiguous original receipt"]
async fn retained_lkg_restore_late_receipt_after_supersession() {
    tokio::time::timeout(Duration::from_secs(150), proof(false, true))
        .await
        .unwrap();
}

async fn proof(fail_signer: bool, late_receipt: bool) {
    proof_control(fail_signer, late_receipt, false).await;
}

async fn proof_control(fail_signer: bool, late_receipt: bool, replace_policy: bool) {
    let binary = std::env::var_os("COGLET_TEST_COGLETD").expect("explicit native cogletd path");
    let rendezvous = tempfile::tempdir().unwrap();
    let ready = rendezvous.path().join("ready");
    let log = rendezvous.path().join("A.log");
    let child_log = std::fs::File::create(&log).unwrap();
    let mut a = Daemon(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "operator_saga::managed_restart::embedded_child",
                "--nocapture",
            ])
            .env(CHILD_ENV, &ready)
            // Keep Unix socket paths below sun_path and all child files in this repo.
            .env(
                "TMPDIR",
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap(),
            )
            .stdout(child_log.try_clone().unwrap())
            .stderr(child_log)
            .spawn()
            .unwrap(),
    );
    tokio::time::timeout(Duration::from_secs(70), async {
        while !ready.exists() {
            assert!(
                a.0.try_wait().unwrap().is_none(),
                "A exited: {}",
                std::fs::read_to_string(&log).unwrap()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|e| panic!("A boundary {e}: {}", std::fs::read_to_string(&log).unwrap()));
    let root = std::path::PathBuf::from(std::fs::read_to_string(&ready).unwrap());
    // Kill/reap is explicit, not graceful handler reconstruction. All custody stays put.
    a.0.kill().unwrap();
    assert!(!a.0.wait().unwrap().success());
    struct Custody(std::path::PathBuf);
    impl Drop for Custody {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _custody = Custody(root.clone());
    let saved = read_json(&root.join("handoff-applied.json"));
    let original = &saved["applied"];
    let operation = saved["operation"].as_str().unwrap();
    let mut config = read_json(&root.join("handoff-config.json"));
    let wal_path = root
        .join("wal")
        .join(hash(
            config["grants"]["coglet"].as_str().unwrap().as_bytes(),
        ))
        .join("state.wal");
    let before = {
        let wal = coglet_runtime::DurableStore::open_completed(&wal_path).unwrap();
        wal.state().unwrap().clone()
    };
    let old_stop = &before["managed"]["emergency"]["obligation"];
    assert!(matches!(
        before["managed"]["emergency"]["phase"].as_str(),
        Some("armed" | "stop_pending")
    ));
    assert_eq!(old_stop["operation_id"], "ef".repeat(16));
    assert_eq!(
        old_stop["actor"],
        format!("hub:{}", config["hub"].as_str().unwrap())
    );
    assert!(old_stop["ticket"].is_null());
    assert_eq!(old_stop["grant_generation"], 1);
    assert_eq!(old_stop["delegation_generation"], 1);
    assert_eq!(
        old_stop["request"]["correlation_id"],
        old_stop["operation_id"]
    );
    assert_eq!(old_stop["request"]["context"]["actor"], old_stop["actor"]);
    assert_eq!(old_stop["request"]["params"], json!({}));
    assert_eq!(old_stop["intent"].as_str().unwrap().len(), 64);
    assert_eq!(
        old_stop["intent"],
        hash(
            &coglet_runtime::cbor(&json!({
                "peer":config["hub"], "method":old_stop["request"]["method"],
                "target":old_stop["request"]["target"], "params":old_stop["request"]["params"],
                "context":old_stop["request"]["context"]
            }))
            .unwrap()
        )
    );
    assert!(before["runtime"]["unresolved_attempt"].is_null());
    let hub_key = SecretKey::from_bytes(
        &std::fs::read(root.join("hub.key"))
            .unwrap()
            .try_into()
            .unwrap(),
    );
    let router = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .secret_key(hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let kernel = Kernel::open(root.join("router"), router.id(), Arc::new(|| Some(NOW))).unwrap();
    config["hub_addr"] = json!(router.addr().ip_addrs().next().unwrap());
    std::fs::write(
        root.join("handoff-config.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    // Stock startup performs its own stale-listener recovery; no custody reset.
    let b_log = rendezvous.path().join("B.log");
    let mut b = Daemon(
        Command::new(binary)
            .arg("--router-service")
            .arg(root.join("handoff-config.json"))
            .env("TOKIO_WORKER_THREADS", "2")
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(&b_log).unwrap())
            .spawn()
            .unwrap(),
    );
    let connection = tokio::time::timeout(Duration::from_secs(20), async {
        router.accept().await.unwrap().await.unwrap()
    })
    .await
    .unwrap_or_else(|e| {
        panic!(
            "B connection {e}; status {:?}; {}",
            b.0.try_wait().unwrap(),
            std::fs::read_to_string(&b_log).unwrap()
        )
    });
    let session = coglet_proto::transport::Session::new(
        connection,
        router.id(),
        coglet_proto::transport::Role::Hub,
    )
    .unwrap();
    let incoming = session.clone();
    let k = kernel.clone();
    let server = tokio::spawn(async move {
        let _ = incoming.serve(Arc::new(k)).await;
    });
    let uid = unsafe { libc::geteuid() };
    let actor = format!("hub:{}", router.id());
    let target = config["grants"]["coglet"].as_str().unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = session
                .request(json!({"method":"hub.status","target":target,
                "correlation_id":"d2".repeat(16),"timeout_ms":1000,
                "context":{"actor":actor},"params":{}}))
                .await
                .unwrap();
            if status["type"] == "reply" {
                assert_eq!(
                    status["result"]["state"],
                    "running",
                    "{status}; B stderr: {:?}",
                    std::fs::read_to_string(&b_log)
                );
                assert_eq!(status["result"]["live_tree"], original["commit"]);
                break;
            }
            assert_eq!(status["error"]["code"], "unauthenticated", "{status}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("B enrollment/serving completes before lifecycle requests");
    let client = applied_client(
        &root,
        uid,
        &actor,
        target,
        original,
        &router.id().to_string(),
    );
    let attested = client.attest().await.unwrap();
    assert_ne!(json!(attested.daemon_instance()), saved["daemon"]);
    assert_eq!(
        attested.result(),
        original,
        "restart retains entire applied code, boundary, scope, intent and receipt"
    );
    let artifact = coglet_hub::Store::open(root.join("router/kernel.db"))
        .unwrap()
        .build_artifact(uid, operation)
        .unwrap()
        .unwrap();
    assert_eq!(hex::encode(&artifact.patch), saved["patch"]);
    let mut health = HealthClient::new(&attested);
    let first = health.observe().await.unwrap();
    assert_eq!(first.result().output_lease_state, OutputLeaseState::Closed);
    assert_eq!(first.result().attempt_fence, AttemptFence::Clear);
    let enable = json!({"generation":original["generation"],"commit":original["commit"],
        "executable_sha256":original["executable_sha256"],"daemon_instance":attested.daemon_instance()});
    let socket = root.join("producer");
    let refused = emergency_native::raw(
        &socket,
        &actor,
        target,
        "enable_output_lease",
        enable.clone(),
    )
    .await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(
        refused["error"]["code"], "conflict",
        "old unresolved custody must block enable: {refused}"
    );
    let mut stale = enable.clone();
    stale["daemon_instance"] = saved["daemon"].clone();
    let refused =
        emergency_native::raw(&socket, &actor, target, "enable_output_lease", stale).await;
    assert_eq!(refused["ok"], false);
    assert_eq!(refused["error"]["code"], "conflict");
    let mut binding = emergency_native::binding(&socket, uid, &actor, target);
    binding.stop_operation_id = NEW_STOP.into();
    let emergency = EmergencyClient::new(binding).unwrap();
    // The producer reconciles its retained ORIGINAL stop, even when the new
    // principal is configured for a future stop. A new-ID-pinned consumer must
    // refuse that result; recover it only through the old original binding.
    assert!(matches!(
        emergency.reconcile_stop().await,
        Err(coglet_hub::kernel::promotion::local_emergency::EmergencyError::InvalidReply)
    ));
    let original_emergency =
        EmergencyClient::new(emergency_native::binding(&socket, uid, &actor, target)).unwrap();
    assert_eq!(
        original_emergency.reconcile_stop().await.unwrap(),
        StopReconciliation::Stopped {
            operation_id: "ef".repeat(16)
        }
    );
    let receipt = session
        .request(
            json!({"method":"hub.receipt","target":target,"correlation_id":"d0".repeat(16),
        "timeout_ms":10000,"context":{"actor":actor},"params":{"operation_id":"ef".repeat(16)}}),
        )
        .await
        .unwrap();
    assert_eq!(receipt["result"]["state"], "applied", "{receipt}");
    assert_eq!(receipt["result"]["operation_id"], "ef".repeat(16));
    let started = session
        .request(
            json!({"method":"hub.start","target":target,"correlation_id":"d1".repeat(16),
        "timeout_ms":10000,"context":{"actor":actor},"params":{}}),
        )
        .await
        .unwrap();
    assert_eq!(started["result"]["state"], "applied", "{started}");
    assert_eq!(
        client.attest().await.unwrap().result(),
        original,
        "fresh start never replaces code provenance"
    );
    let reused = emergency_native::raw_principal(
        &socket,
        &actor,
        target,
        "m3-reused",
        "enable_output_lease",
        enable.clone(),
    )
    .await;
    assert_eq!(reused["ok"], false);
    assert_eq!(reused["error"]["code"], "conflict", "{reused}");
    let enabled =
        emergency_native::raw(&socket, &actor, target, "enable_output_lease", enable).await;
    assert_eq!(
        enabled["ok"], true,
        "new closed gate/new stop ID: {enabled}"
    );
    let current = health.observe().await.unwrap();
    assert_eq!(current.result().lifecycle, Lifecycle::Running);
    assert_eq!(
        current.result().output_lease_state,
        OutputLeaseState::Enabled
    );
    assert_eq!(current.result().attempt_fence, AttemptFence::Clear);
    let supervisor = ProbationSupervisor::new(
        operation,
        config["device"].as_str().unwrap().parse().unwrap(),
        client.clone(),
        emergency.clone(),
    )
    .unwrap();
    let authority = Arc::new(initial_native::FixtureAuthority {
        installed: true,
        wasm: original["executable_sha256"].as_str().unwrap().into(),
    });
    let began = kernel
        .begin_promotion_probation(&supervisor, authority)
        .await;
    if !matches!(began, Ok(SupervisionDecision::Observing)) {
        eprintln!(
            "diagnostics: {:?}",
            std::panic::catch_unwind(|| probation_diagnostics(&root, operation))
        );
        panic!("native probation begin refused: {began:?}");
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    // Follow the pinned 10ms interval on a monotonic schedule, rather than
    // adding a 20ms sleep to every durable check's already elapsed I/O time.
    // Never burst-replay missed ticks or overlap checks (which poisons custody).
    let mut cadence = tokio::time::interval(Duration::from_millis(10));
    cadence.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut timings = Vec::new();
    loop {
        if tokio::time::Instant::now() >= deadline {
            eprintln!("probation timings: {timings:?}");
            eprintln!(
                "diagnostics: {:?}",
                std::panic::catch_unwind(|| probation_diagnostics(&root, operation))
            );
            panic!("bounded real-clock probation");
        }
        let waiting = tokio::time::Instant::now();
        cadence.tick().await;
        let checking = tokio::time::Instant::now();
        let decision = kernel.check_promotion_probation(&supervisor).await;
        timings.push((checking.duration_since(waiting), checking.elapsed()));
        match decision {
            Ok(SupervisionDecision::Observing) => {}
            Ok(SupervisionDecision::Stable) => break,
            other => {
                // Read only after refusal: diagnostics must not add synchronous
                // I/O to the measured healthy polling path or alter its policy.
                eprintln!("probation timings: {timings:?}");
                eprintln!(
                    "diagnostics: {:?}",
                    std::panic::catch_unwind(|| probation_diagnostics(&root, operation))
                );
                eprintln!("B stderr: {:?}", std::fs::read_to_string(&b_log));
                panic!("real healthy probation refused: {other:?}");
            }
        }
    }
    let diagnostics = probation_diagnostics(&root, operation);
    let history = diagnostics["native_probation_diagnostics"]["history"]
        .as_array()
        .unwrap();
    assert_eq!(history.first().unwrap()["decision"], "observing");
    assert_eq!(history.last().unwrap()["decision"], "stable");
    let decimal = |v: &Value| v.as_str().unwrap().parse::<u64>().unwrap();
    let start = decimal(&history[0]["snapshot"]["reducer"]["started_at"]);
    let mut previous = start;
    let mut max_gap = 0;
    let mut max_age = 0;
    for row in history {
        let reducer = &row["snapshot"]["reducer"];
        assert_eq!(reducer["limits"]["health_timeout_ms"], 100);
        assert_eq!(reducer["limits"]["health_interval_ms"], 10);
        assert_eq!(reducer["limits"]["window_ms"], 1000);
        let now = decimal(&reducer["last_now"]);
        let sample_clock = &row["health"]["result"]["clock"];
        assert_eq!(sample_clock["supervisor_boot"], reducer["epoch"]);
        let age = now
            .checked_sub(sample_clock["continuous_millis"].as_u64().unwrap())
            .unwrap();
        let gap = now.checked_sub(previous).unwrap();
        assert!(gap < 100 && age < 100, "deadline never relaxed: {row}");
        max_gap = max_gap.max(gap);
        max_age = max_age.max(age);
        previous = now;
    }
    assert!(previous.checked_sub(start).unwrap() >= 1000);
    eprintln!(
        "native healthy timings: {} retained observations; max supervisor gap {max_gap}ms; max producer age {max_age}ms; full window {}ms",
        history.len(),
        previous - start
    );
    let db = rusqlite::Connection::open(root.join("router/kernel.db")).unwrap();
    let (generation, tree, state): (String, String, String) = db
        .query_row(
            "SELECT generation,live_commit,state FROM promotion_state WHERE target=?1",
            [target],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(generation, "13");
    assert_eq!(json!(tree), original["commit"]);
    assert_eq!(state, "stable");
    eprintln!(
        "native handoff: new daemon {}; generation {generation}; tree {tree}; original stop reconciled; fresh start and collision-free lease enabled; real probation stable",
        attested.daemon_instance()
    );
    assert_eq!(db.query_row("SELECT count(*) FROM promotion_probation_history WHERE operation=?1 AND decision='stable'", [operation], |r| r.get::<_, i64>(0)).unwrap(), 1);
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_lkg_snapshots", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(client.attest().await.unwrap().result(), original);
    let files: Vec<u8> = db
        .query_row(
            "SELECT files FROM promotion_lkg_snapshots WHERE operation=?1",
            [operation],
            |r| r.get(0),
        )
        .unwrap();
    let files: BTreeMap<String, String> = serde_json::from_slice(&files).unwrap();
    assert_eq!(
        json!(coglet_proto::manage_patch::code_tree_hash(&files).unwrap()),
        original["commit"]
    );
    assert_eq!(
        hash(&hex::decode(&files["bin/step.wasm"]).unwrap()),
        original["executable_sha256"]
    );
    // Reopen the sole Store after stable, rather than relying on a held connection.
    let reopened = coglet_hub::Store::open(root.join("router/kernel.db"))
        .unwrap()
        .build_artifact(uid, operation)
        .unwrap()
        .unwrap();
    assert_eq!(reopened.patch, artifact.patch);
    b.0.kill().unwrap();
    b.0.wait().unwrap();
    let final_wal = coglet_runtime::DurableStore::open_completed(&wal_path).unwrap();
    let final_state = final_wal.state().unwrap();
    let stopped = &final_state["managed"]["operations"]["ef".repeat(16)];
    assert_eq!(stopped["intent"], old_stop["intent"]);
    assert_eq!(
        stopped["scope"],
        json!({"actor":old_stop["actor"],"method":"hub.stop"})
    );
    assert_eq!(stopped["receipt"], receipt["result"]);
    assert_eq!(
        final_state["managed"]["emergency"]["obligation"]["operation_id"],
        NEW_STOP
    );
    assert_eq!(
        final_state["managed"]["recovery"]["operation_id"],
        "d1".repeat(16)
    );
    drop(final_wal);
    // After the real healthy B probation, recover the unchanged custody through
    // the existing trusted embedding API. This is NOT a new cross-process basis
    // transport, a successor activation or permission to rearm B's gate.
    let validator = std::path::PathBuf::from(config["validator_path"].as_str().unwrap());
    let handler = DeviceHandler::new(
        DeviceConfig {
            hub: router.id(),
            device: config["device"].as_str().unwrap().parse().unwrap(),
            wal_root: root.join("wal"),
            quarantine: root.join("device-quarantine"),
            catalog: config["catalog"].clone(),
            grants: config["grants"].clone(),
            kill_switch: Some(root.join("kill.json")),
            targets: serde_json::from_value(config["targets"].clone()).unwrap(),
            adapter: None,
            profile: Some(serde_json::from_value(config["profile"].clone()).unwrap()),
        },
        Authority::open(root.join("device.db")).unwrap(),
        &validator,
        Arc::new(|| Some(NOW)),
    )
    .unwrap();
    let reader = Scope {
        actor: actor.clone(),
        ticket: None,
    };
    let basis = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    assert_eq!(basis.applied(), original);
    assert_eq!(basis.files(), &files);
    // Rejoin the same receiver custody in-process: this is the existing trusted
    // embedding seam, not a new remote InstalledPatchBasis RPC.
    server.abort();
    let producers = handler
        .bind_producer_endpoint(tokio::runtime::Handle::current())
        .unwrap();
    handler.recover_running().await.unwrap();
    producers.start().unwrap();
    let endpoint = LifecyclePeer::bind(SecretKey::from_bytes(
        &std::fs::read(root.join("device.key"))
            .unwrap()
            .try_into()
            .unwrap(),
    ))
    .await
    .unwrap();
    let (peer, device_session, session) =
        LifecyclePeer::connect(endpoint, &router, Arc::new(handler.clone()))
            .await
            .unwrap();
    let incoming = session.clone();
    let k = kernel.clone();
    let server = tokio::spawn(async move {
        let _ = incoming.serve(Arc::new(k)).await;
    });
    let enrolled = device_session
        .request(json!({"method":"hub.enroll","target":null,
        "correlation_id":"c0".repeat(16),"timeout_ms":10000,
        "params":{"invite":null,"offer":{"versions":["2.0"]}}}))
        .await
        .unwrap();
    assert_eq!(enrolled["type"], "reply", "{enrolled}");
    let source = root.join("source");
    let wat = format!(
        "{}\n;; successor source revision\n",
        guest_wat("replacement-wasm-generation-13")
    );
    std::fs::write(source.join("guest.wat"), &wat).unwrap();
    let manifest = std::fs::read(source.join("manifest.json")).unwrap();
    let builder = coglet_hub::build::Builder::new(
        Target {
            source_root: source.clone(),
            coglet: target.into(),
            device: config["device"].as_str().unwrap().into(),
        },
        Profile::integer_wat(
            "successor-fixture",
            hash(wat.as_bytes()),
            hash(&manifest),
            original["executable_sha256"].as_str().unwrap().into(),
        ),
    )
    .unwrap();
    let candidate = builder
        .compile(&coglet_hub::build::BuildRequest {
            source_tree: source_tree(&source),
            profile_id: "successor-fixture".into(),
        })
        .unwrap()
        .code_revision()
        .unwrap();
    assert_ne!(json!(candidate), original["commit"]);
    let revision: String = db
        .query_row(
            "SELECT revision FROM policy_current WHERE target=?1",
            [target],
            |r| r.get(0),
        )
        .unwrap();
    let authority = Arc::new(initial_native::FixtureAuthority {
        installed: true,
        wasm: original["executable_sha256"].as_str().unwrap().into(),
    });
    let caller = coglet_hub::kernel::promotion::PromotionCaller {
        actor,
        ticket: None,
    };
    let proposed = coglet_proto::wire::decode(
        &kernel
            .promotion_request(
                caller.clone(),
                coglet_proto::wire::encode(&json!({"version":"0.1","op":"propose",
            "correlation_id":"d3".repeat(16),"coglet":target,"candidate":candidate,
            "base":original["commit"],"expected_generation":13,"policy_revision":revision,
            "gates":[{"kind":"journal_replay","suite":"fixture","candidate":candidate,
                "base":original["commit"],"policy_revision":revision,"checked_at_ms":10,
                "status":"passed","evidence_ref":"fixture:gate"}]}))
                .unwrap(),
                authority.clone(),
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(proposed["ok"], true, "{proposed}");
    let admitted = coglet_proto::wire::decode(
        &kernel
            .promotion_request_installed(
                caller.clone(),
                coglet_proto::wire::encode(&json!({"version":"0.1","op":"promote",
            "correlation_id":"d4".repeat(16),"coglet":target,
            "proposal_id":proposed["result"]["proposal_id"],"expected_generation":13}))
                .unwrap(),
                basis,
                authority.clone(),
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(admitted["ok"], true, "{admitted}");
    let successor: String = db
        .query_row(
            "SELECT operation_id FROM promotion_signing_reservations WHERE generation='14'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let signer = Arc::new(JoinedSigner {
        root: root.join("router"),
        restore_key: coglet_hub::kernel::promotion::RestoreSigningKey::new(hub_key.clone()),
        key: hub_key,
        builder,
        source: source.clone(),
        operation: successor.clone(),
        calls: AtomicUsize::new(0),
        fail_restore: fail_signer,
        replace_policy,
        barrier_committed: std::sync::atomic::AtomicBool::new(false),
        callback_refused: std::sync::atomic::AtomicBool::new(false),
    });
    let mut receipt = kernel
        .dispatch_promotion(
            target,
            &successor,
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await
        .unwrap();
    let until = tokio::time::Instant::now() + Duration::from_secs(20);
    while receipt["result"]["state"] == "queued" {
        assert!(tokio::time::Instant::now() < until, "{receipt}");
        tokio::task::yield_now().await;
        receipt = kernel
            .dispatch_promotion(
                target,
                &successor,
                session.clone(),
                authority.clone(),
                signer.clone(),
            )
            .await
            .unwrap();
    }
    assert_eq!(receipt["result"]["state"], "applied", "{receipt}");
    let next_basis = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    assert_eq!(next_basis.applied_generation(), 14);
    assert_ne!(next_basis.tree(), original["commit"].as_str().unwrap());
    let authority = Arc::new(unsafe_authority::ReviewedFixture(
        initial_native::FixtureAuthority {
            installed: true,
            wasm: original["executable_sha256"].as_str().unwrap().into(),
        },
        Some(Arc::new(
            handler
                .admit_installed_patch(
                    handler
                        .installed_patch_basis(target, &reader)
                        .await
                        .unwrap(),
                    files.clone(),
                )
                .await
                .unwrap(),
        )),
    ));
    let client = applied_client(
        &root,
        uid,
        &caller.actor,
        target,
        next_basis.applied(),
        &router.id().to_string(),
    );
    let failed = ProbationSupervisor::new(
        &successor,
        config["device"].as_str().unwrap().parse().unwrap(),
        client.clone(),
        emergency.clone(),
    )
    .unwrap();
    // No rearm after installation. Native revoked health is the authentic reason
    // the candidate cannot qualify; neither deadline nor producer frame is edited.
    assert!(matches!(
        kernel
            .begin_promotion_probation(&failed, authority.clone())
            .await
            .unwrap(),
        SupervisionDecision::RollbackRequired(_)
    ));
    db.execute(
        "DELETE FROM promotion_lkg_current WHERE target=?1",
        [target],
    )
    .unwrap();
    let missing = kernel
        .restore_retained_lkg(
            &failed,
            &handler,
            caller.clone(),
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await
        .unwrap();
    assert_eq!(missing.revocation.lease(), RevokedLease::Revoked);
    assert!(matches!(
        missing.stop,
        Ok(StopReconciliation::Stopped { .. })
    ));
    assert!(missing.restore.is_err());
    assert_eq!(signer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_restore_v1", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    db.execute(
        "INSERT INTO promotion_lkg_current(target,generation) VALUES(?1,'13')",
        [target],
    )
    .unwrap();
    let unsafe_restore = kernel
        .restore_retained_lkg(
            &failed,
            &handler,
            caller.clone(),
            session.clone(),
            Arc::new(unsafe_authority::ReviewedFixture(
                initial_native::FixtureAuthority {
                    installed: true,
                    wasm: original["executable_sha256"].as_str().unwrap().into(),
                },
                None,
            )),
            signer.clone(),
        )
        .await
        .unwrap();
    assert_eq!(unsafe_restore.revocation.lease(), RevokedLease::Revoked);
    assert!(unsafe_restore.restore.is_err());
    assert_eq!(signer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_restore_v1", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    if late_receipt {
        db.execute_batch("CREATE TRIGGER lose_restore_ack BEFORE INSERT ON promotion_dispatch_receipts WHEN EXISTS(SELECT 1 FROM promotion_restore_v1 WHERE operation=NEW.operation_id) BEGIN SELECT RAISE(ABORT,'injected lost ack custody'); END;").unwrap();
    }
    let outcome = kernel
        .check_promotion_probation_and_restore(
            &failed,
            &handler,
            caller.clone(),
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(
        signer.restore_key.invocations(),
        usize::from(!fail_signer),
        "observe actual key use, even if a post-sign SQL check rolls retention back"
    );
    assert_eq!(outcome.revocation.lease(), RevokedLease::Revoked);
    assert!(outcome.revocation.in_flight_drained());
    assert!(
        matches!(
            outcome.revocation.durability(),
            RevokeDurability::Recorded | RevokeDurability::NotRequired
        ),
        "a repeated revoke of an already revoked lease requires no new durable write"
    );
    assert!(matches!(
        outcome.stop,
        Ok(StopReconciliation::Stopped { .. })
    ));
    if late_receipt {
        assert!(
            outcome.restore.is_err(),
            "receiver effect without committed ack"
        );
        db.execute_batch("DROP TRIGGER lose_restore_ack;").unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if handler
                .installed_patch_basis(target, &reader)
                .await
                .is_ok_and(|b| b.applied_generation() == 15)
            {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline);
            tokio::task::yield_now().await;
        }
        db.execute(
            "UPDATE promotion_state SET generation='16',state='stable' WHERE target=?1",
            [target],
        )
        .unwrap();
        db.execute(
            "DELETE FROM promotion_lkg_current WHERE target=?1",
            [target],
        )
        .unwrap();
        let reopened =
            Kernel::open(root.join("router"), router.id(), Arc::new(|| Some(NOW))).unwrap();
        let late = reopened
            .restore_retained_lkg(
                &failed,
                &handler,
                caller.clone(),
                session.clone(),
                authority.clone(),
                signer.clone(),
            )
            .await
            .unwrap();
        assert_eq!(late.revocation.lease(), RevokedLease::Revoked);
        let receipt = late.restore.unwrap();
        assert_eq!(receipt["result"]["state"], "applied");
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM promotion_restore_completed_v1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            db.query_row(
                "SELECT generation FROM promotion_state WHERE target=?1",
                [target],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "16"
        );
        assert_eq!(
            signer.calls.load(Ordering::SeqCst),
            2,
            "original receipt only; no resend/sign"
        );
        server.abort();
        peer.close().await;
        router.close().await;
        return;
    }
    if fail_signer {
        assert!(
            signer.barrier_committed.load(Ordering::SeqCst),
            "mutation must commit"
        );
        assert!(
            signer.callback_refused.load(Ordering::SeqCst),
            "must reach the checked Kernel callback, not an earlier preparation refusal/panic"
        );
        assert!(outcome.restore.is_err());
        assert_eq!(signer.calls.load(Ordering::SeqCst), 2);
        let reopened =
            Kernel::open(root.join("router"), router.id(), Arc::new(|| Some(NOW))).unwrap();
        let retry = reopened
            .restore_retained_lkg(
                &failed,
                &handler,
                caller.clone(),
                session.clone(),
                authority.clone(),
                signer.clone(),
            )
            .await
            .unwrap();
        assert_eq!(retry.revocation.lease(), RevokedLease::Revoked);
        assert!(retry.restore.is_err(), "burned claim cannot sign again");
        assert_eq!(signer.calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            db.query_row("SELECT count(*) FROM promotion_restore_v1", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM promotion_restore_signed_v1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM promotion_restore_completed_v1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            handler
                .installed_patch_basis(target, &reader)
                .await
                .unwrap()
                .applied_generation(),
            14
        );
        server.abort();
        peer.close().await;
        router.close().await;
        return;
    }
    let mut restored = outcome.restore.expect("retained restore dispatch");
    // Queued acknowledgement is not code success: reconcile the SAME operation.
    while restored["result"]["state"] == "queued" {
        assert!(tokio::time::Instant::now() < until, "{restored}");
        let retry = kernel
            .restore_retained_lkg(
                &failed,
                &handler,
                caller.clone(),
                session.clone(),
                authority.clone(),
                signer.clone(),
            )
            .await
            .unwrap();
        restored = retry.restore.unwrap();
    }
    assert_eq!(restored["result"]["state"], "applied", "{restored}");
    let restored_basis = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    assert_eq!(restored_basis.applied_generation(), 15);
    assert_eq!(restored_basis.tree(), original["commit"].as_str().unwrap());
    assert_eq!(restored_basis.files(), &files);
    assert_eq!(restored_basis.applied()["receipt"], restored["result"]);
    assert_ne!(restored["result"]["operation_id"], successor);
    let state: (String, String, String) = db
        .query_row(
            "SELECT generation,live_commit,state FROM promotion_state WHERE target=?1",
            [target],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        state,
        (
            "15".into(),
            original["commit"].as_str().unwrap().into(),
            "rollback_required".into()
        )
    );
    assert_eq!(signer.calls.load(Ordering::SeqCst), 2);
    let restore_operation = restored["result"]["operation_id"].as_str().unwrap();
    let retained: Vec<u8> = db
        .query_row(
            "SELECT bundle FROM promotion_restore_signed_v1 WHERE operation=?1",
            [restore_operation],
            |r| r.get(0),
        )
        .unwrap();
    let patch = coglet_proto::manage_patch::Patch::decode(&retained).unwrap();
    assert_eq!(patch.value()["generation"], 15);
    assert_eq!(patch.value()["base"], next_basis.tree());
    assert_eq!(patch.value()["revision"], original["commit"]);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_restore_completed_v1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_lkg_snapshots", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    let fresh = applied_client(
        &root,
        uid,
        &caller.actor,
        target,
        restored_basis.applied(),
        &router.id().to_string(),
    )
    .attest()
    .await
    .unwrap();
    assert_eq!(
        HealthClient::new(&fresh)
            .observe()
            .await
            .unwrap()
            .result()
            .output_lease_state,
        OutputLeaseState::Revoked
    );
    // Reopening the sole Store must reconcile the retained original operation,
    // never reserve/sign another patch or append a second completion.
    let reopened = Kernel::open(root.join("router"), router.id(), Arc::new(|| Some(NOW))).unwrap();
    let repeated = reopened
        .restore_retained_lkg(
            &failed,
            &handler,
            caller.clone(),
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await
        .unwrap();
    assert_eq!(repeated.restore.unwrap(), restored);
    assert_eq!(signer.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_restore_v1", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_restore_completed_v1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        handler
            .installed_patch_basis(target, &reader)
            .await
            .unwrap()
            .applied(),
        restored_basis.applied()
    );
    eprintln!(
        "native retained restore: stable 13 -> failed signed candidate 14 -> signed retained code 15; actual receiver applied; outputs revoked; private state/world reversal unclaimed"
    );
    server.abort();
    peer.close().await;
    router.close().await;
}
