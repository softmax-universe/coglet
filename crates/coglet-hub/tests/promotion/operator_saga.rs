//! Operator socket -> qualified builder -> encrypted manage.patch -> durable runtime.
//! The mock adapter owns a real iroh peer; DeviceHandler owns all effect receipts.
#![cfg(target_os = "linux")]
extern crate coglet_types as coglet_types;
use coglet_hub::{
    Kernel, Registration,
    build::{Delegation, Profile, Target},
    kernel::saga::{Executor, Recipe},
    operator::{
        server,
        service::{GrantPolicy, Provisioning, Service},
        socket::{OperatorSocket, StateLock},
    },
};
use coglet_mock::lifecycle::LifecyclePeer;
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    transport::{ALPN, OperationHandler, RequestContext},
};
use coglet_runtime::{DeviceConfig, DeviceHandler, TargetPin};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path, process::Command, sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[path = "../support/lifecycle.rs"]
mod lifecycle;
#[path = "../operator_saga/r3.rs"]
mod r3;
use lifecycle::{WAT, sign};

const NOW: u64 = 1_800_000_000;
const METHODS: [&str; 8] = [
    "manage.patch",
    "manage.pause",
    "manage.step",
    "hub.install",
    "hub.start",
    "hub.stop",
    "hub.status",
    "hub.receipt",
];
fn hash(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}
/// ADR-0035 code tree hash of the flat plain fixture source directory.
fn source_tree(root: &Path) -> String {
    let files: BTreeMap<String, String> = std::fs::read_dir(root)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().into_string().unwrap(),
                hex::encode(std::fs::read(e.path()).unwrap()),
            )
        })
        .collect();
    coglet_proto::manage_patch::code_tree_hash(&files).unwrap()
}
async fn call(root: &Path, request: &Value) -> Value {
    let mut stream = tokio::net::UnixStream::connect(root.join("operator.sock"))
        .await
        .unwrap();
    let bytes = serde_json::to_vec(request).unwrap();
    stream.write_u32(bytes.len() as u32).await.unwrap();
    stream.write_all(&bytes).await.unwrap();
    let len = stream.read_u32().await.unwrap();
    let mut bytes = vec![0; len as usize];
    stream.read_exact(&mut bytes).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}
struct CrashBoundary {
    handler: DeviceHandler,
    method: Option<&'static str>,
    armed: std::sync::atomic::AtomicBool,
    busy: std::sync::atomic::AtomicBool,
    not_ready: std::sync::atomic::AtomicBool,
    reached: tokio::sync::Notify,
    release: tokio::sync::Notify,
    requests: std::sync::Mutex<Vec<Value>>,
    receipts: std::sync::Mutex<Vec<(Value, Value, usize)>>,
}
impl CrashBoundary {
    async fn after(&self, request: &Value) {
        let selected = self.method == request["method"].as_str()
            || (self.method == Some("running")
                && request["method"] == "hub.status"
                && self
                    .requests
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|r| r["method"] == "hub.start"));
        if selected && self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.reached.notify_one();
            self.release.notified().await;
        }
    }
    fn record(&self, request: &Value) {
        self.requests.lock().unwrap().push(request.clone());
    }
}
impl OperationHandler for CrashBoundary {
    fn handle<'a>(
        &'a self,
        c: RequestContext,
        r: Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            self.record(&r);
            // Deterministic independent-stream negotiation race: a real peer
            // can refuse before selection without ever reaching its handler.
            if r["method"] == "hub.status"
                && self
                    .not_ready
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return json!({"type":"error","correlation_id":r["correlation_id"],"error":{"code":"unauthenticated","message":"protocol not selected","retryable":false,"details":{}}});
            }
            // Fault injection is denial before admission, never a success receipt.
            if r["method"] == "hub.install"
                && self.busy.swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return json!({"type":"error","correlation_id":r["correlation_id"],"error":{"code":"resource_exhausted","message":"fixture busy","retryable":true,"details":{}}});
            }
            let result = self.handler.handle(c, r.clone()).await;
            if r["method"] == "hub.receipt" {
                let observed_after = self.requests.lock().unwrap().len();
                self.receipts
                    .lock()
                    .unwrap()
                    .push((r.clone(), result.clone(), observed_after));
            }
            self.after(&r).await;
            result
        })
    }
    fn handle_manage<'a>(
        &'a self,
        c: RequestContext,
        r: Value,
        stream: coglet_proto::transport::ManageStream<'a>,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<Value, coglet_proto::transport::ManageError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            self.record(&r);
            // Real encrypted DeviceHandler manage path; never a local fixture receipt.
            let result = self.handler.handle_manage(c, r.clone(), stream).await;
            self.after(&r).await;
            result
        })
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_real_iroh_deploy_running_stop_status() {
    exercise(None, false).await;
}

#[cfg(feature = "optimizer-operator")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn installed_r3_uses_authenticated_operator_and_exact_native_evaluation() {
    exercise_with_operator(None, false, true).await;
}

#[cfg(feature = "optimizer-operator")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn installed_operator_approval_revocation_and_preissued_deadline_controls() {
    for mode in 1..=7 {
        exercise_lifecycle(None, false, true, None, false, 0, mode).await;
    }
}

#[cfg(feature = "optimizer-operator")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[cfg_attr(
    not(feature = "optimizer-operator"),
    ignore = "explicit native transform tools and compiled Factory guest"
)]
async fn optimizer_factory_guest_result_approval_and_installed_patch() {
    exercise_lifecycle(None, false, true, None, false, 0, 26).await;
}

