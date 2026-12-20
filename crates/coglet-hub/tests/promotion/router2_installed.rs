//! Thin dual-listener composition of landed installed-promotion APIs.
//! Real native replay, reserved signing, encrypted DeviceHandler activation and
//! Reopened-coordinator terminal retry for the DEV-ONLY installed R3 case.
//! The opt-in `optimizer-operator` cases instead exercise protected initial deploy
//! in each receiving router's sole Store; neither is the neutral hub gate.
#![cfg(all(target_os = "linux", feature = "optimizer-operator"))]
// Shared compiled Factory fixture uses the generated contract's canonical name.
extern crate coglet_types as coglet_types;
#[allow(dead_code)]
#[path = "../../../coglet-mock/examples/support/router2_backend.rs"]
mod backend;
#[path = "operator_installed.rs"]
#[allow(dead_code)]
mod installed;
#[path = "../support/lifecycle.rs"]
mod lifecycle;
#[cfg(feature = "optimizer-operator")]
#[path = "../support/router2_protected.rs"]
mod protected;
#[path = "../support/router2_sender_lifecycle.rs"]
mod wave2a;
use backend::Backend;
use coglet_hub::{
    Registration,
    build::{Delegation, Profile, Target},
    kernel::saga::{Executor, Recipe},
    operator::{
        server,
        service::{GrantPolicy, Provisioning},
        socket::{OperatorSocket, StateLock},
    },
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    transport::{
        ALPN, ManageError, ManageStream, OperationHandler, RequestContext, Role, Session,
        TransportError,
    },
};
use coglet_runtime::{DeviceConfig, DeviceHandler, TargetPin};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
const NOW: u64 = 1_800_000_000;
const METHODS: &[&str] = &[
    "manage.patch",
    "hub.install",
    "hub.start",
    "hub.stop",
    "hub.status",
    "hub.receipt",
];
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn source_tree(root: &Path) -> String {
    let files: BTreeMap<String, String> = std::fs::read_dir(root)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().into_string().unwrap(),
                hex::encode(std::fs::read(entry.path()).unwrap()),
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
    stream
        .write_u32(bytes.len().try_into().unwrap())
        .await
        .unwrap();
    stream.write_all(&bytes).await.unwrap();
    let len = stream.read_u32().await.unwrap();
    assert!(len <= 1_048_576);
    let mut bytes = vec![0; len as usize];
    stream.read_exact(&mut bytes).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reference_installed_native_evaluation_activation_and_terminal_retry() {
    run_fixture(
        "reference_installed_native_evaluation_activation_and_terminal_retry",
        "reference",
    )
    .await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mock_installed_native_evaluation_activation_and_terminal_retry() {
    run_fixture(
        "mock_installed_native_evaluation_activation_and_terminal_retry",
        "mock",
    )
    .await;
}
// ProducerEndpoint::start has process-lifetime accept threads retaining the
// handler. Reap the child before removing its state; QUIC close is not enough.
const CHILD: &str = "COGLET_ROUTER2_INSTALLED_CHILD";
const ROOT: &str = "COGLET_ROUTER2_INSTALLED_ROOT";
struct Child(std::process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
async fn run_fixture(test: &str, implementation: &str) {
    if std::env::var(CHILD).as_deref() == Ok(test) {
        // A failing child must retain original receiver AND router files, not
        // unwind through Backend's TempDir and delete the failed evidence.
        let report = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            report(info);
            std::process::exit(101);
        }));
        exercise(implementation).await;
        return;
    }
    let root = tempfile::tempdir().unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let log = root.path().join("child.log");
    let stdout = std::fs::File::create(&log).unwrap();
    let mut child = Child(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("router2_installed::{test}"),
                "--nocapture",
            ])
            .env(CHILD, test)
            .env(ROOT, root.path())
            .stdout(stdout.try_clone().unwrap())
            .stderr(stdout)
            .spawn()
            .unwrap(),
    );
    let deadline = tokio::time::Instant::now()
        + Duration::from_secs(if test.starts_with("protected::") {
            180
        } else {
            90
        });
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break Some(status);
        }
        if tokio::time::Instant::now() >= deadline {
            break None;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    drop(child);
    let output = std::fs::read_to_string(log).unwrap();
    print!("{output}");
    // A successful zero-test child (e.g. a stale exact selector) is not proof.
    let named_pass = output
        .lines()
        .any(|line| line == format!("test router2_installed::{test} ... ok"));
    if !status.is_some_and(|status| status.success()) || !named_pass {
        let retained = root.keep();
        if let Ok(router_root) = std::fs::read_to_string(retained.join("router-root.txt"))
            && Path::new(&router_root).exists()
        {
            std::fs::rename(router_root, retained.join("router-original"))
                .expect("retain original router root after child retirement");
        }
        panic!(
            "{implementation} fixture failed ({status:?}); retained original root {}",
            retained.display()
        );
    }
}
// Only the parent owns removal, after actual process retirement.
struct FixtureRoot(std::path::PathBuf);
impl FixtureRoot {
    fn path(&self) -> &Path {
        &self.0
    }
}
async fn exercise(implementation: &str) {
    let protected = std::env::var(CHILD).unwrap().starts_with("protected::");
    let sender_lifecycle = std::env::var(CHILD).unwrap().starts_with("wave2a::");
    let mut methods = METHODS.to_vec();
    if protected {
        methods.extend(["hub.inbox", "manage.pause", "manage.step", "manage.read"]);
    }
    let root = FixtureRoot(std::env::var_os(ROOT).unwrap().into());
    // Distinct device identities avoid process-wide scheduler budget aliasing
    // when these two native fixtures execute concurrently.
    let device_seed = if protected || sender_lifecycle || implementation == "reference" {
        71
    } else {
        72
    };
    let endpoint = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::from_bytes(&[device_seed; 32]))
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    let device = endpoint.id();
    let key = SecretKey::from_bytes(&[2; 32]);
    let hub = key.public();
    let coglet = SecretKey::from_bytes(&[device_seed + 2; 32]);
    let target = format!("coglet:{}", coglet.public());
    let actor = format!("hub:{hub}");
    // SAFETY: geteuid has no arguments and no mutable memory access.
    let uid = unsafe { libc::geteuid() };
    let source = root.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let source_wat = lifecycle::WAT;
    #[cfg(feature = "optimizer-operator")]
    let observable_source = protected.then(protected::guest);
    #[cfg(feature = "optimizer-operator")]
    let source_wat = observable_source.as_deref().unwrap_or(source_wat);
    let manifest = serde_json::to_vec(&json!({"version":"1.0","id":target,
        "subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],
        "budgets":{"compute":10000,"compute_mode":"wamr-2.4.3-fast-cumulative-v1",
        "memory_pages":2,"wall_time_us":if protected {5_000_000} else {100_000},"max_events":16,"host_bytes":65536}}))
    .unwrap();
    std::fs::write(source.join("guest.wat"), source_wat).unwrap();
    std::fs::write(source.join("manifest.json"), &manifest).unwrap();
    let tree = source_tree(&source);
    let delegation = lifecycle::sign(
        &coglet,
        json!({"purpose":"delegation",
        "hub":hub.to_string(),"device":device.to_string(),"coglet":target,
        "generation":1,"expires":NOW+10000,"methods":methods}),
    );
    let profile = Profile::integer_wat(
        "fixture",
        hash(source_wat.as_bytes()),
        hash(&manifest),
        hash(&wat::parse_str(source_wat).unwrap()),
    );
    #[cfg(feature = "optimizer-operator")]
    let profile = if protected {
        protected::profile(root.path(), source_wat, &manifest)
    } else {
        profile
    };
    let executor = Executor {
        key,
        recipes: vec![Recipe {
            target: Target {
                source_root: source,
                coglet: target.clone(),
                device: device.to_string(),
            },
            profile,
            delegation: Delegation {
                id: "fixture".into(),
                signed: delegation.clone(),
            },
            generation: 1,
        }],
    };
    let provisioning = Provisioning {
        uid,
        actor: actor.clone(),
        memory_sources: vec![],
        operations: if sender_lifecycle {
            vec!["deploy".into(), "stop".into(), "status".into()]
        } else {
            vec!["deploy".into()]
        },
        max_window_ms: 0,
        grants: methods
            .iter()
            .map(|method| GrantPolicy {
                peer: device.to_string(),
                method: (*method).into(),
                target: Some(target.clone()),
                max_expires_unix_s: NOW + 10000,
            })
            .collect(),
    };
    let provisioning_for_passes = provisioning.clone();
    #[allow(unused_mut)] // Mutable only for the opt-in protected failure cases.
    let mut router = Backend::with_operator(implementation, provisioning, executor.clone())
        .await
        .unwrap();
    #[cfg(feature = "optimizer-operator")]
    if protected && (protected::rewrite_failure() || protected::gate_failure()) {
        // No request has been admitted: abort/join cannot leave a build behind.
        router.pause_idle_executor().await.unwrap();
    }
    std::fs::write(
        root.path().join("router-root.txt"),
        router.state_path().as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    let grants: Vec<_> = methods
        .iter()
        .map(|method| Grant {
            method: (*method).into(),
            target: Some(target.clone()),
            expires: NOW + 10000,
            generation: 1,
        })
        .collect();
    router
        .kernel()
        .open_window(Duration::from_secs(60))
        .await
        .unwrap();
    let invite = router
        .kernel()
        .invite(device, Duration::from_secs(60), grants.clone())
        .await
        .unwrap();
    router
        .kernel()
        .register(Registration {
            coglet: target.clone(),
            device: device.to_string(),
            grant_generation: 1,
            delegation: delegation.clone(),
            events: vec![],
            actions: vec![],
        })
        .await
        .unwrap();
    let authority = Authority::open(root.path().join("device.db")).unwrap();
    authority.open_window(Duration::from_secs(60)).unwrap();
    let secret = authority
        .issue_invite(hub, Duration::from_secs(60), grants.clone())
        .unwrap();
    authority.enroll(hub, Some(&secret)).unwrap();
    for grant in &grants {
        authority
            .provision_scope(
                hub,
                &Scope {
                    actor: actor.clone(),
                    ticket: None,
                },
                grant,
            )
            .unwrap();
    }
    authority
        .accept_delegation(hub, device, &target, &delegation, || Some(NOW))
        .unwrap();
    // Starting a real native target fails closed without the device kill switch.
    let kill = root.path().join("kill.json");
    std::fs::write(&kill, br#"{"latched":false}"#).unwrap();
    let handler = Arc::new(DeviceHandler::new(DeviceConfig {
        hub, device, wal_root: root.path().join("wal"), quarantine: root.path().join("quarantine"),
        catalog: json!([]), grants: json!({"coglet":target,"operations":[],"resources":[]}),
        kill_switch: Some(kill), adapter: None,
        profile: Some(serde_json::from_value(json!({"socket":root.path().join("producer"),
            "principals":[{"principal":"m3-consumer","uid":uid,"actor":actor,"target":target,
            "ticket":null,"stop":{"actor":actor,"ticket":null,"operation_id":"ef".repeat(16),"params":{}}}]})).unwrap()),
        targets: BTreeMap::from([(target.clone(), TargetPin {
            grant_generation: 1, delegation_generation: 1,
            native_schedule: Some(json!({"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8388608,"stack_bytes":65536})),
            manage: if protected { coglet_runtime::ManageLimits {
                read_paths: vec!["@step/0".into(), "@step/1".into(), "@step/2".into()], write_paths: vec![]
            }} else { Default::default() }, trace_archive: None, contract_profile: Default::default(),
            trusted_extension_catalog: None, trusted_extension_catalogs: None, gateway_origin: None,
        })]),
    }, authority, env!("CARGO_BIN_EXE_coglet-hub-build-validator"), Arc::new(|| Some(NOW))).unwrap());
    handler
        .bind_producer_endpoint(tokio::runtime::Handle::current())
        .unwrap()
        .start()
        .unwrap();
    let device_session = Session::new(
        endpoint.connect(router.addr(), ALPN).await.unwrap(),
        device,
        Role::Device,
    )
    .unwrap();
    let observed = Arc::new(LoseAck {
        handler: handler.clone(),
        armed: AtomicBool::new(false),
        patches: Mutex::new(vec![]),
        receipts: Mutex::new(vec![]),
        lost: Mutex::new(None),
        root: root.path().to_owned(),
        callbacks: Mutex::new(vec![]),
    });
    let serving = tokio::spawn(device_session.clone().serve(observed.clone()));
    let enrolled = device_session
        .request(json!({"method":"hub.enroll","target":null,
        "timeout_ms":2000,"correlation_id":"aa".repeat(16),
        "params":{"invite":invite,"offer":{"versions":["2.0"]}}}))
        .await
        .unwrap();
    assert_eq!(enrolled["type"], "reply", "{implementation}: {enrolled}");
    let lock = StateLock::acquire(router.state_path()).unwrap();
    let socket = OperatorSocket::bind_locked(&lock).await.unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let operator = tokio::spawn(server::serve(socket, router.service().clone(), 16, async {
        let _ = stopped.await;
    }));
    let deploy = json!({"version":"local-1","operation_id":"01".repeat(16),"op":"deploy","timeout_ms":30000,
        "params":{"device":device.to_string(),"target":target,"source_tree":tree,"build_profile":"fixture","delegation_id":"fixture"}});
    let mut deploy = deploy;
    if protected {
        deploy["timeout_ms"] = json!(120_000);
    }
    #[cfg(feature = "optimizer-operator")]
    let refusal_baseline = if protected && protected::refusal() {
        if std::env::var(CHILD)
            .unwrap()
            .ends_with("_source_substitution")
        {
            // Change only source after BOTH request-tree and profile pins were
            // computed. It remains valid WAT, so malformed input cannot mask
            // source identity admission. Never rewrite the caller's request.
            let changed = format!("{source_wat}\n;; substituted after pinning\n");
            wat::parse_str(&changed).unwrap();
            std::fs::write(root.path().join("source/guest.wat"), changed).unwrap();
            assert_ne!(source_tree(&root.path().join("source")), tree);
        }
        Some(protected::baseline(&router, root.path()))
    } else {
        None
    };
    if sender_lifecycle {
        let external = std::env::var_os("COGLET_ROUTER2_OPERATOR_WIRE").is_some();
        wave2a::exercise(
            &router,
            &handler,
            &observed,
            root.path(),
            uid,
            &deploy,
            external,
        )
        .await;
        let _ = stop.send(());
        operator.await.unwrap().unwrap();
        endpoint.close().await;
        let _ = tokio::time::timeout(Duration::from_secs(5), serving)
            .await
            .unwrap()
            .unwrap();
        router.close().await.unwrap();
        return;
    }
    let external = protected && std::env::var_os("COGLET_ROUTER2_OPERATOR_WIRE").is_some();
    let response = async {
        if external {
            // Test-only bridge forwards local-1 frames unchanged. Qualification
            // remains in independent receiving Store/device oracles after EOF.
            std::fs::write(
                root.path().join("operator-ready.pending"),
                router
                    .state_path()
                    .join("operator.sock")
                    .as_os_str()
                    .as_encoded_bytes(),
            )
            .unwrap();
            // Existence is the bridge's readiness signal: publish fully written
            // contents atomically, never an empty/truncated socket pathname.
            std::fs::rename(
                root.path().join("operator-ready.pending"),
                root.path().join("operator-ready"),
            )
            .unwrap();
            tokio::time::timeout(Duration::from_secs(150), async {
                while !root.path().join("operator-eof").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let incoming: Value = serde_json::from_slice(
                &std::fs::read(root.path().join("operator-request.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(
                incoming, deploy,
                "neutral driver must not rewrite deploy identity or inputs"
            );
            serde_json::from_slice(&std::fs::read(root.path().join("operator-reply.json")).unwrap())
                .unwrap()
        } else {
            tokio::time::timeout(
                Duration::from_secs(if protected { 125 } else { 35 }),
                call(router.state_path(), &deploy),
            )
            .await
            .unwrap()
        }
    };
    #[cfg(feature = "optimizer-operator")]
    let result = if protected && (protected::rewrite_failure() || protected::gate_failure()) {
        // Both futures finish before any oracle snapshot or trace end marker.
        let (result, ()) = tokio::join!(
            response,
            protected::bounded_passes(&router, &executor, &provisioning_for_passes, &deploy,)
        );
        result
    } else {
        response.await
    };
    #[cfg(not(feature = "optimizer-operator"))]
    let result = {
        let _ = provisioning_for_passes;
        response.await
    };
    #[cfg(feature = "optimizer-operator")]
    if let Some(baseline) = refusal_baseline {
        protected::verify_refusal(
            &router,
            root.path(),
            uid,
            &deploy,
            &result,
            &observed,
            baseline,
        )
        .await;
    } else {
        assert_eq!(
            result["receipt"]["state"], "applied",
            "{implementation}: {result}"
        );
    }
    #[cfg(not(feature = "optimizer-operator"))]
    assert_eq!(
        result["receipt"]["state"], "applied",
        "{implementation}: {result}"
    );
    let session = router.session(device).await.unwrap();
    #[cfg(feature = "optimizer-operator")]
    if protected && !protected::refusal() {
        protected::verify(
            &router,
            &handler,
            root.path(),
            uid,
            &deploy,
            &result,
            &observed,
            &session,
        )
        .await;
    }
    if !protected {
        observed.patches.lock().unwrap().clear();
        observed.armed.store(true, Ordering::SeqCst);
        installed::exercise_lost_ack(
            router.kernel(),
            router.state_path(),
            root.path(),
            uid,
            &handler,
            &executor,
            &session,
        )
        .await;
        let lost = observed
            .lost
            .lock()
            .unwrap()
            .clone()
            .expect("actual applied reply was dropped");
        assert_eq!(lost["reply"]["result"]["state"], "applied");
        let operation = lost["request"]["correlation_id"].as_str().unwrap();
        assert_eq!(
            *observed.patches.lock().unwrap(),
            vec![operation.to_owned()],
            "reconciliation must not resend"
        );
        assert!(
            observed.receipts.lock().unwrap().iter().any(
                |entry| entry["request"]["params"]["operation_id"] == operation
                    && entry["reply"]["result"]["operation_id"] == operation
                    && entry["reply"]["result"]["state"] == "applied"
            ),
            "actual original-ID receiver receipt required"
        );
    }

    let _ = stop.send(());
    tokio::time::timeout(Duration::from_secs(5), operator)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    endpoint.close().await;
    let _ = tokio::time::timeout(Duration::from_secs(5), serving)
        .await
        .unwrap()
        .unwrap();
    router.close().await.unwrap();
}

// Discard only an ACTUAL applied manage.patch reply. Every mutation and receipt
// remains owned by the production receiver, never supplied by this wrapper.
struct LoseAck {
    handler: Arc<DeviceHandler>,
    armed: AtomicBool,
    patches: Mutex<Vec<String>>,
    receipts: Mutex<Vec<Value>>,
    lost: Mutex<Option<Value>>,
    root: std::path::PathBuf,
    callbacks: Mutex<Vec<Value>>,
}
impl OperationHandler for LoseAck {
    fn handle<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            self.callbacks.lock().unwrap().push(json!({"request":request,"peer":context.peer.to_string(),"local":context.local.to_string()}));
            let reply = self.handler.handle(context, request.clone()).await;
            if request["method"] == "hub.receipt" {
                self.receipts
                    .lock()
                    .unwrap()
                    .push(json!({"request":request,"reply":reply}));
            }
            reply
        })
    }
    fn handle_manage<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
        stream: ManageStream<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ManageError>> + Send + 'a>> {
        Box::pin(async move {
            self.callbacks.lock().unwrap().push(json!({"request":request,"peer":context.peer.to_string(),"local":context.local.to_string()}));
            self.patches
                .lock()
                .unwrap()
                .push(request["correlation_id"].as_str().unwrap().into());
            let reply = self
                .handler
                .handle_manage(context, request.clone(), stream)
                .await?;
            if self.armed.swap(false, Ordering::SeqCst) {
                assert_eq!(
                    reply["result"]["state"], "applied",
                    "only committed apply is a lost-ack cut: {reply}"
                );
                let evidence = json!({"request":request,"reply":reply});
                std::fs::write(
                    self.root.join("lost-ack.json"),
                    serde_json::to_vec(&evidence).unwrap(),
                )
                .unwrap();
                *self.lost.lock().unwrap() = Some(evidence);
                return Err(ManageError::Transport(TransportError(
                    "injected loss after actual applied receipt".into(),
                )));
            }
            Ok(reply)
        })
    }
}
