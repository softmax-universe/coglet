//! Authentic world authority remains in the trusted Optimizer parent while a
//! stopped receiver is observed in-process and stock native receivers cold-start.
//! This is a joined healthy-LKG control, NOT the six-gate freeze or rollback proof.
use super::world_installed::native;
use super::*;
use coglet_hub::{
    Store,
    build::operator::{AuthorityEpoch, Operator, OperatorPin},
    build::{Candidate, SignRequest},
    kernel::promotion::{
        BoundaryIntent, GateBinding, PromotionBoundary, PromotionCaller,
        durable_probation::{ProbationSupervisor, SupervisionDecision},
        local_applied::{AppliedBinding, AppliedClient},
        local_emergency::EmergencyClient,
        local_health::{AttemptFence, HealthClient, OutputLeaseState},
        local_restart::ManagedDaemon,
    },
};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "private bootstrap child; selected only by the native parent"]
async fn bootstrap_child() {
    assert!(std::env::var_os(managed_restart::CHILD_ENV).is_some());
    exercise_mode(None, false, false, Some("gridbot-bootstrap")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit compiled world and stock native lifecycle; original live authority/clock"]
async fn native_world_live_authority_qualifies_lkg_across_cold_receiver() {
    tokio::time::timeout(Duration::from_secs(240), isolated_proof())
        .await
        .expect("bounded original-authority healthy LKG proof");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "private proof child; parent must reap producer threads before custody cleanup"]
async fn proof_child() {
    assert!(std::env::var_os("COGLET_TEST_WORLD_LKG_CUSTODY").is_some());
    proof(false, false, true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit native missing-observation timeout; original authority and unchanged deadline"]
async fn native_world_fresh_health_cannot_rescue_missed_probation_timeout() {
    tokio::time::timeout(Duration::from_secs(180), owner::isolated_timeout_proof())
        .await
        .expect("bounded native supervisor timeout proof");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "private timeout child; parent owns process-group cleanup"]
async fn timeout_child() {
    assert!(std::env::var_os("COGLET_TEST_WORLD_LKG_CUSTODY").is_some());
    proof(true, false, true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit native effective-budget equality and actual retained restore"]
async fn native_world_budget_equality_restores_retained_lkg() {
    tokio::time::timeout(Duration::from_secs(240), owner::isolated_budget_proof())
        .await
        .expect("bounded native budget equality proof");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "private budget child; parent owns process-group cleanup"]
async fn budget_child() {
    assert!(std::env::var_os("COGLET_TEST_WORLD_LKG_CUSTODY").is_some());
    proof(false, true, true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit compiled world; same-owner encrypted apply then cold native healthy LKG only, NOT retained restore"]
async fn native_world_same_owner_apply_qualifies_healthy_lkg() {
    tokio::time::timeout(
        Duration::from_secs(240),
        owner::isolated_same_owner_lkg_proof(),
    )
    .await
    .expect("bounded same-owner apply and cold native LKG");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "private same-owner LKG proof child; parent owns process-group cleanup"]
async fn same_owner_lkg_child() {
    assert!(std::env::var_os("COGLET_TEST_WORLD_LKG_CUSTODY").is_some());
    proof(false, false, false, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "compiled surface-driven stable LKG followed by budget equality and actual retained restore; private-state review remains asserted"]
async fn native_world_surface_lkg_then_budget_equality_restores_retained_code() {
    tokio::time::timeout(
        Duration::from_secs(240),
        owner::isolated_surface_restore_proof(),
    )
    .await
    .expect("bounded surface LKG and retained budget restore");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "private surface-restore child; parent owns process-group cleanup"]
async fn surface_restore_child() {
    assert!(std::env::var_os("COGLET_TEST_WORLD_LKG_CUSTODY").is_some());
    proof(false, true, true, true).await;
}

#[path = "world_lifecycle_owner.rs"]
mod owner;
use owner::isolated_proof;

fn read(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
fn write(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}
fn assert_no_wal_handles(root: &Path) {
    // This is actual process-handle evidence, not an assumed exclusive process
    // prerequisite. InstalledPatchBasis owns only bytes; the temporary handler
    // must release its cached service/WAL before a native receiver may launch.
    for entry in std::fs::read_dir("/proc/self/fd").unwrap() {
        if let Ok(path) = std::fs::read_link(entry.unwrap().path()) {
            assert!(
                !path.starts_with(root.join("wal")),
                "retained WAL owner: {path:?}"
            );
        }
    }
}
fn stopped_handler(root: &Path, config: &Value) -> DeviceHandler {
    DeviceHandler::new(
        DeviceConfig {
            hub: config["hub"].as_str().unwrap().parse().unwrap(),
            device: config["device"].as_str().unwrap().parse().unwrap(),
            wal_root: root.join("wal"),
            quarantine: root.join("device-quarantine"),
            catalog: config["catalog"].clone(),
            grants: config["grants"].clone(),
            kill_switch: Some(root.join("kill.json")),
            targets: serde_json::from_value(config["targets"].clone()).unwrap(),
            adapter: None,
            profile: None, // NEVER bind a second producer endpoint.
        },
        Authority::open(root.join("device.db")).unwrap(),
        Path::new(config["validator_path"].as_str().unwrap()),
        Arc::new(|| Some(NOW)),
    )
    .unwrap()
}
fn client(root: &Path, config: &Value, applied: &Value) -> AppliedClient {
    AppliedClient::new(AppliedBinding {
        socket: root.join("producer"),
        producer_uid: unsafe { libc::geteuid() },
        principal: "m3-consumer".into(),
        actor: format!("hub:{}", config["hub"].as_str().unwrap()),
        target: config["grants"]["coglet"].as_str().unwrap().into(),
        ticket: None,
        generation: applied["generation"].as_u64().unwrap(),
        commit: applied["commit"].as_str().unwrap().into(),
        executable_sha256: applied["executable_sha256"].as_str().unwrap().into(),
        router: config["hub"].as_str().unwrap().into(),
    })
    .unwrap()
}
fn emergency(root: &Path, config: &Value, stop: &str) -> EmergencyClient {
    let mut binding = emergency_native::binding(
        &root.join("producer"),
        unsafe { libc::geteuid() },
        &format!("hub:{}", config["hub"].as_str().unwrap()),
        config["grants"]["coglet"].as_str().unwrap(),
    );
    binding.stop_operation_id = stop.into();
    EmergencyClient::new(binding).unwrap()
}
fn command(root: &Path, label: &str) -> Command {
    let mut command =
        Command::new(std::env::var_os("COGLET_TEST_COGLETD").expect("explicit native binary"));
    command
        .arg("--router-service")
        .arg(root.join("handoff-config.json"))
        .env("TOKIO_WORKER_THREADS", "2")
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(root.join(format!("{label}.log"))).unwrap());
    command
}
async fn connect(
    router: &Endpoint,
    kernel: &Kernel,
    target: &str,
    actor: &str,
) -> (
    coglet_proto::transport::Session,
    tokio::task::JoinHandle<()>,
) {
    let connection = tokio::time::timeout(Duration::from_secs(20), async {
        router.accept().await.unwrap().await.unwrap()
    })
    .await
    .expect("stock native connection");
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
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = session
                .request(json!({"method":"hub.status","target":target,
                "correlation_id":"f0".repeat(16),"timeout_ms":1000,
                "context":{"actor":actor},"params":{}}))
                .await
                .unwrap();
            if status["type"] == "reply" {
                break;
            }
            assert_eq!(status["error"]["code"], "unauthenticated", "{status}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("stock native enrollment");
    (session, server)
}
async fn proof(
    miss_observation: bool,
    budget_failure: bool,
    restore_after_lkg: bool,
    exercise_surface: bool,
) {
    assert!(!exercise_surface || !miss_observation);
    let rendezvous = tempfile::tempdir().unwrap();
    let ready = rendezvous.path().join("ready");
    let child_log = std::fs::File::create(rendezvous.path().join("bootstrap.log")).unwrap();
    let mut bootstrap = Daemon(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "world_lifecycle::bootstrap_child",
                "--nocapture",
            ])
            .env(managed_restart::CHILD_ENV, &ready)
            .stdout(child_log.try_clone().unwrap())
            .stderr(child_log)
            .spawn()
            .unwrap(),
    );
    tokio::time::timeout(Duration::from_secs(70), async {
        while !ready.exists() {
            assert!(
                bootstrap.0.try_wait().unwrap().is_none(),
                "bootstrap exited: {}",
                std::fs::read_to_string(rendezvous.path().join("bootstrap.log")).unwrap()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("original DEV-only deployment boundary");
    let root = std::path::PathBuf::from(std::fs::read_to_string(&ready).unwrap());
    std::fs::write(
        std::env::var_os("COGLET_TEST_WORLD_LKG_CUSTODY").unwrap(),
        root.to_str().unwrap(),
    )
    .unwrap();
    let original = read(&root.join("handoff-applied.json"))["applied"].clone();
    let mut config = read(&root.join("handoff-config.json"));
    // Bootstrap is not behavioral evidence. Its whole process (all handlers,
    // endpoints and WAL owners) dies before any genuine candidate is evaluated.
    drop(bootstrap);
    assert_no_wal_handles(&root);
    let key = SecretKey::from_bytes(
        &std::fs::read(root.join("hub.key"))
            .unwrap()
            .try_into()
            .unwrap(),
    );
    let router = Endpoint::builder(presets::Minimal)
        .secret_key(key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let router_root = root.join("router");
    let kernel = Kernel::open(&router_root, router.id(), Arc::new(|| Some(NOW))).unwrap();
    let uid = unsafe { libc::geteuid() };
    let target = config["grants"]["coglet"].as_str().unwrap().to_owned();
    let actor = format!("hub:{}", router.id());
    let (build, _protected) =
        native::live_build("gridbot", &target, config["device"].as_str().unwrap());
    let candidate = build.builder.compile(&build.request).unwrap();
    let revision = "a4".repeat(16);
    let qualified = candidate
        .optimizer_build(
            "repo:game",
            Some(original["commit"].as_str().unwrap().into()),
            &revision,
        )
        .unwrap();
    let scope = qualified.scope().clone();
    let qualified_files = qualified.files().clone();
    let suite = native::suite(native::deployment(), "gridbot", 1);
    let mut store = Store::open(router_root.join("kernel.db")).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    // One original OS-domain owner covers every distinct candidate and restore
    // below, including receiver cold lifecycles. Never reconstruct its source.
    let evidence_clock =
        coglet_hub::kernel::promotion::SupervisorEvidenceSession::begin(&mut store).unwrap();
    let authority_expiry = evidence_clock
        .now_ms()
        .unwrap()
        .checked_add(60_000)
        .unwrap();
    let operator = Operator::new_with_supervisor_clock(
        OperatorPin {
            uid,
            actor: actor.clone(),
            state_preservation: Some(coglet_hub::build::operator::PrivateStateReview {
                scope: scope.clone(),
                evidence_ref: "fixture:asserted-state-review-not-production-proof".into(),
                decision: coglet_hub::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
            }),
            scope: scope.clone(),
            replay: suite.pin().unwrap(),
            ticket: None,
            epoch: 1,
            expires_at_ms: authority_expiry,
        },
        ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key(),
        epoch,
        &evidence_clock,
    )
    .unwrap();
    let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
    let mut authority = Arc::new(
        operator
            .evaluate_world(&mut store, &peer, qualified, suite, None)
            .unwrap(),
    );
    assert_eq!(authority.report().status, "passed");
    let native_db = rusqlite::Connection::open(router_root.join("kernel.db")).unwrap();
    super::world_installed::retain_evidence(
        "gridbot-pre-probation",
        &store,
        &native_db,
        &json!({"status":"evaluated","admission":false}),
        None,
        &authority.report().evidence_ref,
    );
    // No daemon is alive here. This is trusted-local in-process embedding of the
    // unchanged receiver custody, NOT a basis RPC or deserialized caller report.
    let handler = stopped_handler(&root, &config);
    let basis = operator.installed_basis(&peer, &handler).await.unwrap();
    assert_eq!(basis.applied(), &original);
    let admission = Arc::new(
        handler
            .admit_installed_patch(
                operator.installed_basis(&peer, &handler).await.unwrap(),
                qualified_files.clone(),
            )
            .await
            .unwrap(),
    );
    Arc::get_mut(&mut authority)
        .unwrap()
        .attach_installed_manifest(admission.clone())
        .unwrap();
    let timed = Arc::new(authority_timing::TimedAuthority::new(authority.clone()));
    // Keep this ORIGINAL receiver live through all NEW-effect checks, signing,
    // encrypted send and actual receipt. No producer listener is bound here.
    let device_key = SecretKey::from_bytes(
        &std::fs::read(root.join("device.key"))
            .unwrap()
            .try_into()
            .unwrap(),
    );
    let endpoint = LifecyclePeer::bind(device_key).await.unwrap();
    let observed = Arc::new(dispatch_observation::ObservedReceiver::new(handler.clone()));
    let (temporary_peer, device_session, session) =
        LifecyclePeer::connect(endpoint, &router, observed.clone())
            .await
            .unwrap();
    let incoming = session.clone();
    let serving_kernel = kernel.clone();
    let temporary_server = tokio::spawn(async move {
        let _ = incoming.serve(Arc::new(serving_kernel)).await;
    });
    let enrolled = device_session
        .request(json!({"method":"hub.enroll","target":null,
        "correlation_id":"f0".repeat(16),"timeout_ms":1000,
        "params":{"offer":{"versions":["2.0"]},"invite":null}}))
        .await
        .unwrap();
    assert_eq!(enrolled["type"], "reply", "{enrolled}");
    config["hub_addr"] = json!(router.addr().ip_addrs().next().unwrap());
    let old_stop = "ea".repeat(16);
    let future_stop = "eb".repeat(16);
    config["profile"] = emergency_native::profile_with_stop(
        &root.join("producer"),
        uid,
        &actor,
        &target,
        &old_stop,
    );
    write(&root.join("handoff-config.json"), &config);
    // Initial adoption was retained by the authentic bootstrap producer before
    // its process was killed. No native daemon co-owns this temporary WAL.
    kernel
        .bind_policy_registry(&target, "application", "repo:game")
        .await
        .unwrap();
    let policy = json!({"version":"0.1","status":"DRAFT","coglet":target,"revision":revision,
        "control_role":"application","human_approval":false,
        "gates":[{"kind":"journal_replay","suite":"native-world-v1","max_age_ms":10000},
                 {"kind":"headless_game","suite":"native-world-v1","max_age_ms":10000}],
        "probation":{"window_ms":1000,"health_interval_ms":10,"health_timeout_ms":100,
            "max_consecutive_failures":2,"max_step_failures":3,"max_budget_violations":1}});
    kernel
        .install_policy(coglet_proto::wire::encode(&policy).unwrap(), None)
        .await
        .unwrap();
    let caller = PromotionCaller {
        actor: actor.clone(),
        ticket: None,
    };
    let proposed = coglet_proto::wire::decode(
        &kernel
            .promotion_request(
                caller.clone(),
                coglet_proto::wire::encode(
                    &json!({"version":"0.1","op":"propose","correlation_id":"f1".repeat(16),
            "coglet":target,"candidate":scope.candidate,"base":original["commit"],
            "expected_generation":original["generation"],"policy_revision":revision,
            "gates":authority.reports().collect::<Vec<_>>()}),
                )
                .unwrap(),
                timed.clone(),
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
                coglet_proto::wire::encode(
                    &json!({"version":"0.1","op":"promote","correlation_id":"f2".repeat(16),
            "coglet":target,"proposal_id":proposed["result"]["proposal_id"],
            "expected_generation":original["generation"]}),
                )
                .unwrap(),
                basis,
                timed.clone(),
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(admitted["ok"], true, "{admitted}");
    let db = rusqlite::Connection::open(router_root.join("kernel.db")).unwrap();
    let (operation, generation): (String, String) = db.query_row(
        "SELECT operation_id,generation FROM promotion_signing_reservations WHERE request_id=?1",
        ["f2".repeat(16)], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    let generation = generation.parse::<u64>().unwrap();
    let registration: String = db
        .query_row(
            "SELECT config FROM registry WHERE target=?1",
            [&target],
            |r| r.get(0),
        )
        .unwrap();
    let registration: Value = serde_json::from_str(&registration).unwrap();
    let signer = Arc::new(Signer {
        store: Mutex::new(Store::open(router_root.join("kernel.db")).unwrap()),
        authority: Authority::open(router_root.join("kernel.db")).unwrap(),
        candidate: Mutex::new(Some(authority.qualify_installed(candidate).unwrap())),
        sign: SignRequest {
            uid,
            operation_id: operation.clone(),
            delegation_id: "fixture".into(),
            base: Some(original["commit"].as_str().unwrap().into()),
            generation,
        },
        delegation: Delegation {
            id: "fixture".into(),
            signed: registration["delegation"].clone(),
        },
        key,
        calls: AtomicUsize::new(0),
    });
    let first_dispatch = kernel
        .dispatch_promotion(
            &target,
            &operation,
            session.clone(),
            timed.clone(),
            signer.clone(),
        )
        .await;
    // Failure diagnostics must run after the detached driver relinquishes its
    // signer, not merely after the outer observer's timeout. Never retry it.
    let quiesced = tokio::time::timeout(Duration::from_secs(2), async {
        while Arc::strong_count(&signer) != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .is_ok();
    assert!(
        quiesced,
        "original dispatch driver did not retire; SQL diagnostics deliberately skipped: {first_dispatch:?}"
    );
    let diagnostic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        timed.retain("dispatch");
        dispatch_observation::retain(
            &root,
            &db,
            &observed,
            &operation,
            &first_dispatch,
            signer.calls.load(Ordering::SeqCst),
        );
    }));

    assert!(
        diagnostic.is_ok(),
        "dispatch diagnostic failed after original result: {first_dispatch:?}"
    );
    let mut dispatched = first_dispatch.unwrap();
    let receipt_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while dispatched["result"]["state"] == "queued" {
        assert!(
            tokio::time::Instant::now() < receipt_deadline,
            "{dispatched}"
        );
        tokio::task::yield_now().await;
        dispatched = kernel
            .dispatch_promotion(
                &target,
                &operation,
                session.clone(),
                timed.clone(),
                signer.clone(),
            )
            .await
            .unwrap();
    }
    super::world_installed::retain_evidence(
        "gridbot-same-owner-applied",
        &store,
        &db,
        &proposed,
        Some(&dispatched),
        &authority.report().evidence_ref,
    );
    assert_eq!(dispatched["result"]["state"], "applied", "{dispatched}");
    assert!(
        admission.check_current_for_new_effect().await.is_err(),
        "consumed old witness cannot authorize a new effect"
    );
    // Successful dispatch awaited its blocking Driver to completion. Close both
    // real transport tasks, drop all original handler owners, then OBSERVE WAL
    // quiescence; never keep a dead receiver as new-effect authority.
    temporary_server.abort();
    let _ = temporary_server.await;
    temporary_peer.close().await;
    drop(device_session);
    drop(session);
    drop(observed);
    drop(handler);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let open = std::fs::read_dir("/proc/self/fd").unwrap().any(|entry| {
                std::fs::read_link(entry.unwrap().path())
                    .is_ok_and(|p| p.starts_with(root.join("wal")))
            });
            if admission.basis().original_receiver_retired() && !open {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("actual original receiver/WAL owner retirement");
    assert_no_wal_handles(&root);
    let mut daemon = ManagedDaemon::spawn(&mut command(&root, "A")).unwrap();
    let (session, server) = connect(&router, &kernel, &target, &actor).await;
    let artifact = store.build_artifact(uid, &operation).unwrap().unwrap();
    assert_eq!(artifact.signed["base"], original["commit"]);
    let applied_binding = json!({"generation":generation,"commit":scope.candidate,"executable_sha256":scope.wasm_sha256});
    let applied_client = client(&root, &config, &applied_binding);
    let applied = applied_client.attest().await.unwrap();
    assert_eq!(applied.result()["receipt"], dispatched["result"]);
    assert_eq!(
        HealthClient::new(&applied)
            .observe()
            .await
            .unwrap()
            .result()
            .output_lease_state,
        OutputLeaseState::Closed
    );
    // A is a genuine COLD receiver with a never-enabled Closed gate. Start
    // once and enable it once under its pinned old-stop obligation. Otherwise
    // retire_for_restart has no actual old stop to reconcile on B. This does
    // not enable the temporary receiver's consumed gate or retry any guest.
    let started = session
        .request(json!({"method":"hub.start","target":target,
        "correlation_id":"e9".repeat(16),"timeout_ms":5000,
        "context":{"actor":actor},"params":{}}))
        .await
        .unwrap();
    assert_eq!(started["result"]["state"], "applied", "{started}");
    let enabled_a = emergency_native::raw(
        &root.join("producer"),
        &actor,
        &target,
        "enable_output_lease",
        json!({"generation":generation,"commit":scope.candidate,
            "executable_sha256":scope.wasm_sha256,"daemon_instance":applied.daemon_instance()}),
    )
    .await;
    if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        write(
            &std::path::PathBuf::from(evidence).join("cold-A-first-enable.json"),
            &json!({"start":started,"enable":enabled_a,"applied":applied.result(),
                "original_receiver_retired":admission.basis().original_receiver_retired(),
                "limitation":"first enable on cold A only; no rearm of temporary receiver; no probation begun yet"}),
        );
    }
    assert_eq!(enabled_a["ok"], true, "cold A first enable: {enabled_a}");
    let original_stop = emergency(&root, &config, &old_stop);
    daemon
        .retire_for_restart(applied_client.clone(), session.peer(), original_stop)
        .await
        .unwrap();
    server.abort();
    let _ = server.await;
    assert_no_wal_handles(&root);
    config["profile"] = emergency_native::profile_with_stop(
        &root.join("producer"),
        uid,
        &actor,
        &target,
        &future_stop,
    );
    if exercise_surface {
        cold_surface::configure(&root, &mut config, &target);
    }
    write(&root.join("handoff-config.json"), &config);
    daemon.launch_replacement(&mut command(&root, "B")).unwrap();
    let (session, server) = connect(&router, &kernel, &target, &actor).await;
    let stop = emergency(&root, &config, &future_stop);
    let recovered = daemon
        .recover_closed(&session, &stop, &"ec".repeat(16))
        .await
        .unwrap();
    assert_ne!(recovered.daemon_instance(), applied.daemon_instance());
    assert_eq!(recovered.result(), applied.result());
    let enabled = daemon.enable_recovered().await.unwrap();
    let sample = HealthClient::new(&enabled).observe().await.unwrap();
    assert_eq!(sample.result().attempt_fence, AttemptFence::Clear);
    assert_eq!(
        sample.result().output_lease_state,
        OutputLeaseState::Enabled
    );
    let supervisor = ProbationSupervisor::new(
        &operation,
        session.peer(),
        applied_client.clone(),
        stop.clone(),
    )
    .unwrap();
    let mut pilot = if exercise_surface {
        Some(cold_surface::Pilot::connect(&config, &target).await)
    } else {
        None
    };
    // SAME Arc authority, SAME original Operator and live monotonic source. No
    // persisted-report import, re-evaluation, fresh clock or deadline extension.
    let begin_started = std::time::Instant::now();
    let begin = kernel
        .begin_promotion_probation(&supervisor, timed.clone())
        .await;
    let begin_elapsed = begin_started.elapsed().as_micros();
    if !matches!(begin, Ok(SupervisionDecision::Observing)) {
        // Failure-only diagnostics, AFTER the original decision. Never extend a
        // timeout, repeat probation begin or replace an authority to get green.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            timed.retain("begin-refused");
            history::retain_refusal(&db, &operation);
            let guard: (String,String,String,bool,bool,bool) = db.query_row(
                "SELECT s.boot,s.origin_ms,s.high_ms,c.pending,c.reported,s.faulted FROM promotion_clock_check c JOIN promotion_supervisor_clock s USING(singleton)",[],
                |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).unwrap();
            if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
                write(
                    &std::path::PathBuf::from(evidence).join("probation-begin-refused.json"),
                    &json!({"decision":format!("{begin:?}"),"elapsed_micros":begin_elapsed,
                        "operation":operation,"report":authority.report(),"original_expiry_ms":authority_expiry,
                        "evidence_guard":guard,"source_after_decision":format!("{:?}",evidence_clock.now_ms()),
                        "limitation":"failure-only observation after original decision; no diagnosis of older runs lacking retained reason"}),
                );
            }
        }));
        panic!("authentic native probation begin refused after {begin_elapsed}us: {begin:?}");
    }
    if miss_observation {
        history::missed_observation(&kernel, &supervisor, &db, &operation).await;
        timed.retain("missed-observation");
        daemon.retire(&stop).await.unwrap();
        server.abort();
        let _ = server.await;
        router.close().await;
        return;
    }
    // One real schema-valid event runs through the stock daemon's UID surface
    // and native scheduler INSIDE this original window. No direct host seam,
    // counter injection, gate rearm, repeated begin or deadline extension.
    let surface_evidence = if let Some(pilot) = &mut pilot {
        Some(pilot.emit_once().await)
    } else {
        None
    };
    let mut cadence = tokio::time::interval(Duration::from_millis(10));
    cadence.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "bounded native probation"
        );
        cadence.tick().await;
        match kernel.check_promotion_probation(&supervisor).await.unwrap() {
            SupervisionDecision::Observing => {}
            SupervisionDecision::Stable => break,
            other => {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    timed.retain("check-refused");
                    history::retain_refusal(&db, &operation);
                }));
                panic!("authentic native probation refused: {other:?}");
            }
        }
    }
    timed.retain("stable");
    let state: (String, String, String) = db
        .query_row(
            "SELECT generation,live_commit,state FROM promotion_state WHERE target=?1",
            [&target],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        state,
        (
            generation.to_string(),
            scope.candidate.clone(),
            "stable".into()
        )
    );
    let files: Vec<u8> = db
        .query_row(
            "SELECT files FROM promotion_lkg_snapshots WHERE operation=?1",
            [&operation],
            |r| r.get(0),
        )
        .unwrap();
    let files: BTreeMap<String, String> = serde_json::from_slice(&files).unwrap();
    assert_eq!(files, qualified_files);
    assert_eq!(
        coglet_proto::manage_patch::code_tree_hash(&files).unwrap(),
        scope.candidate
    );
    assert_eq!(signer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM optimizer_native_evaluations_v1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        applied_client.attest().await.unwrap().result(),
        applied.result()
    );
    let history = healthy_history(&db, &operation, u64::from(exercise_surface));
    super::world_installed::retain_evidence(
        "gridbot-live-lkg",
        &store,
        &db,
        &proposed,
        Some(&dispatched),
        &authority.report().evidence_ref,
    );
    if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let evidence = std::path::PathBuf::from(evidence).join("gridbot-live-lkg");
        std::fs::create_dir_all(&evidence).unwrap();
        write(
            &evidence.join("lkg.json"),
            &json!({"operation":operation,"state":state,
            "applied":applied.result(),"old_daemon":applied.daemon_instance(),"new_daemon":enabled.daemon_instance(),
            "files":files,"signed":artifact.signed}),
        );
        write(&evidence.join("history.json"), &json!(history));
        if let Some(surface_evidence) = &surface_evidence {
            write(&evidence.join("surface-action.json"), surface_evidence);
        }
    }
    drop(pilot);
    daemon.retire(&stop).await.unwrap();
    server.abort();
    let _ = server.await;
    if restore_after_lkg {
        // B is killed and reaped above; its authenticated surface/WAL owner is
        // gone. The successor uses the existing no-adapter cold composition,
        // with IDENTICAL effective grants. Do not reuse B's stale socket or
        // pretend that the deliberate direct-host failure is a surface action.
        config.as_object_mut().unwrap().remove("adapter");
        restore::proof(
            &root,
            &config,
            &router,
            &kernel,
            &build.builder,
            &build.request,
            &revision,
            applied.result(),
            &files,
            &signer.key,
            budget_failure,
            &evidence_clock,
        )
        .await;
    }
    // All callbacks retained the same committed pending guard. Teardown is not
    // healthy retirement or host-death recovery; the child owner leaves pending.
    let guard: (bool,bool,bool) = db.query_row("SELECT c.pending,c.reported,s.faulted FROM promotion_clock_check c JOIN promotion_supervisor_clock s USING(singleton)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(guard, (true, false, false));
    let clock_now = evidence_clock.now_ms().unwrap();
    if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        write(
            &std::path::PathBuf::from(evidence).join("lifecycle-evidence-clock.json"),
            &json!({"guard_pending":guard.0,"guard_reported":guard.1,"guard_faulted":guard.2,
                "last_now_ms":clock_now,"stable_original_expiry_ms":authority_expiry,
                "limitation":"one live OS-domain session across distinct burned attempts and receiver cold lifecycles; no dead-owner authority reconstruction or clean retirement"}),
        );
    }
    router.close().await;
    eprintln!(
        "authentic compiled Gridbot qualified retained LKG generation {generation}; original live Operator/clock across cold native receiver; one evaluation, one signature"
    );
}
#[path = "world_authority_timing.rs"]
mod authority_timing;
#[path = "world_cold_surface.rs"]
mod cold_surface;
#[path = "world_dispatch_observation.rs"]
mod dispatch_observation;
#[path = "world_lifecycle_history.rs"]
mod history;
#[path = "world_lkg_restore.rs"]
mod restore;
use history::healthy_history;

struct Signer {
    store: Mutex<Store>,
    authority: Authority,
    candidate: Mutex<Option<Candidate>>,
    sign: SignRequest,
    delegation: Delegation,
    key: SecretKey,
    calls: AtomicUsize,
}
impl PromotionBoundary for Signer {
    fn prepare(
        &self,
        binding: &GateBinding,
        generation: u64,
    ) -> coglet_hub::Result<BoundaryIntent> {
        assert_eq!(self.calls.fetch_add(1, Ordering::SeqCst), 0);
        assert_eq!(generation, self.sign.generation);
        assert_eq!(binding.base, self.sign.base);
        let mut store = self.store.lock().map_err(|_| coglet_hub::Error::Denied)?;
        let snapshot = store.installed_promotion_snapshot(&self.sign.operation_id)?;
        let artifact = self
            .candidate
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .sign_reserved_installed_and_retain(
                &mut store,
                &self.sign,
                &self.delegation,
                &self.key,
                &self.authority,
                || Some(NOW),
            )?;
        Ok(BoundaryIntent {
            sha256: hash(&artifact.patch),
            patch: artifact.patch,
            base_files: snapshot.snapshot().files.clone(),
        })
    }
}