#[cfg(feature = "optimizer-operator")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[cfg_attr(
    not(feature = "optimizer-operator"),
    ignore = "explicit native tools and compiled Factory; ticketed retained restore"
)]
async fn optimizer_factory_ticket_probation_and_automatic_rollback() {
    exercise_lifecycle(None, false, true, None, true, 26, 0).await;
}

#[cfg(feature = "optimizer-operator")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit compiled guests, protected world tools and authentic R3 CI provisioning"]
async fn gridbot_candidate_promotes_after_native_evaluation() {
    exercise_mode(None, false, true, Some("gridbot")).await;
}

#[cfg(feature = "optimizer-operator")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit compiled guests, protected world tools and authentic R3 CI provisioning"]
async fn cartpole_candidate_rejects_failed_evaluation() {
    exercise_mode(None, false, true, Some("cartpole")).await;
}

#[cfg(feature = "optimizer-operator")]
#[path = "operator_installed.rs"]
mod operator_installed;
/// Explicit binary acceptance: build cogletd with native-engine first and supply
/// COGLET_TEST_COGLETD. Never substitute the in-process handler for this proof.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires an explicitly built native cogletd; run with COGLET_TEST_COGLETD"]
async fn operator_cogletd_deploy_running_stop_status() {
    exercise(None, true).await;
}
struct Daemon(std::process::Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_saga_crash_each_stage() {
    // Status is the post-build/pre-push barrier: the artifact and every child
    // intent are durable, but no mutation has been sent yet.
    for method in [
        "hub.status",
        "manage.patch",
        "hub.install",
        "hub.start",
        "running",
    ] {
        exercise(Some(method), false).await;
    }
}
#[path = "emergency_native.rs"]
mod emergency_native;
#[path = "initial_native.rs"]
mod initial_native;
#[path = "installed_basis.rs"]
mod installed_basis;
#[path = "managed_restart.rs"]
mod managed_restart;

async fn exercise(crash: Option<&'static str>, daemon: bool) {
    exercise_with_operator(crash, daemon, false).await;
}

async fn exercise_with_operator(
    crash: Option<&'static str>,
    daemon: bool,
    qualified_operator: bool,
) {
    exercise_mode(crash, daemon, qualified_operator, None).await;
}

async fn exercise_mode(
    crash: Option<&'static str>,
    daemon: bool,
    qualified_operator: bool,
    world: Option<&str>,
) {
    exercise_lifecycle(crash, daemon, qualified_operator, world, false, 0, 0).await;
}

#[cfg(all(target_os = "linux", feature = "optimizer-operator"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit native tools; lifecycle seam only, not ADR rollback gate"]
async fn original_operator_survives_receiver_retirement() {
    exercise_lifecycle(None, false, true, None, true, 0, 0).await;
}

#[cfg(all(target_os = "linux", feature = "optimizer-operator"))]
#[path = "joined_rollback.rs"]
mod joined_rollback;

#[cfg(all(target_os = "linux", feature = "optimizer-operator"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit native tools; joined installed rollback qualification"]
async fn rollback_restores_last_known_good_with_new_generation() {
    for mode in 1..=4 {
        exercise_lifecycle(None, false, true, None, true, mode, 0).await;
    }
}

#[cfg(all(
    target_os = "linux",
    feature = "optimizer-operator",
    feature = "qualification-test-support"
))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn installed_original_clock_boot_change_denies_at_actual_key() {
    for mode in 8..=9 {
        exercise_lifecycle(None, false, true, None, false, 0, mode).await;
    }
}

#[cfg(all(target_os = "linux", feature = "optimizer-operator"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit native tools; joined audit/receipt/CAS qualification"]
async fn audit_and_receipts_survive_restart_atomically() {
    for mode in 10..=11 {
        exercise_lifecycle(None, false, true, None, false, 0, mode).await;
    }
}

#[cfg(all(target_os = "linux", feature = "optimizer-operator"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit native tools; joined policy/clock/authority controls"]
async fn policy_clock_and_authority_fail_closed() {
    for mode in [2, 3, 4, 6, 8, 9, 12, 13, 14, 15, 16, 17, 18, 19] {
        exercise_lifecycle(None, false, true, None, false, 0, mode).await;
    }
}

#[cfg(all(target_os = "linux", feature = "optimizer-operator"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit native tools; timeout, native counters and current completion"]
async fn probation_checks_timeout_before_expiry() {
    for mode in [20, 21, 22, 23, 24, 1] {
        exercise_lifecycle(None, false, true, None, true, mode, 0).await;
    }
}

