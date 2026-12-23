//! Trusted-local Optimizer process owner, native daemon recovery, then in-process
//! installed successor dispatch. Fixture gate/build authority is not M3 freeze.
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
pub(super) fn guest_wat(message: &str) -> String {
    let marker = json!({"level":"info","message":message,"fields":{}});
    let marker_bytes = coglet_runtime::cbor(&marker).unwrap();
    let escaped: String = marker_bytes.iter().map(|b| format!("\\{b:02x}")).collect();
    format!(
        r#"(module
      (import "coglet_v0" "log" (func $log (param i32 i32) (result i32)))
      (memory (export "memory") 1 2)
      (data (i32.const 1024) "{escaped}")
      (func (export "abi_alloc") (param i32) (result i32) i32.const 4096)
      (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
        i32.const 1024 i32.const {} call $log))"#,
        marker_bytes.len()
    )
}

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
    let mut a = coglet_hub::kernel::promotion::local_restart::ManagedDaemon::spawn(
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
            .stderr(child_log),
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(70), async {
        while !ready.exists() {
            assert!(
                a.try_wait().unwrap().is_none(),
                "A exited: {}",
                std::fs::read_to_string(&log).unwrap()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|e| panic!("A boundary {e}: {}", std::fs::read_to_string(&log).unwrap()));
    let root = std::path::PathBuf::from(std::fs::read_to_string(&ready).unwrap());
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
    let uid = unsafe { libc::geteuid() };
    let actor = format!("hub:{}", config["hub"].as_str().unwrap());
    let target = config["grants"]["coglet"].as_str().unwrap();
    let old_client = applied_client(
        &root,
        uid,
        &actor,
        target,
        original,
        config["hub"].as_str().unwrap(),
    );
    let old_emergency = EmergencyClient::new(emergency_native::binding(
        &root.join("producer"),
        uid,
        &actor,
        target,
    ))
    .unwrap();
    // A mismatched scope is denied before any signal or replacement spawn.
    let mut wrong = emergency_native::binding(&root.join("producer"), uid, &actor, target);
    wrong.ticket = Some("foreign-ticket".into());
    assert!(
        a.retire_for_restart(
            old_client.clone(),
            config["device"].as_str().unwrap().parse().unwrap(),
            EmergencyClient::new(wrong).unwrap()
        )
        .await
        .is_err()
    );
    assert!(a.try_wait().unwrap().is_none());
    // Product code owns revoke/drain, kill and reap. No test-owned process kill.
    a.retire_for_restart(
        old_client,
        config["device"].as_str().unwrap().parse().unwrap(),
        old_emergency,
    )
    .await
    .unwrap();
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
    let mut b = a;
    b.launch_replacement(
        Command::new(binary)
            .arg("--router-service")
            .arg(root.join("handoff-config.json"))
            .env("TOKIO_WORKER_THREADS", "2")
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(&b_log).unwrap()),
    )
    .unwrap();
    assert!(
        b.launch_replacement(&mut Command::new("/never-spawn-a-second-replacement"))
            .is_err()
    );
    let connection = tokio::time::timeout(Duration::from_secs(20), async {
        router.accept().await.unwrap().await.unwrap()
    })
    .await
    .unwrap_or_else(|e| {
        panic!(
            "B connection {e}; status {:?}; {}",
            b.try_wait().unwrap(),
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
    // Qualify changed generation-13 Wasm executing in the STOCK replacement
    // daemon, not idle health or tree equality. The original stop/start below
    // resets the authorized pause before probation; no extra start ID is minted.
    assert_ne!(
        original["executable_sha256"],
        hash(&wat::parse_str(WAT).unwrap())
    );
    let paused13 = session
        .request(
            json!({"method":"manage.pause","target":target,"correlation_id":"c8".repeat(16),
        "timeout_ms":10000,"context":{"actor":actor},"params":{}}),
        )
        .await
        .unwrap();
    assert_eq!(paused13["result"]["state"], "applied", "{paused13}");
    let executed13 = session
        .request(
            json!({"method":"manage.step","target":target,"correlation_id":"c9".repeat(16),
        "timeout_ms":10000,"context":{"actor":actor},"params":{}}),
        )
        .await
        .unwrap();
    assert_eq!(
        executed13["result"]["receipt"]["state"], "applied",
        "{executed13}"
    );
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

    assert_eq!(
        client.attest().await.unwrap().result(),
        original,
        "fresh start never replaces code provenance"
    );
    // Shipped recovery reconciles the original stop and applies the fresh start,
    // keeping the replacement gate closed until the explicit enable boundary.
    let recovered = b
        .recover_closed(&session, &emergency, &"d1".repeat(16))
        .await
        .unwrap();
    assert_eq!(recovered.result(), original);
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
    let recovered = b.enable_recovered().await.unwrap();
    assert_eq!(recovered.result(), original);
    assert_eq!(recovered.daemon_instance(), attested.daemon_instance());
    // Same instance is already enabled, never reset/rearmed by another recovery.
    assert!(
        b.recover_closed(&session, &emergency, &"d5".repeat(16))
            .await
            .is_err()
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
            json!({"attempted":1,"committed":1,"failed":0,"budget_exceeded":0})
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
    b.retire(&emergency).await.unwrap();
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
    let service13 = handler.share_service(target).unwrap();
    let records13 = service13.lock().unwrap().records().to_vec();
    let record13 = records13
        .last()
        .expect("stock restarted daemon executed replacement Wasm");
    assert_eq!(record13["status"], "committed", "{record13}");
    assert_eq!(record13["code_hash"], original["executable_sha256"]);
    assert!(record13["usage"]["compute"].as_u64().unwrap() > 0);
    assert_eq!(
        record13["calls"][0]["argument"]["message"], "replacement-wasm-generation-13",
        "real stock daemon guest marker after restart"
    );
    let source = root.join("source");
    let marker = json!({"level":"info","message":"replacement-wasm-generation-14","fields":{}});
    let wat = guest_wat("replacement-wasm-generation-14");
    let successor_wasm = wat::parse_str(&wat).unwrap();
    let successor_hash = hash(&successor_wasm);
    assert_ne!(
        json!(successor_hash),
        original["executable_sha256"],
        "actual changed executable, not comment/tree equality"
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
            successor_hash.clone(),
        ),
    )
    .unwrap();
    let request = coglet_hub::build::BuildRequest {
        source_tree: source_tree(&source),
        profile_id: "successor-fixture".into(),
    };
    let candidate = builder.compile(&request).unwrap().code_revision().unwrap();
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
        wasm: successor_hash.clone(),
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
                authority.clone(),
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
    let _ = server.await;
    // The sole-Store snapshot above crossed only the trusted in-process API.
    // Connect the freshly reopened receiver normally; no basis socket RPC.
    handler.recover_running().await.unwrap();
    handler
        .bind_producer_endpoint(tokio::runtime::Handle::current())
        .unwrap()
        .start()
        .unwrap();
    let device_key = SecretKey::from_bytes(
        &std::fs::read(root.join("device.key"))
            .unwrap()
            .try_into()
            .unwrap(),
    );
    let endpoint = LifecyclePeer::bind(device_key).await.unwrap();
    let (embedded, device_session, session) =
        LifecyclePeer::connect(endpoint.clone(), &router, Arc::new(handler.clone()))
            .await
            .unwrap();
    let incoming = session.clone();
    let serving_kernel = kernel.clone();
    let embedded_server = tokio::spawn(async move {
        let _ = incoming.serve(Arc::new(serving_kernel)).await;
    });
    let enrolled = device_session
        .request(json!({"method":"hub.enroll","target":null,
        "correlation_id":"d7".repeat(16),"timeout_ms":10000,
        "params":{"invite":null,"offer":{"versions":["2.0"]}}}))
        .await
        .unwrap();
    assert_eq!(enrolled["type"], "reply", "{enrolled}");
    let successor_operation: String = db
        .query_row(
            "SELECT operation_id FROM promotion_signing_reservations WHERE request_id=?1",
            ["d4".repeat(16)],
            |r| r.get(0),
        )
        .unwrap();
    let delegation: String = db
        .query_row(
            "SELECT signed FROM proto_delegations WHERE coglet=?1",
            [target],
            |r| r.get(0),
        )
        .unwrap();
    let signer = Arc::new(SuccessorSigner {
        builder,
        request,
        sign: coglet_hub::build::SignRequest {
            uid,
            operation_id: successor_operation.clone(),
            delegation_id: "fixture".into(),
            base: Some(original["commit"].as_str().unwrap().into()),
            generation: 14,
        },
        delegation: Delegation {
            id: "fixture".into(),
            signed: serde_json::from_str(&delegation).unwrap(),
        },
        key: SecretKey::from_bytes(
            &std::fs::read(root.join("hub.key"))
                .unwrap()
                .try_into()
                .unwrap(),
        ),
        root: root.join("router"),
    });
    let mut received = kernel
        .dispatch_promotion(
            target,
            &successor_operation,
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while received["result"]["state"] == "queued" {
        assert!(tokio::time::Instant::now() < deadline, "{received}");
        tokio::task::yield_now().await;
        received = kernel
            .dispatch_promotion(
                target,
                &successor_operation,
                session.clone(),
                authority.clone(),
                signer.clone(),
            )
            .await
            .unwrap();
    }
    assert_eq!(received["result"]["state"], "applied", "{received}");
    let basis14 = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    assert_eq!(basis14.applied_generation(), 14);
    assert_eq!(basis14.applied()["executable_sha256"], successor_hash);
    assert_eq!(
        basis14.applied()["code"]["operation_id"],
        successor_operation
    );
    assert_eq!(
        basis14.applied()["code"]["scope"],
        original["code"]["scope"],
        "exact original actor/ticket/method scope, not admission alone"
    );
    assert_eq!(
        hex::decode(&basis14.files()["bin/step.wasm"]).unwrap(),
        successor_wasm
    );
    let paused = session
        .request(
            json!({"method":"manage.pause","target":target,"correlation_id":"d8".repeat(16),
        "timeout_ms":10000,"context":{"actor":reader.actor},"params":{}}),
        )
        .await
        .unwrap();
    assert_eq!(
        paused["result"]["state"], "applied",
        "manage.step requires an authorized pause: {paused}"
    );
    let step_id = "d6".repeat(16);
    let step = session
        .request(
            json!({"method":"manage.step","target":target,"correlation_id":step_id,
        "timeout_ms":10000,"context":{"actor":reader.actor},"params":{}}),
        )
        .await
        .unwrap();
    assert_eq!(
        step["result"]["receipt"]["state"], "applied",
        "actual replacement guest: {step}"
    );
    let service = handler.share_service(target).unwrap();
    let records = service.lock().unwrap().records().to_vec();
    let record = records
        .last()
        .expect("native replacement produced a journal");
    assert_eq!(record["status"], "committed", "{record}");
    assert_eq!(record["code_hash"], successor_hash, "{record}");
    assert!(
        record["usage"]["compute"].as_u64().unwrap() > 0,
        "measured native execution: {record}"
    );
    assert_eq!(record["calls"][0]["op"], "log", "{record}");
    assert_eq!(
        record["calls"][0]["argument"], marker,
        "new guest's observable effect, absent from no-op predecessor"
    );
    assert_eq!(record["calls"][0]["result"], 0);
    let after_retry = session
        .request(
            json!({"method":"manage.step","target":target,"correlation_id":step_id,
        "timeout_ms":10000,"context":{"actor":reader.actor},"params":{}}),
        )
        .await
        .unwrap();
    assert_eq!(after_retry["result"], step["result"]);
    assert_eq!(
        service.lock().unwrap().records(),
        records,
        "original receipt retry never executes again"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_lkg_snapshots", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1,
        "activation does not silently overwrite retained stable LKG"
    );
    eprintln!(
        "replacement native Wasm executed: generation 14, original scope, changed hash {successor_hash}, guest marker, nonzero compute, original step receipt dedup"
    );
    embedded_server.abort();
    let _ = embedded_server.await;
    embedded.close().await;
    endpoint.close().await;
    router.close().await;
}

struct SuccessorSigner {
    builder: coglet_hub::build::Builder,
    request: coglet_hub::build::BuildRequest,
    sign: coglet_hub::build::SignRequest,
    delegation: Delegation,
    key: SecretKey,
    root: std::path::PathBuf,
}
impl coglet_hub::kernel::promotion::PromotionBoundary for SuccessorSigner {
    fn prepare(
        &self,
        binding: &coglet_hub::kernel::promotion::GateBinding,
        generation: u64,
    ) -> coglet_hub::Result<coglet_hub::kernel::promotion::BoundaryIntent> {
        assert_eq!(generation, self.sign.generation);
        assert_eq!(binding.base, self.sign.base);
        let mut store = coglet_hub::Store::open(self.root.join("kernel.db"))?;
        let retained = store.installed_promotion_snapshot(&self.sign.operation_id)?;
        let authority = Authority::open(self.root.join("kernel.db"))?;
        let artifact = self
            .builder
            .compile(&self.request)?
            .sign_reserved_installed_and_retain(
                &mut store,
                &self.sign,
                &self.delegation,
                &self.key,
                &authority,
                || Some(NOW),
            )?;
        Ok(coglet_hub::kernel::promotion::BoundaryIntent {
            sha256: hash(&artifact.patch),
            patch: artifact.patch,
            base_files: retained.snapshot().files.clone(),
        })
    }
}
