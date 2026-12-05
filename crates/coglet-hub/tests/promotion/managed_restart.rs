//! Test-owned process handoff, not a production restart supervisor or gate authority.
//! Empty subscriptions prove idle native health only, never replacement Wasm effects.
use super::*;
use coglet_hub::kernel::promotion::{
    durable_probation::{ProbationSupervisor, SupervisionDecision},
    local_applied::{AppliedBinding, AppliedClient},
    local_emergency::{EmergencyClient, RevokeDurability, RevokedLease, StopReconciliation},
    local_health::{AttemptFence, HealthClient, Lifecycle, OutputLeaseState},
};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;

pub(super) const CHILD_ENV: &str = "COGLET_TEST_MANAGED_RESTART_READY";
const NEW_STOP: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

#[path = "retained_restore_native.rs"]
mod retained_restore_native;

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
fn private_key(path: &Path, key: &SecretKey) {
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .unwrap()
        .write_all(&key.to_bytes())
        .unwrap();
}
fn applied_client(
    root: &Path,
    uid: u32,
    actor: &str,
    target: &str,
    applied: &Value,
    hub: &str,
) -> AppliedClient {
    AppliedClient::new(AppliedBinding {
        socket: root.join("producer"),
        producer_uid: uid,
        principal: "m3-consumer".into(),
        actor: actor.into(),
        target: target.into(),
        ticket: None,
        generation: applied["generation"].as_u64().unwrap(),
        commit: applied["commit"].as_str().unwrap().into(),
        executable_sha256: applied["executable_sha256"].as_str().unwrap().into(),
        router: hub.into(),
    })
    .unwrap()
}
pub(super) async fn retain_setup(
    root: &Path,
    hub: &SecretKey,
    device: &SecretKey,
    validator: &Path,
    target: &str,
    uid: u32,
) {
    private_key(&root.join("hub.key"), hub);
    private_key(&root.join("device.key"), device);
    let actor = format!("hub:{}", hub.public());
    let saved = read_json(&root.join("handoff-applied.json"));
    let client = applied_client(
        root,
        uid,
        &actor,
        target,
        &saved["applied"],
        &hub.public().to_string(),
    );
    let attested = client.attest().await.unwrap();
    let sample = HealthClient::new(&attested).observe().await.unwrap();
    assert_eq!(sample.result().attempt_fence, AttemptFence::Clear);
    assert_eq!(sample.result().lifecycle, Lifecycle::Running);
    let mut profile =
        emergency_native::profile_with_stop(&root.join("producer"), uid, &actor, target, NEW_STOP);
    // Independently configured negative-control principal: old stop ID cannot be rearmed.
    let mut reused =
        emergency_native::profile(&root.join("producer"), uid, &actor, target)["principals"][0]
            .clone();
    reused["principal"] = json!("m3-reused");
    profile["principals"].as_array_mut().unwrap().push(reused);
    std::fs::write(root.join("handoff-config.json"), serde_json::to_vec(&json!({
        "hub":hub.public().to_string(),"device":device.public().to_string(),
        "identity_path":root.join("device.key"),"authority_path":root.join("device.db"),
        "validator_path":validator,"wal_root":root.join("wal"),"quarantine":root.join("device-quarantine"),
        "catalog":[],"grants":{"coglet":target,"operations":[],"resources":[]},
        "kill_switch":root.join("kill.json"),"invite":null,"profile":profile,
        "targets":{(target):{"grant_generation":1,"delegation_generation":1,
            "native_schedule":{"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8388608,"stack_bytes":65536}}}
    })).unwrap()).unwrap();
}

// Durable reducer snapshots distinguish producer sample age from supervisor
// observation gaps. Decode JSON evidence only for diagnostics; the consumer
// still validates and retains the original bytes independently.
fn probation_diagnostics(root: &Path, operation: &str) -> Value {
    let db = rusqlite::Connection::open(root.join("router/kernel.db")).unwrap();
    let mut query = db.prepare("SELECT sequence,decision,snapshot,health,revoke FROM promotion_probation_history WHERE operation=?1 ORDER BY sequence").unwrap();
    let history: Vec<Value> = query
        .query_map([operation], |r| {
            let snapshot: Option<Vec<u8>> = r.get(2)?;
            let health: Option<Vec<u8>> = r.get(3)?;
            let revoke: Option<Vec<u8>> = r.get(4)?;
            Ok(
                json!({"sequence":r.get::<_, i64>(0)?,"decision":r.get::<_, String>(1)?,
            "snapshot":snapshot.map(|s| serde_json::from_slice::<Value>(&s).unwrap()),
            "health":health.map(|s| serde_json::from_slice::<Value>(&s).unwrap()),
            "revoke":revoke.map(|s| serde_json::from_slice::<Value>(&s).unwrap())}),
            )
        })
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    let mut query = db.prepare("SELECT record FROM audit ORDER BY id").unwrap();
    let audit: Vec<Value> = query
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|r| serde_json::from_str::<Value>(&r.unwrap()).unwrap())
        .filter(|r| r["operation_id"] == operation && r["method"] == "operator.promotion_probation")
        .collect();
    json!({"native_probation_diagnostics":{"history":history,"audit":audit}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "private helper invoked by managed_restart_native only"]
async fn embedded_child() {
    assert!(
        std::env::var_os(CHILD_ENV).is_some(),
        "test-owned rendezvous required"
    );
    exercise(None, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicitly built native COGLET_TEST_COGLETD; real process kill/handoff"]
async fn managed_restart_native() {
    tokio::time::timeout(Duration::from_secs(120), proof(false))
        .await
        .expect("bounded native handoff proof");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicitly built native COGLET_TEST_COGLETD; real missed-health containment"]
async fn managed_restart_missed_health_native() {
    tokio::time::timeout(Duration::from_secs(120), proof(true))
        .await
        .expect("bounded native missed-health proof");
}

async fn proof(miss_health: bool) {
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
                "managed_restart::embedded_child",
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
        .secret_key(hub_key)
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
                assert_eq!(status["result"]["state"], "running", "{status}");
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
    if miss_health {
        // Deliberately miss the UNCHANGED pinned 100ms deadline. The next
        // authenticated, enabled sample must not rescue an expired probation.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let late = health.observe().await.unwrap();
        assert_eq!(late.result().lifecycle, Lifecycle::Running);
        assert_eq!(late.result().output_lease_state, OutputLeaseState::Enabled);
        let SupervisionDecision::RollbackRequired(ack) =
            kernel.check_promotion_probation(&supervisor).await.unwrap()
        else {
            panic!("missed deadline must revoke, never observe/stabilize");
        };
        assert_eq!(ack.daemon_instance(), attested.daemon_instance());
        assert_eq!(ack.lease(), RevokedLease::Revoked);
        assert!(ack.in_flight_drained());
        assert_eq!(ack.durability(), RevokeDurability::Recorded);
        let diagnostics = probation_diagnostics(&root, operation);
        eprintln!("{diagnostics}");
        let diagnostic = &diagnostics["native_probation_diagnostics"];
        assert_eq!(
            diagnostic["audit"].as_array().unwrap().last().unwrap()["reason"],
            "probation_limit"
        );
        let history = diagnostic["history"].as_array().unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0]["decision"], "observing");
        assert_eq!(history[1]["decision"], "rollback_required");
        let snapshot = &history[1]["snapshot"]["reducer"];
        assert_eq!(snapshot["limits"]["health_timeout_ms"], 100);
        assert_eq!(snapshot["limits"]["health_interval_ms"], 10);
        assert_eq!(snapshot["limits"]["window_ms"], 1000);
        assert_eq!(snapshot["step_failures"], "0");
        assert_eq!(snapshot["budget_violations"], "0");
        assert_eq!(snapshot["consecutive_failures"], "0");
        let retained = &history[1]["health"]["result"];
        assert_eq!(retained["lifecycle"], "running");
        assert_eq!(retained["output_lease_state"], "enabled");
        assert_eq!(retained["attempt_fence"], "clear");
        assert_eq!(retained["code_pending"], false);
        assert_eq!(
            retained["counters"],
            json!({"attempted":0,"committed":0,"failed":0,"budget_exceeded":0})
        );
        let now: u64 = snapshot["last_now"].as_str().unwrap().parse().unwrap();
        let last: u64 = snapshot["last_sample"]["at"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!(now.checked_sub(last).unwrap() >= 100);
        let closed = health.observe().await.unwrap();
        assert_eq!(
            closed.result().output_lease_state,
            OutputLeaseState::Revoked
        );
        assert_eq!(closed.result().attempt_fence, AttemptFence::Clear);
        assert_eq!(client.attest().await.unwrap().result(), original);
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
        assert_eq!(state, "rollback_required");
        assert_eq!(
            db.query_row("SELECT count(*) FROM promotion_lkg_snapshots", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            emergency.reconcile_stop().await.unwrap(),
            StopReconciliation::Stopped {
                operation_id: NEW_STOP.into()
            }
        );
        eprintln!(
            "native missed-health: fresh enabled health cannot rescue expired probation; reserved revoke durable; original new-stop reconciled; no stable/LKG or code movement"
        );
        server.abort();
        router.close().await;
        return;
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
    eprintln!("probation timings: {timings:?}");
    let diagnostics = probation_diagnostics(&root, operation);
    eprintln!("{diagnostics}");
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
    let source = root.join("source");
    let wat = format!("{WAT}\n;; successor source revision\n");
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
                caller,
                coglet_proto::wire::encode(&json!({"version":"0.1","op":"promote",
            "correlation_id":"d4".repeat(16),"coglet":target,
            "proposal_id":proposed["result"]["proposal_id"],"expected_generation":13}))
                .unwrap(),
                basis,
                authority,
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        admitted["ok"], true,
        "real stable-to-successor admission: {admitted}"
    );
    let (next, live, state): (String, String, String) = db
        .query_row(
            "SELECT generation,live_commit,state FROM promotion_state WHERE target=?1",
            [target],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(next, "14");
    assert_eq!(
        json!(live),
        original["commit"],
        "admission is not activation"
    );
    assert_eq!(state, "activating");
    assert_eq!(
        handler
            .installed_patch_basis(target, &reader)
            .await
            .unwrap()
            .applied(),
        original
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_lkg_snapshots", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    server.abort();
    router.close().await;
}