async fn exercise_lifecycle(
    crash: Option<&'static str>,
    daemon: bool,
    qualified_operator: bool,
    world: Option<&str>,
    retire_receiver: bool,
    rollback_gate: u8,
    approval_control: u8,
) {
    #[cfg(not(feature = "optimizer-operator"))]
    assert!(!retire_receiver && approval_control == 0);
    #[cfg(not(all(target_os = "linux", feature = "optimizer-operator")))]
    assert_eq!(rollback_gate, 0);
    let root = tempfile::tempdir().unwrap();
    let router_root = root.path().join("router");
    std::fs::create_dir(&router_root).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&router_root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let key = SecretKey::generate();
    let device_key = SecretKey::generate();
    let coglet_key = SecretKey::generate();
    let target = format!("coglet:{}", coglet_key.public());
    let actor = format!("hub:{}", key.public());
    let router = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .secret_key(key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let endpoint = LifecyclePeer::bind(device_key.clone()).await.unwrap();
    let device = endpoint.id();
    let proof = sign(
        &coglet_key,
        json!({"purpose":"delegation","hub":router.id().to_string(),"device":device.to_string(),"coglet":target,"generation":1,"expires":NOW+10000,"methods":METHODS}),
    );
    let kernel = Kernel::open(&router_root, router.id(), Arc::new(|| Some(NOW))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let grants: Vec<_> = METHODS
        .iter()
        .map(|m| Grant {
            method: (*m).into(),
            target: Some(target.clone()),
            expires: NOW + 10000,
            generation: 1,
        })
        .collect();
    let invite = kernel
        .invite(device, Duration::from_secs(60), grants.clone())
        .await
        .unwrap();
    kernel
        .register(Registration {
            coglet: target.clone(),
            device: device.to_string(),
            grant_generation: 1,
            delegation: proof.clone(),
            events: vec![],
            actions: vec![],
        })
        .await
        .unwrap();
    let authority = Authority::open(root.path().join("device.db")).unwrap();
    authority.open_window(Duration::from_secs(60)).unwrap();
    let secret = authority
        .issue_invite(router.id(), Duration::from_secs(60), grants.clone())
        .unwrap();
    authority.enroll(router.id(), Some(&secret)).unwrap();
    for grant in &grants {
        authority
            .provision_scope(
                router.id(),
                &Scope {
                    actor: actor.clone(),
                    ticket: None,
                },
                grant,
            )
            .unwrap();
    }
    authority
        .accept_delegation(router.id(), device, &target, &proof, || Some(NOW))
        .unwrap();
    let real_validator = std::path::PathBuf::from(env!("CARGO_BIN_EXE_coglet-hub-build-validator"));
    // The builder no longer shells out to a validator; the device keeps its own.
    let validator = real_validator;
    let kill = root.path().join("kill.json");
    std::fs::write(&kill, b"{\"latched\":false}").unwrap();
    // SAFETY: geteuid has no arguments or mutable memory.
    let uid = unsafe { libc::geteuid() };
    let profile = if crash.is_none() && !daemon {
        Some(
            serde_json::from_value({
                let mut profile =
                    emergency_native::profile(&root.path().join("producer"), uid, &actor, &target);
                if world.is_some()
                    || matches!(approval_control, 10 | 11 | 26)
                    || rollback_gate == 26
                {
                    let mut ticketed = profile["principals"][0].clone();
                    ticketed["principal"] = json!("m3-ticket");
                    let ticket = if rollback_gate == 26 { "f2" } else { "f1" }.repeat(16);
                    ticketed["ticket"] = json!(ticket);
                    ticketed["stop"]["ticket"] = json!(ticket);
                    ticketed["stop"]["operation_id"] = json!("ed".repeat(16));
                    profile["principals"].as_array_mut().unwrap().push(ticketed);
                }
                profile
            })
            .unwrap(),
        )
    } else {
        None
    };
    let operations = world
        .map(|w| {
            vec![
                format!("sim.{w}_state"),
                format!("sim.{w}_{}", if w == "gridbot" { "move" } else { "force" }),
            ]
        })
        .unwrap_or_default();
    let catalog = if world.is_some() {
        json!([{ "name":"sim.world", "events":[operations[0]], "reads":[], "actions":[operations[1]], "exclusive":[], "schemas":{} }])
    } else {
        json!([])
    };
    let handler=DeviceHandler::new(DeviceConfig {hub:router.id(),device,wal_root:root.path().join("wal"),quarantine:root.path().join("device-quarantine"),catalog,grants:json!({"coglet":target,"operations":operations,"resources":[]}),kill_switch:Some(kill),
  targets:BTreeMap::from([(target.clone(),TargetPin{trusted_extension_catalog:None,trusted_extension_catalogs:None,contract_profile: Default::default(),gateway_origin:None,grant_generation:1,delegation_generation:1,native_schedule:Some(json!({"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8388608,"stack_bytes":65536})),manage:Default::default(),trace_archive:None})]),adapter:None,profile},authority.clone(),&validator,Arc::new(||Some(NOW))).unwrap();
    let producer_workers = if crash.is_none() && !daemon {
        Some(
            handler
                .bind_producer_endpoint(tokio::runtime::Handle::current())
                .unwrap()
                .start_owned()
                .unwrap(),
        )
    } else {
        None
    };
    let boundary = Arc::new(CrashBoundary {
        handler: handler.clone(),
        method: crash,
        armed: std::sync::atomic::AtomicBool::new(true),
        busy: std::sync::atomic::AtomicBool::new(crash.is_none()),
        not_ready: std::sync::atomic::AtomicBool::new(crash.is_none()),
        reached: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
        requests: std::sync::Mutex::new(vec![]),
        receipts: std::sync::Mutex::new(vec![]),
    });
    let source = root.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let manifest = json!({"version":"1.0","id":target,"subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],"budgets":{"compute":10000,"compute_mode":"wamr-2.4.3-fast-cumulative-v1","memory_pages":2,"wall_time_us":100000,"max_events":16,"host_bytes":65536}});
    let manifest = serde_json::to_vec(&manifest).unwrap();
    std::fs::write(source.join("guest.wat"), WAT).unwrap();
    std::fs::write(source.join("manifest.json"), &manifest).unwrap();
    let tree = source_tree(&source);
    let p = Provisioning {
        uid,
        actor,
        memory_sources: vec![],
        operations: vec![
            "grant.revoke".into(),
            "deploy".into(),
            "push".into(),
            "stop".into(),
            "status".into(),
        ],
        max_window_ms: 0,
        grants: METHODS
            .iter()
            .map(|m| GrantPolicy {
                peer: device.to_string(),
                method: (*m).into(),
                target: Some(target.clone()),
                max_expires_unix_s: NOW + 10000,
            })
            .collect(),
    };
    let executor = Executor {
        key,
        recipes: vec![Recipe {
            target: Target {
                source_root: source,
                coglet: target.clone(),
                device: device.to_string(),
            },
            profile: if crash.is_none() && !daemon {
                r3::profile(root.path(), &manifest)
            } else {
                Profile::integer_wat(
                    "fixture",
                    hash(WAT.as_bytes()),
                    hash(&manifest),
                    hash(&wat::parse_str(WAT).unwrap()),
                )
            },
            delegation: Delegation {
                id: "fixture".into(),
                signed: proof,
            },
            generation: 1,
        }],
    };
    let service = Arc::new(
        Service::new(kernel.clone(), uid, p.clone())
            .unwrap()
            .with_executor(executor.clone()),
    );
    let mut child = None;
    let mut daemon_token = None;
    let (fixture, mut session, mut server) = if daemon {
        // Unlike LifecyclePeer's explicit attach, use the SAME connection handler
        // as production startup, and let the actual daemon enroll itself.
        endpoint.close().await;
        let identity = root.path().join("device.key");
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&identity)
            .unwrap()
            .write_all(&device_key.to_bytes())
            .unwrap();
        let config = root.path().join("device.json");
        std::fs::write(&config, serde_json::to_vec(&json!({
            "hub":router.id().to_string(), "device":device.to_string(),
            "identity_path":identity,"authority_path":root.path().join("device.db"),
            "validator_path":validator,
            "wal_root":root.path().join("wal"),"quarantine":root.path().join("device-quarantine"),
            "catalog":[],"grants":{"coglet":target,"operations":[],"resources":[]},
            "kill_switch":root.path().join("kill.json"),"invite":invite,
            "hub_addr":router.addr().ip_addrs().next().unwrap(),
            "profile": emergency_native::profile(&root.path().join("producer"),uid,&p.actor,&target),
            "targets":{(target.clone()):{"grant_generation":1,"delegation_generation":1,
            "native_schedule":{"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8388608,"stack_bytes":65536}}}
        })).unwrap()).unwrap();
        let log = root.path().join("daemon.log");
        child = Some(Daemon(
            Command::new(
                std::env::var_os("COGLET_TEST_COGLETD").expect("explicit native cogletd path"),
            )
            .args(["--router-service"])
            .arg(&config)
            .env("TOKIO_WORKER_THREADS", "2")
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
        ));
        let connection = tokio::time::timeout(Duration::from_secs(20), async {
            router.accept().await.unwrap().await.unwrap()
        })
        .await
        .unwrap_or_else(|error| {
            panic!(
                "actual cogletd connects: {error}; child: {:?}; stderr: {}",
                child.as_mut().unwrap().0.try_wait().unwrap(),
                std::fs::read_to_string(&log).unwrap()
            )
        });
        let session = coglet_proto::transport::Session::new(
            connection,
            router.id(),
            coglet_proto::transport::Role::Hub,
        )
        .unwrap();
        let token = kernel.transport_connected(device).await.unwrap();
        daemon_token = Some(token);
        let handler = service.connection(session.clone(), token);
        let incoming = session.clone();
        let server = tokio::spawn(async move {
            let _ = incoming.serve(handler).await;
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let db = rusqlite::Connection::open(router_root.join("kernel.db")).unwrap();
                let enrolled: bool = db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM proto_peers WHERE peer=?1)",
                        [device.to_string()],
                        |r| r.get(0),
                    )
                    .unwrap();
                if enrolled {
                    break;
                }
                if let Some(status) = child.as_mut().unwrap().0.try_wait().unwrap() {
                    panic!(
                        "cogletd exited {status}: {}",
                        std::fs::read_to_string(&log).unwrap()
                    );
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("real cogletd enrollment committed");
        (None, session, server)
    } else {
        let (fixture, device_session, session) =
            LifecyclePeer::connect(endpoint, &router, boundary.clone())
                .await
                .unwrap();
        let kernel_serve = kernel.clone();
        let incoming = session.clone();
        let server = tokio::spawn(async move {
            let _ = incoming.serve(Arc::new(kernel_serve)).await;
        });
        let enrolled=device_session.request(json!({"method":"hub.enroll","target":null,"correlation_id":"aa".repeat(16),"timeout_ms":10000,"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await.unwrap();
        assert_eq!(enrolled["type"], "reply", "{enrolled}");
        service.attach(session.clone()).unwrap();
        (Some(fixture), session, server)
    };
    let mut driver = tokio::spawn(service.clone().run());
    let lock = StateLock::acquire(&router_root).unwrap();
    let socket = OperatorSocket::bind_locked(&lock).await.unwrap();
    let mut socket_task = tokio::spawn(server::serve(
        socket,
        service.clone(),
        128,
        std::future::pending(),
    ));
    let deploy = json!({"version":"local-1","operation_id":"01".repeat(16),"op":"deploy","timeout_ms":30000,"params":{"device":device.to_string(),"target":target,"source_tree":tree,"build_profile":"fixture","delegation_id":"fixture"}});
    if crash.is_none() {
        let mut first = deploy.clone();
        first["timeout_ms"] = json!(1);
        assert_eq!(
            call(&router_root, &first).await["receipt"]["state"],
            "queued"
        );
        if !daemon {
            let reached = tokio::time::timeout(Duration::from_secs(30), async {
                while !root.path().join("build-reached").exists() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await;
            assert!(
                reached.is_ok(),
                "real R3 transform executable reached barrier; pending: {:?}; current receipt: {}",
                kernel.saga_pending(uid).await.map(|v| v.len()),
                call(&router_root, &first).await
            );
            assert!(!root.path().join("build-release").exists());
            tokio::time::timeout(Duration::from_secs(2), kernel.status())
                .await
                .expect("in-flight real R3 build must not hold global State")
                .unwrap();
            assert!(
                boundary.requests.lock().unwrap().is_empty(),
                "blocked build cannot advance to peer operations"
            );
            assert_eq!(
                call(&router_root, &first).await["receipt"]["state"],
                "queued"
            );
            std::fs::write(root.path().join("build-release"), b"release").unwrap();
        }
    }
    if let Some(crash_stage) = crash {
        let mut first = deploy.clone();
        first["timeout_ms"] = json!(1);
        assert_eq!(
            call(&router_root, &first).await["receipt"]["state"],
            "queued"
        );
        tokio::time::timeout(Duration::from_secs(30), boundary.reached.notified())
            .await
            .expect("real runtime boundary reached");
        let db = rusqlite::Connection::open(router_root.join("kernel.db")).unwrap();
        let before: String = db
            .query_row(
                "SELECT progress FROM operator_sagas WHERE id=?1",
                ["01".repeat(16)],
                |r| r.get(0),
            )
            .unwrap();
        let before: Value = serde_json::from_str(&before).unwrap();
        let blocked_index = match crash_stage {
            "hub.status" => 0,
            "manage.patch" => 1,
            "hub.install" => 2,
            "hub.start" => 3,
            "running" => 4,
            _ => unreachable!(),
        };
        assert!(before["outcomes"][blocked_index].is_null());
        assert!(
            before["attempted"]
                .as_array()
                .unwrap()
                .iter()
                .skip(blocked_index + 1)
                .all(|v| v == false),
            "uncertain/queued child cannot advance later stages"
        );
        // Admission remains independent of the blocked operation executor.
        let concurrent = json!({"version":"local-1","operation_id":"08".repeat(16),"op":"status","timeout_ms":1,"params":{"device":device.to_string(),"target":target}});
        let admitted =
            tokio::time::timeout(Duration::from_secs(2), call(&router_root, &concurrent))
                .await
                .expect("blocked executor must not block durable admission");
        assert_eq!(admitted["receipt"]["state"], "queued");
        driver.abort();
        let _ = driver.await;
        socket_task.abort();
        let _ = socket_task.await;
        boundary.release.notify_one();
        let recovered = Kernel::open(&router_root, router.id(), Arc::new(|| Some(NOW))).unwrap();
        let service = Arc::new(
            Service::new(recovered, uid, p.clone())
                .unwrap()
                .with_executor(executor.clone()),
        );
        service.attach(session.clone()).unwrap();
        driver = tokio::spawn(service.clone().run());
        let socket = OperatorSocket::bind_locked(&lock).await.unwrap();
        socket_task = tokio::spawn(server::serve(socket, service, 128, std::future::pending()));
        let response = call(&router_root, &deploy).await;
        assert_eq!(response["receipt"]["state"], "applied", "{response}");
        let after: String = db
            .query_row(
                "SELECT progress FROM operator_sagas WHERE id=?1",
                ["01".repeat(16)],
                |r| r.get(0),
            )
            .unwrap();
        let after: Value = serde_json::from_str(&after).unwrap();
        assert_eq!(
            before["children"], after["children"],
            "restart must retain exact child intents, IDs and actor"
        );
        let requests = boundary.requests.lock().unwrap();
        if matches!(crash, Some("manage.patch" | "hub.install" | "hub.start")) {
            let original = &before["children"][blocked_index]["correlation_id"];
            let receipts = boundary.receipts.lock().unwrap();
            let (_, _, observed_after) = receipts
                .iter()
                .find(|(request, reply, _)| {
                    request["params"]["operation_id"] == *original
                        && reply["result"]["operation_id"] == *original
                        && reply["result"]["state"] == "applied"
                })
                .expect("restart must obtain the actual applied original mutation receipt");
            let mut mutations = requests
                .iter()
                .enumerate()
                .filter(|(_, r)| r["method"] == crash.unwrap());
            mutations
                .next()
                .expect("original mutation was actually sent");
            assert!(
                mutations.all(|(index, _)| index >= *observed_after),
                "no resend before the original receipt is observed"
            );
        } else {
            let readonly = &before["children"][blocked_index]["correlation_id"];
            assert!(
                !requests
                    .iter()
                    .any(|r| r["method"] == "hub.receipt"
                        && r["params"]["operation_id"] == *readonly),
                "read-only observations must not require mutation receipts"
            );
        }
        let patch = &before["children"][1];
        assert!(
            patch["params"]["sha256"]
                .as_str()
                .is_some_and(|s| s.len() == 64)
        );
        for request in requests.iter().filter(|r| r["method"] == "manage.patch") {
            assert_eq!(request["correlation_id"], patch["correlation_id"]);
            assert_eq!(
                request["params"]["sha256"], patch["params"]["sha256"],
                "restart preserves exact retained Patch bytes"
            );
        }
        // Preflight status is read-only and is re-observed, never receipt-polled;
        // every later stage has an attempted mutation that MUST be reconciled by
        // receipt before any resend.
        assert!(
            matches!(crash, Some("hub.status" | "running"))
                || requests.iter().any(|r| r["method"] == "hub.receipt"),
            "restart must actually poll peer receipt after {crash:?}: {:?}",
            requests
                .iter()
                .map(|r| r["method"].clone())
                .collect::<Vec<_>>()
        );
        for method in ["manage.patch", "hub.install", "hub.start"] {
            let ids: std::collections::BTreeSet<_> = requests
                .iter()
                .filter(|r| r["method"] == method)
                .map(|r| r["correlation_id"].as_str().unwrap())
                .collect();
            assert_eq!(ids.len(), 1, "original mutation ID only: {method}");
        }
    }
    let response = call(&router_root, &deploy).await;
    assert_eq!(response["receipt"]["state"], "applied", "{response}");
    let progress: Value = {
        let db = rusqlite::Connection::open(router_root.join("kernel.db")).unwrap();
        let text: String = db
            .query_row(
                "SELECT progress FROM operator_sagas WHERE id=?1",
                ["01".repeat(16)],
                |r| r.get(0),
            )
            .unwrap();
        serde_json::from_str(&text).unwrap()
    };
    assert_eq!(
        progress["outcomes"].as_array().unwrap().last().unwrap()["observation"]["state"],
        "running",
        "deploy itself must observe running"
    );
    let repeated = call(&router_root, &deploy).await;
    assert_eq!(response, repeated);
    let status = json!({"version":"local-1","operation_id":"02".repeat(16),"op":"status","timeout_ms":30000,"params":{"device":device.to_string(),"target":target}});
    let running = call(&router_root, &status).await;
    assert_eq!(running["receipt"]["state"], "applied", "{running}");
    assert_eq!(running["result"]["state"], "running", "{running}");
    if crash.is_none() && !daemon {
        #[cfg(not(feature = "optimizer-operator"))]
        assert!(
            !qualified_operator,
            "Optimizer operator feature is required"
        );
        #[cfg(feature = "optimizer-operator")]
        if qualified_operator {
            let held = if rollback_gate != 0 {
                Some(
                    operator_installed::exercise_joined(
                        &kernel,
                        &router_root,
                        root.path(),
                        uid,
                        &handler,
                        &executor,
                        &session,
                        None,
                        rollback_gate,
                    )
                    .await,
                )
            } else if approval_control != 0 {
                operator_installed::approval_controls::exercise(
                    &kernel,
                    &router_root,
                    root.path(),
                    uid,
                    &handler,
                    &executor,
                    &session,
                    approval_control,
                )
                .await;
                None
            } else {
                operator_installed::exercise(
                    &kernel,
                    &router_root,
                    root.path(),
                    uid,
                    &handler,
                    &executor,
                    &session,
                    world,
                )
                .await
            };
            if retire_receiver {
                let mut held = held.expect("accepted original Operator");
                let prepared = if rollback_gate != 0 && rollback_gate != 26 {
                    Some(
                        operator_installed::prepare_joined(
                            &kernel,
                            &router_root,
                            root.path(),
                            uid,
                            &handler,
                            &executor,
                            &session,
                            &held,
                            rollback_gate,
                        )
                        .await,
                    )
                } else {
                    None
                };
                let config = handler.config().clone();
                assert!(
                    handler
                        .bind_producer_endpoint(tokio::runtime::Handle::current())
                        .is_err(),
                    "the old receiver cannot rearm its producer endpoint"
                );
                driver.abort();
                let _ = driver.await;
                socket_task.abort();
                let _ = socket_task.await;
                server.abort();
                let _ = server.await;
                fixture.unwrap().close().await;
                drop(session);
                drop(boundary);
                drop(handler);
                tokio::task::spawn_blocking(move || producer_workers.unwrap().retire())
                    .await
                    .unwrap()
                    .unwrap();
                // Weak receiver death alone is insufficient. Observe actual
                // WAL descriptor release before constructing the cold receiver.
                #[cfg(target_os = "linux")]
                {
                    let wal = root.path().join("wal");
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
                    loop {
                        let open = std::fs::read_dir("/proc/self/fd")
                            .unwrap()
                            .filter_map(|e| std::fs::read_link(e.unwrap().path()).ok())
                            .any(|p| p.starts_with(&wal));
                        if !open {
                            break;
                        }
                        assert!(
                            tokio::time::Instant::now() < deadline,
                            "old receiver still owns WAL"
                        );
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
                let cold = DeviceHandler::new(
                    config,
                    authority.clone(),
                    &validator,
                    Arc::new(|| Some(NOW)),
                )
                .unwrap();
                let listeners = cold
                    .bind_producer_endpoint(tokio::runtime::Handle::current())
                    .unwrap();
                cold.recover_running().await.unwrap();
                let workers = listeners.start_owned().unwrap();
                #[cfg(target_os = "linux")]
                if rollback_gate != 0 {
                    joined_rollback::run(
                        &kernel,
                        &router_root,
                        root.path(),
                        uid,
                        cold,
                        move || workers.retire().unwrap(),
                        held,
                        prepared,
                        &executor,
                        &router,
                        device_key,
                        &validator,
                        rollback_gate,
                    )
                    .await;
                    router.close().await;
                    return;
                }
                held.attach_reverse(&cold).await;
                // No enable, probation begin, Kernel rollback, or ADR gate claim.
                tokio::task::spawn_blocking(move || workers.retire())
                    .await
                    .unwrap()
                    .unwrap();
                drop(cold);
                drop(held);
                router.close().await;
                return;
            }
        }
        if !qualified_operator {
            installed_basis::exercise(
                &kernel,
                &router_root,
                root.path(),
                uid,
                &handler,
                &executor,
                &session,
            )
            .await;
        }
        if let Some(ready) = std::env::var_os(managed_restart::CHILD_ENV) {
            managed_restart::retain_setup(
                root.path(),
                &executor.key,
                &device_key,
                &validator,
                &target,
                uid,
            )
            .await;
            std::fs::write(ready, root.path().as_os_str().as_encoded_bytes()).unwrap();
            // The parent kills/reaps this process at a clear-attempt boundary.
            std::future::pending::<()>().await;
        }
    }
    if daemon {
        use coglet_hub::kernel::promotion::local_applied::{AppliedBinding, AppliedClient};
        let db = rusqlite::Connection::open(router_root.join("kernel.db")).unwrap();
        let (metadata, signed_bytes): (Vec<u8>, Vec<u8>) = db
            .query_row("SELECT metadata,bundle FROM build_artifacts", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        let expected_patch = &serde_json::from_slice::<Value>(&metadata).unwrap()["signed"];
        let audit_count = || {
            db.query_row("SELECT count(*) FROM audit", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        let before = audit_count();
        let binding =
            emergency_native::binding(&root.path().join("producer"), uid, &p.actor, &target);
        let executable = hash(&wat::parse_str(WAT).unwrap());
        let client = AppliedClient::new(AppliedBinding {
            socket: binding.socket.clone(),
            producer_uid: binding.producer_uid,
            principal: binding.principal.clone(),
            actor: binding.actor.clone(),
            target: binding.target.clone(),
            ticket: binding.ticket.clone(),
            generation: expected_patch["generation"].as_u64().unwrap(),
            commit: running["result"]["live_tree"].as_str().unwrap().into(),
            executable_sha256: executable,
            router: router.id().to_string(),
        })
        .unwrap();
        let attestation = client.attest().await.unwrap();
        let applied = attestation.result();
        assert_eq!(before, audit_count(), "attestation alone adds no hub audit");
        assert_eq!(applied["code"]["patch"], *expected_patch);
        assert_eq!(
            coglet_proto::wire::encode(&applied["code"]["patch"]).unwrap(),
            signed_bytes
        );
        assert_eq!(applied["initial"]["code"], applied["code"]);
        for (original, child) in [
            (&applied["code"], &progress["children"][1]),
            (&applied["initial"]["install"], &progress["children"][2]),
        ] {
            let mut scope = json!({"actor":child["context"]["actor"], "method":child["method"]});
            if let Some(ticket) = child["context"].get("ticket") {
                scope["ticket"] = ticket.clone();
            }
            assert_eq!(original["scope"], scope, "exact original scope");
            assert_eq!(original["operation_id"], child["correlation_id"]);
        }
        let install_op = &progress["children"][2]["correlation_id"];
        assert_eq!(
            applied["boundary"],
            json!({"kind":"install","operation_id":install_op,"step":0})
        );
        assert_eq!(
            applied["receipt"],
            json!({"state":"applied","operation_id":install_op,"step":0,"error":null})
        );
        initial_native::exercise(
            &kernel,
            &router_root,
            router.id(),
            uid,
            &target,
            client,
            applied,
        )
        .await;
        emergency_native::fence_running(
            binding,
            &attestation,
            &session,
            child.as_ref().unwrap().0.id(),
        )
        .await;
    }
    let stop = json!({"version":"local-1","operation_id":"03".repeat(16),"op":"stop","timeout_ms":30000,"params":{"device":device.to_string(),"target":target}});
    let stopped = call(&router_root, &stop).await;
    assert_eq!(stopped["receipt"]["state"], "applied", "{stopped}");
    if daemon {
        // Actual process death, not an in-process handler reconstruction. Resume
        // enrollment without an invite and preserve both device WAL and local IDs.
        drop(child.take());
        let token = daemon_token.unwrap();
        service.detach(device, token);
        kernel.transport_disconnected(device, token).await.unwrap();
        server.abort();
        let _ = (&mut server).await;
        let config_path = root.path().join("device.json");
        let mut config: Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        config["invite"] = Value::Null;
        std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        child = Some(Daemon(
            Command::new(std::env::var_os("COGLET_TEST_COGLETD").unwrap())
                .arg("--router-service")
                .arg(&config_path)
                .env("TOKIO_WORKER_THREADS", "2")
                .stdout(std::process::Stdio::null())
                .stderr(std::fs::File::create(root.path().join("daemon-restart.log")).unwrap())
                .spawn()
                .unwrap(),
        ));
        let connection = tokio::time::timeout(Duration::from_secs(20), async {
            router.accept().await.unwrap().await.unwrap()
        })
        .await
        .unwrap_or_else(|error| {
            let status = child.as_mut().unwrap().0.try_wait().unwrap();
            panic!(
                "restarted cogletd connection: {error}; child status: {status:?}; stderr: {}",
                std::fs::read_to_string(root.path().join("daemon-restart.log")).unwrap()
            );
        });
        session = coglet_proto::transport::Session::new(
            connection,
            router.id(),
            coglet_proto::transport::Role::Hub,
        )
        .unwrap();
        let token = kernel.transport_connected(device).await.unwrap();
        let connection_handler = service.connection(session.clone(), token);
        let incoming = session.clone();
        server = tokio::spawn(async move {
            let _ = incoming.serve(connection_handler).await;
        });
        let mut fresh = status.clone();
        fresh["operation_id"] = json!("20".repeat(16));
        let observation = call(&router_root, &fresh).await;
        assert_eq!(observation["receipt"]["state"], "applied", "{observation}");
        assert_eq!(observation["result"]["state"], "stopped", "{observation}");
        emergency_native::after_restart(&root.path().join("producer"), uid, &p.actor, &target)
            .await;
        assert_eq!(
            call(&router_root, &deploy).await,
            response,
            "restart must not redeploy a retained operation"
        );
        assert_eq!(
            call(&router_root, &stop).await,
            stopped,
            "restart retains local stop receipt"
        );
    }
    assert_eq!(
        call(&router_root, &status).await,
        running,
        "status retry must retain original running observation"
    );
    if crash.is_none() {
        let db = rusqlite::Connection::open(router_root.join("kernel.db")).unwrap();
        let progress: String = db
            .query_row(
                "SELECT progress FROM operator_sagas WHERE id=?1",
                ["01".repeat(16)],
                |r| r.get(0),
            )
            .unwrap();
        let progress: Value = serde_json::from_str(&progress).unwrap();
        let original = &progress["children"][2]; // install after preflight + push
        let other = format!("hub:{}", SecretKey::generate().public());
        for grant in &grants {
            authority
                .provision_scope(
                    router.id(),
                    &Scope {
                        actor: other.clone(),
                        ticket: None,
                    },
                    grant,
                )
                .unwrap();
        }
        let mut receipt = json!({"method":"hub.receipt","target":target,"timeout_ms":10000,"correlation_id":"41".repeat(16),"context":{"actor":p.actor},"params":{"operation_id":original["correlation_id"]}});
        let exact = session.request(receipt.clone()).await.unwrap();
        assert_eq!(exact["result"]["state"], "applied", "{exact}");
        receipt["context"]["actor"] = json!(other);
        receipt["correlation_id"] = json!("42".repeat(16));
        let hidden = session.request(receipt).await.unwrap();
        assert_eq!(hidden["error"]["code"], "not_found", "{hidden}");
        let mut changed = deploy.clone();
        changed["params"]["source_tree"] = json!("ff".repeat(32));
        assert_eq!(
            call(&router_root, &changed).await["error"]["code"],
            "conflict"
        );
        // The profile still admits the same exact source/module pins, but a different
        // source tree produces a distinct signed publication. Existing install must
        // conflict rather than silently replacing code or resetting data.
        let source = &executor.recipes[0].target.source_root;
        std::fs::write(
            source.join("NOTES.txt"),
            b"different pinned source identity",
        )
        .unwrap();
        let mut incompatible = deploy.clone();
        incompatible["operation_id"] = json!("04".repeat(16));
        incompatible["params"]["source_tree"] = json!(source_tree(source));
        let conflict = call(&router_root, &incompatible).await;
        assert_eq!(
            conflict["receipt"]["error"]["code"], "conflict",
            "{conflict}"
        );
        assert_eq!(call(&router_root, &incompatible).await, conflict);
        let revoke = json!({"version":"local-1","operation_id":"05".repeat(16),"op":"grant.revoke","timeout_ms":30000,"params":{"peer":device.to_string(),"method":"hub.start","target":target,"generation":2}});
        let revoked = call(&router_root, &revoke).await;
        assert_eq!(revoked["receipt"]["state"], "applied", "{revoked}");
        let mut missing = deploy.clone();
        missing["operation_id"] = json!("06".repeat(16));
        let denied = call(&router_root, &missing).await;
        assert_eq!(
            denied["receipt"]["error"]["code"], "permission_denied",
            "{denied}"
        );
        assert_eq!(call(&router_root, &missing).await, denied);
        kernel.revoke_peer(device).await.unwrap();
        missing["operation_id"] = json!("07".repeat(16));
        let unenrolled = call(&router_root, &missing).await;
        assert_eq!(
            unenrolled["receipt"]["error"]["code"], "unauthenticated",
            "{unenrolled}"
        );
    }
    driver.abort();
    let _ = driver.await;
    socket_task.abort();
    let _ = socket_task.await;
    server.abort();
    let _ = server.await;
    if let Some(fixture) = fixture {
        fixture.close().await;
    }
    drop(child);
    if let Some(workers) = producer_workers {
        tokio::task::spawn_blocking(move || workers.retire())
            .await
            .unwrap()
            .unwrap();
    }
    router.close().await;
}
