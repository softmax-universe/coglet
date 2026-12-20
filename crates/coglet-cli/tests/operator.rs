//! CLI subprocess -> in-process reference router -> real encrypted iroh ->
//! durable production DeviceHandler. No success-returning fake deployment peer.
#![cfg(target_os = "linux")]
use coglet_hub::{
    Kernel, Registration,
    build::{Delegation, Profile, Target},
    kernel::saga::{Executor, Recipe},
    operator::{
        server,
        service::{GrantPolicy, ObservationMapping, ObservationPolicy, Provisioning, Service},
        socket::{OperatorSocket, StateLock},
    },
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
    transport::{ALPN, Role, Session},
};
use coglet_runtime::{DeviceConfig, DeviceHandler, TargetPin, digest};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
    sync::Arc,
    time::Duration,
};
const NOW: u64 = 1_800_000_000;
#[path = "support/attach_runtime.rs"]
mod attach_runtime;
use attach_runtime::{ATTACH_WAT, qualify_attach};
#[path = "support/attach_daemon.rs"]
mod attach_daemon;
#[path = "support/console.rs"]
mod console;
// Hermetic DEV-ONLY CI envelope shared with the builder tests. The selected
// tools execute for real; synthetic CI/other-architecture bytes prove no CI custody.
#[path = "support/compiled_qualification.rs"]
mod compiled_qualification;
const METHODS: [&str; 6] = [
    "manage.patch",
    "hub.install",
    "hub.start",
    "hub.stop",
    "hub.status",
    "hub.receipt",
];
const WAT: &str = "(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))";
/// ADR-0035 code tree hash of the flat plain fixture source directory.
fn source_tree(root: &Path) -> String {
    let files: std::collections::BTreeMap<String, String> = std::fs::read_dir(root)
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
async fn cli(args: Vec<String>) -> Output {
    tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_coglet"))
            .env("TOKIO_WORKER_THREADS", "2")
            .args(args)
            .output()
            .unwrap()
    })
    .await
    .unwrap()
}
fn result(out: Output) -> Value {
    assert!(
        out.status.success(),
        "stderr={} stdout={}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cli_reference_router_deploy_push_status_stop_and_idempotent_retry() {
    exercise(false, false, false, false, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cli_reference_router_push_is_staging_not_install_or_start() {
    exercise(true, false, false, false, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cli_attach_read_and_tail_actual_runtime_original_bytes_no_implicit_step() {
    tokio::time::timeout(
        Duration::from_secs(90),
        exercise(false, true, false, false, false),
    )
    .await
    .expect("bounded actual CLI/runtime attach qualification");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cli_attach_tail_checks_historical_runtime_log_paths() {
    tokio::time::timeout(
        Duration::from_secs(90),
        exercise(false, true, true, false, false),
    )
    .await
    .expect("bounded historical-path qualification");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cli_attach_actual_daemon_sigkill_restart_original_results_and_cursor() {
    tokio::time::timeout(
        Duration::from_secs(90),
        exercise(false, true, false, true, false),
    )
    .await
    .expect("bounded real daemon CLI restart qualification");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit Python/Chromium acceptance; build cogletd and validator first"]
async fn console_actual_daemon_router_live_browser() {
    tokio::time::timeout(
        Duration::from_secs(120),
        exercise(false, true, false, true, true),
    )
    .await
    .expect("bounded Console browser proof");
}
async fn exercise(push_only: bool, attach: bool, historical: bool, daemon: bool, console: bool) {
    exercise_recipe(push_only, attach, historical, daemon, console, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reviewed_compiled_recipe_installs_through_authenticated_canonical_saga() {
    exercise_recipe(false, false, false, false, false, true).await;
}
async fn exercise_recipe(
    push_only: bool,
    attach: bool,
    historical: bool,
    daemon: bool,
    console: bool,
    compiled: bool,
) {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let router_root = root.path().join("router");
    std::fs::create_dir(&router_root).unwrap();
    std::fs::set_permissions(&router_root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let key = SecretKey::generate();
    let device_key = SecretKey::generate();
    let coglet_key = SecretKey::generate();
    let target = format!("coglet:{}", coglet_key.public());
    let actor = format!("hub:{}", key.public());
    let observer = format!("coglet:{}", "33".repeat(32));
    let mut methods = METHODS.to_vec();
    if attach {
        methods.extend([
            "manage.read",
            "manage.tail_log",
            "manage.pause",
            "manage.step",
        ]);
    }
    let surface = format!("surface:{}", "44".repeat(32));
    if console {
        methods.push("hub.events");
    }
    let wat = if attach { ATTACH_WAT } else { WAT };
    let router = Endpoint::builder(presets::Minimal)
        .secret_key(key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let endpoint = Endpoint::builder(presets::Minimal)
        .secret_key(device_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let device = endpoint.id();
    let statement = json!({"purpose":"delegation","hub":router.id().to_string(),"device":device.to_string(),"coglet":target,"generation":1,"expires":NOW+10000,"methods":methods});
    let sig = coglet_key.sign(&signing::preimage("delegation", &statement).unwrap());
    let proof = json!({"statement":statement,"signer":coglet_key.public().to_string(),"signature":hex::encode(sig.to_bytes())});
    let kernel = Kernel::open(&router_root, router.id(), Arc::new(|| Some(NOW))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let mut grants: Vec<_> = methods
        .iter()
        .map(|m| Grant {
            method: (*m).into(),
            target: Some(target.clone()),
            expires: NOW + 10000,
            generation: 1,
        })
        .collect();
    if console {
        grants.push(Grant {
            method: "hub.health".into(),
            target: None,
            expires: NOW + 10000,
            generation: 1,
        });
    }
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
            events: if console {
                vec![coglet_hub::kernel::EventGrant {
                    source: surface.clone(),
                    kind: "sensor.tick".into(),
                }]
            } else {
                vec![]
            },
            actions: vec![],
        })
        .await
        .unwrap();
    // Exercise the production initial-only receiver entry point, not a test DB
    // writer. The signed proof is the same one retained by the real router.
    let receiver_plan = root.path().join("receiver-plan.json");
    std::fs::write(
        &receiver_plan,
        serde_json::to_vec(&json!({
            "hub":router.id().to_string(),"device":device.to_string(),"actor":actor,
            "grant_generation":1,"expires":NOW + 10000,
            "targets":[{"coglet":target,"methods":methods,"delegation":proof}]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::set_permissions(&receiver_plan, std::fs::Permissions::from_mode(0o600)).unwrap();
    result(
        cli(vec![
            "provision-receiver".into(),
            "--plan".into(),
            receiver_plan.display().to_string(),
            "--output".into(),
            root.path().join("device.db").display().to_string(),
        ])
        .await,
    );
    let authority = Authority::open(root.path().join("device.db")).unwrap();
    for grant in &grants {
        if attach && ["manage.read", "manage.tail_log"].contains(&grant.method.as_str()) {
            authority
                .provision_scope(
                    router.id(),
                    &Scope {
                        actor: observer.clone(),
                        ticket: None,
                    },
                    grant,
                )
                .unwrap();
        }
    }

    // Explicit real builder validator prerequisite, not a shell success stub.
    let validator = std::env::var_os("COGLET_TEST_VALIDATOR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_BIN_EXE_coglet"))
                .with_file_name("coglet-hub-build-validator")
        });
    assert!(
        validator.is_file(),
        "build coglet-hub-build-validator before this test"
    );
    let kill = root.path().join("kill.json");
    std::fs::write(&kill, b"{\"latched\":false}").unwrap();
    let mut device_config = DeviceConfig {
        hub: router.id(),
        device,
        wal_root: root.path().join("wal"),
        quarantine: root.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":target,"operations":[],"resources":[]}),
        kill_switch: Some(kill),
        targets: BTreeMap::from([(
            target.clone(),
            TargetPin {
                contract_profile: Default::default(),
                trusted_extension_catalog: None,
                trusted_extension_catalogs: None,
                gateway_origin: None,
                grant_generation: 1,
                delegation_generation: 1,
                manage: Default::default(),
                trace_archive: None,
                native_schedule: Some(
                    json!({"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8388608,"stack_bytes":65536}),
                ),
            },
        )]),
        adapter: None,
        profile: None,
    };
    if attach {
        device_config
            .targets
            .get_mut(&target)
            .unwrap()
            .manage
            .read_paths = if historical {
            vec!["/logs/stdout".into()]
        } else {
            vec!["/logs/stdout".into(), "/logs/stderr".into()]
        };
    }

    let mut daemon_process = if daemon {
        endpoint.close().await;
        Some(attach_daemon::Daemon::prepare(
            root.path(),
            &router,
            &device_key,
            &target,
            &invite,
        ))
    } else {
        None
    };
    let handler = Arc::new(
        DeviceHandler::new(device_config, authority, &validator, Arc::new(|| Some(NOW))).unwrap(),
    );

    let source = root.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let manifest=serde_json::to_vec(&json!({"version":"1.0","id":target,"subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],"budgets":{"compute":10000,"compute_mode":"wamr-2.4.3-fast-cumulative-v1","memory_pages":2,"wall_time_us":100000,"max_events":16,"host_bytes":65536}})).unwrap();
    std::fs::write(source.join("guest.wat"), wat).unwrap();
    std::fs::write(source.join("manifest.json"), &manifest).unwrap();
    let (commit, profile) = if compiled {
        let original_source = source_tree(&source);
        let original = wat::parse_str(wat).unwrap();
        let wasm = compiled_qualification::transform::rewrite(
            &original,
            &compiled_qualification::transform::Pins::default(),
        )
        .unwrap()
        .output;
        let policy = compiled_qualification::transform::profile_bytes();
        let transform = std::fs::read(compiled_qualification::tool("coglet-transform")).unwrap();
        let qualification = compiled_qualification::config(root.path());
        let provenance = coglet_proto::wire::encode(&json!({"version":"2.0", "source_tree":original_source,
            "recipe_sha256":digest(b"test-only-compiler-recipe"), "policy_sha256":digest(policy),
            "transform_sha256":digest(&transform),"original_sha256":digest(&original),"rewritten_sha256":digest(&wasm)})).unwrap();
        std::fs::remove_file(source.join("guest.wat")).unwrap();
        std::fs::create_dir(source.join("bin")).unwrap();
        std::fs::create_dir(source.join("build")).unwrap();
        std::fs::write(source.join("bin/step.wasm"), &wasm).unwrap();
        std::fs::write(source.join("build/provenance.cbor"), &provenance).unwrap();
        let code_files = BTreeMap::from([
            ("manifest.json".into(), hex::encode(&manifest)),
            ("bin/step.wasm".into(), hex::encode(&wasm)),
            ("build/provenance.cbor".into(), hex::encode(&provenance)),
        ]);
        let code_tree = coglet_proto::manage_patch::code_tree_hash(&code_files).unwrap();
        let evidence = root.path().join("compiled-inputs");
        std::fs::create_dir_all(evidence.join("inputs")).unwrap();
        let mut index = BTreeMap::new();
        for (name, bytes) in [
            ("recipe", b"test-only-compiler-recipe".as_slice()),
            ("policy", policy),
            ("transform", transform.as_slice()),
            ("original", original.as_slice()),
            ("rewritten", wasm.as_slice()),
        ] {
            let pin = digest(bytes);
            std::fs::write(evidence.join("inputs").join(&pin), bytes).unwrap();
            index.insert(name, pin);
        }
        let index = serde_json::to_vec(&index).unwrap();
        std::fs::write(evidence.join("inputs.json"), &index).unwrap();
        let profile = Profile::reviewed_compiled(
            "fixture",
            original_source.clone(),
            digest(&manifest),
            digest(&wasm),
            code_tree,
            digest(&provenance),
            coglet_hub::build::CompiledInputs {
                root: evidence,
                index_sha256: digest(&index),
            },
        )
        .with_compiled_qualification(qualification)
        .unwrap();
        (original_source, profile)
    } else {
        (
            source_tree(&source),
            Profile::integer_wat(
                "fixture",
                digest(wat.as_bytes()),
                digest(&manifest),
                digest(&wat::parse_str(wat).unwrap()),
            ),
        )
    };
    // SAFETY: geteuid has no pointers.
    let uid = unsafe { libc::geteuid() };

    let service = Service::new(
        kernel.clone(),
        uid,
        Provisioning {
            uid,
            actor,
            memory_sources: vec![],
            operations: vec![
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
        },
    )
    .unwrap()
    .with_executor(Executor {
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
                signed: proof,
            },
            generation: 1,
        }],
    });
    let service = Arc::new(if attach {
        let service = service
            .with_observation(
                uid,
                ObservationPolicy {
                    uid,
                    actor: observer,
                    quota_bytes: 16 * 1024 * 1024,
                    max_workers: 2,
                    mappings: vec![ObservationMapping {
                        device: device.to_string(),
                        target: target.clone(),
                        read_paths: vec!["/logs/stdout".into()],
                        tail: true,
                        max_expires_unix_s: NOW + 10000,
                    }],
                },
            )
            .unwrap();
        service.provision_observation().await.unwrap();
        service
    } else {
        service
    });
    let (ds, hs, device_task, hub_task) = if daemon {
        let hs = attach_daemon::accept(&router).await;
        let serving = hs.clone();
        let connection = service.connection(hs.clone(), 0);
        let task = tokio::spawn(async move {
            let _ = serving.serve(connection).await;
        });
        (None, hs, tokio::spawn(async {}), task)
    } else {
        let outgoing = endpoint.connect(router.addr(), ALPN);
        let incoming = async { router.accept().await.unwrap().await.unwrap() };
        let (dc, hc) = tokio::join!(outgoing, incoming);
        let ds = Session::new(dc.unwrap(), device, Role::Device).unwrap();
        let hs = Session::new(hc, router.id(), Role::Hub).unwrap();
        let serving = ds.clone();
        let device_handler = handler.clone();
        let device_task = tokio::spawn(async move {
            let _ = serving.serve(device_handler).await;
        });
        let serving = hs.clone();
        let k = kernel.clone();
        let hub_task = tokio::spawn(async move {
            let _ = serving.serve(Arc::new(k)).await;
        });
        let enrolled=ds.request(json!({"method":"hub.enroll","target":null,"correlation_id":"aa".repeat(16),"timeout_ms":10000,"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await.unwrap();
        assert_eq!(enrolled["type"], "reply", "{enrolled}");
        service.attach(hs.clone()).unwrap();
        (Some(ds), hs, device_task, hub_task)
    };
    if let Some(child) = daemon_process.as_mut() {
        child.ready().await;
    }
    let driver = tokio::spawn(service.clone().run());
    let lock = StateLock::acquire(&router_root).unwrap();
    let socket = OperatorSocket::bind_locked(&lock).await.unwrap();
    let socket_task = tokio::spawn(server::serve(
        socket,
        service.clone(),
        8,
        std::future::pending(),
    ));
    let args = |op: &str, id: &str| -> Vec<String> {
        let mut a = vec![
            op.into(),
            "--operator-socket".into(),
            router_root.join("operator.sock").to_str().unwrap().into(),
            "--operation-id".into(),
            id.into(),
            "--device".into(),
            device.to_string(),
            "--target".into(),
            target.clone(),
        ];
        if op == "deploy" || op == "push" {
            a.extend([
                "--source-tree".into(),
                commit.clone(),
                "--build-profile".into(),
                "fixture".into(),
                "--delegation-id".into(),
                "fixture".into(),
            ]);
        }
        a
    };
    if push_only {
        let push = result(cli(args("push", &"01".repeat(16))).await);
        assert_eq!(push["receipt"]["state"], "applied");
        assert_eq!(push["result"], Value::Null);
        assert_eq!(result(cli(args("push", &"01".repeat(16))).await), push);
        let status = result(cli(args("status", &"03".repeat(16))).await);
        assert_eq!(status["result"]["state"], "stopped", "{status}");
        assert!(status["result"]["live_tree"].is_null(), "{status}");
    } else {
        let deploy = result(cli(args("deploy", &"02".repeat(16))).await);
        assert_eq!(deploy["receipt"]["state"], "applied");
        if compiled {
            // Reopen through the public checked loader, not the live saga's cache.
            let store = coglet_hub::Store::open(router_root.join("kernel.db")).unwrap();
            let artifact = store
                .build_artifact(uid, &"02".repeat(16))
                .unwrap()
                .unwrap();
            assert_eq!(
                serde_json::to_value(&artifact).unwrap()["format"],
                "manage.patch/compiled-ref/v1"
            );
            let provenance =
                std::fs::read(root.path().join("source/build/provenance.cbor")).unwrap();
            assert_eq!(
                artifact.provenance,
                coglet_proto::wire::decode(&provenance).unwrap()
            );
            assert!(!artifact.reproduction["admission"].is_null());
            assert!(!artifact.reproduction["evidence"].is_null());
            let pin = artifact.reproduction["evidence_manifest_sha256"]
                .as_str()
                .unwrap();
            assert!(store.build_evidence(pin).unwrap().is_some());
        }
        assert_eq!(
            result(cli(args("deploy", &"02".repeat(16))).await),
            deploy,
            "same ID retains original result"
        );
        let running = result(cli(args("status", &"03".repeat(16))).await);
        assert_eq!(running["result"]["state"], "running");
        if let Some(child) = daemon_process.as_mut() {
            child
                .qualify(&router_root, &router, &service, &kernel, &hs, &target)
                .await;
        } else if attach {
            qualify_attach(
                &router_root,
                device,
                &target,
                &hs,
                &handler,
                &format!("hub:{}", router.id()),
                historical,
            )
            .await;
        }
        if console {
            console::qualify(
                &router_root,
                &router,
                &kernel,
                &device_key,
                &target,
                &surface,
            )
            .await;
        }
        let conflict = cli(args("stop", &"02".repeat(16))).await;
        assert!(!conflict.status.success());
        let conflict: Value = serde_json::from_slice(&conflict.stdout).unwrap();
        assert_eq!(conflict["error"]["code"], "conflict");
        result(cli(args("stop", &"04".repeat(16))).await);
        assert_eq!(
            result(cli(args("status", &"05".repeat(16))).await)["result"]["state"],
            "stopped"
        );
        assert_eq!(
            result(cli(args("status", &"03".repeat(16))).await),
            running,
            "status retry is retained observation, not fresh sample"
        );
    }
    socket_task.abort();
    driver.abort();
    device_task.abort();
    hub_task.abort();
    let _ = socket_task.await;
    let _ = driver.await;
    let _ = device_task.await;
    let _ = hub_task.await;
    drop(ds);
    drop(hs);
    endpoint.close().await;
    router.close().await;
}
