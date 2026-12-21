//! ADR-0054 live dynamic coglet registration and Router 2.3 `hub.provision`
//! end-to-end tests: real iroh QUIC, real `coglet-hub` Kernel + `operator.sock`,
//! real `coglet-runtime` `DeviceHandler`, and real WAMR native execution.
#![cfg(unix)]
use coglet_hub::{
    Kernel,
    operator::{
        server,
        service::{GrantPolicy, Provisioning, Service, SpawnPolicy},
        socket::{OperatorSocket, StateLock},
    },
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    manage_patch::{Patch, code_tree_hash},
    provision, signing,
    transport::{ALPN, Role, Session},
    wire,
};
use coglet_runtime::{DeviceConfig, DeviceHandler, DynamicTargetPolicy};
use ed25519_dalek::SigningKey;
use iroh::{Endpoint, EndpointAddr, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type Error = Box<dyn std::error::Error + Send + Sync>;
const NOW: u64 = 1_800_000_000;

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

async fn op_call(root: &Path, request: &Value) -> Result<Value, Error> {
    let mut stream = tokio::net::UnixStream::connect(root.join("operator.sock")).await?;
    let bytes = serde_json::to_vec(request)?;
    stream.write_u32(bytes.len().try_into()?).await?;
    stream.write_all(&bytes).await?;
    let len = stream.read_u32().await?;
    assert!(len <= 1_048_576);
    let mut out = vec![0; len as usize];
    stream.read_exact(&mut out).await?;
    Ok(serde_json::from_slice(&out)?)
}

fn sign_delegation(
    coglet_key: &SecretKey,
    hub: iroh::EndpointId,
    device: iroh::EndpointId,
    generation: u64,
    expires: u64,
    methods: &[&str],
) -> Result<(String, Value), Error> {
    let coglet = format!("coglet:{}", coglet_key.public());
    let statement = json!({
        "purpose": "delegation",
        "hub": hub.to_string(),
        "device": device.to_string(),
        "coglet": coglet,
        "generation": generation,
        "expires": expires,
        "methods": methods,
    });
    let sig = coglet_key.sign(&signing::preimage("delegation", &statement)?);
    let proof = json!({
        "statement": statement,
        "signer": coglet_key.public().to_string(),
        "signature": hex::encode(sig.to_bytes()),
    });
    Ok((coglet, proof))
}

fn guest_files(coglet: &str, required_capabilities: &[&str]) -> BTreeMap<String, String> {
    let wasm = wat::parse_str(
        "(module \
            (memory (export \"memory\") 1 2) \
            (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) \
            (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))",
    )
    .unwrap();
    let provenance = json!({
        "version": "2.0",
        "source_tree": "aa".repeat(32),
        "recipe_sha256": "bb".repeat(32),
        "policy_sha256": "cc".repeat(32),
        "transform_sha256": "dd".repeat(32),
        "original_sha256": sha256_hex(&wasm),
        "rewritten_sha256": sha256_hex(&wasm),
    });
    let manifest = json!({
        "version": "1.0",
        "id": coglet,
        "subscriptions": [],
        "required_capabilities": required_capabilities,
        "exclusive_outputs": [],
        "budgets": {
            "compute": 10000,
            "compute_mode": coglet_engine_wamr::COMPUTE_MODE,
            "memory_pages": 2,
            "wall_time_us": 2_000_000,
            "max_events": 16,
            "host_bytes": 65536,
        }
    });
    BTreeMap::from([
        ("bin/step.wasm".into(), hex::encode(&wasm)),
        (
            "build/provenance.cbor".into(),
            hex::encode(wire::encode(&provenance).unwrap()),
        ),
        (
            "manifest.json".into(),
            hex::encode(serde_json::to_vec(&manifest).unwrap()),
        ),
    ])
}

fn signed_root_patch(
    hub_key: &SecretKey,
    coglet: &str,
    files: &BTreeMap<String, String>,
) -> (String, Vec<u8>) {
    let revision = code_tree_hash(files).unwrap();
    let changes: Vec<_> = files
        .iter()
        .map(|(path, bytes)| json!({"path": path, "bytes": bytes}))
        .collect();
    let mut value = json!({
        "revision": revision,
        "generation": 1,
        "files": changes,
        "signature": "00".repeat(64),
    });
    let patch = Patch::from_value(value.clone()).unwrap();
    let sig = hub_key.sign(
        &patch
            .preimage(&hub_key.public().to_string(), coglet)
            .unwrap(),
    );
    value["signature"] = json!(hex::encode(sig.to_bytes()));
    (revision, wire::encode(&value).unwrap())
}

fn default_methods() -> Vec<String> {
    [
        "manage.patch",
        "hub.install",
        "hub.start",
        "hub.stop",
        "hub.status",
        "hub.receipt",
        "hub.cancel",
        "hub.inbox",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

fn native_schedule_template() -> Value {
    json!({
        "trace_id": "00".repeat(16),
        "seed": 7,
        "runtime_bytes": 1_048_576,
        "stack_bytes": 65536,
    })
}

fn setup_device_authority(
    path: &Path,
    hub: iroh::EndpointId,
    actor: &str,
    provision_gen: u64,
    expires: u64,
) -> Result<Authority, Error> {
    let authority = Authority::open(path)?;
    let prov_grant = Grant {
        method: provision::METHOD.into(),
        target: None,
        generation: provision_gen,
        expires,
    };
    authority.open_window(Duration::from_secs(60))?;
    let bootstrap =
        authority.issue_invite(hub, Duration::from_secs(60), vec![prov_grant.clone()])?;
    authority.enroll(hub, Some(&bootstrap))?;
    authority.provision_scope(
        hub,
        &Scope {
            actor: actor.to_owned(),
            ticket: None,
        },
        &prov_grant,
    )?;
    Ok(authority)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_register_provision_install_start_and_restart_recovery_without_restarts()
-> Result<(), Error> {
    let root = tempfile::tempdir()?;
    let hub_state = root.path().join("hub");
    std::fs::create_dir_all(&hub_state)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hub_state, std::fs::Permissions::from_mode(0o700))?;
    }
    let kill_switch = root.path().join("kill.json");
    std::fs::write(&kill_switch, r#"{"latched":false}"#)?;

    let hub_key = SecretKey::from_bytes(&[71; 32]);
    let dev_key = SecretKey::from_bytes(&[72; 32]);
    let hub_ep = Endpoint::builder(presets::Minimal)
        .secret_key(hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let dev_ep = Endpoint::builder(presets::Minimal)
        .secret_key(dev_key)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let hub = hub_ep.id();
    let device = dev_ep.id();
    let actor = format!("hub:{hub}");
    // SAFETY: geteuid reads process UID with no memory effects.
    let uid = unsafe { libc::geteuid() };

    let kernel = Kernel::open(&hub_state, hub, Arc::new(|| Some(NOW)))?;
    let lock = StateLock::acquire(&hub_state)?;
    let methods = default_methods();
    let spawn_policy = SpawnPolicy {
        devices: vec![device.to_string()],
        max_targets: 4,
        max_expires_unix_s: NOW + 1000,
        allowed_methods: methods.clone(),
        allowed_operations: vec!["expression.set_expression".into()],
        allowed_resources: vec![],
        approval_signer: None,
        approved_operations: vec![],
        approved_resources: vec![],
        require_approval: false,
    };
    let provisioning = Provisioning {
        uid,
        actor: actor.clone(),
        operations: vec!["coglet.register".into(), "coglet.provision".into()],
        max_window_ms: 0,
        memory_sources: vec![],
        grants: vec![GrantPolicy {
            peer: device.to_string(),
            method: provision::METHOD.into(),
            target: None,
            max_expires_unix_s: NOW + 1000,
        }],
    };
    let service = Arc::new(
        Service::new(kernel.clone(), uid, provisioning)?.with_dynamic_spawns(spawn_policy)?,
    );
    let op_socket = OperatorSocket::bind_locked(&lock).await?;
    let op_server = tokio::spawn({
        let svc = service.clone();
        async move { server::serve(op_socket, svc, 16, std::future::pending()).await }
    });
    let op_runner = tokio::spawn({
        let svc = service.clone();
        async move { svc.run().await }
    });

    // Enroll device with ONLY connection-scoped `hub.provision` grant (ZERO coglets yet!).
    kernel.open_window(Duration::from_secs(60)).await?;
    let invite = kernel
        .invite(
            device,
            Duration::from_secs(60),
            vec![Grant {
                method: provision::METHOD.into(),
                target: None,
                generation: 1,
                expires: NOW + 1000,
            }],
        )
        .await?;

    let hub_accept = tokio::spawn({
        let hub_ep = hub_ep.clone();
        let svc = service.clone();
        async move {
            let incoming = hub_ep.accept().await.expect("hub accept");
            let conn = incoming.await.expect("hub conn");
            let session = Session::new(conn, hub, Role::Hub).expect("hub session");
            let handler = svc.connection(session.clone(), 1);
            let _ = session.serve(handler).await;
        }
    });

    // Boot cogletd DeviceHandler with ZERO static targets and opt-in dynamic_targets.
    let device_db = root.path().join("device.db");
    let device_authority = setup_device_authority(&device_db, hub, &actor, 1, NOW + 1000)?;
    let device_policy = DynamicTargetPolicy {
        max_targets: 4,
        provision_grant_generation: 1,
        contract_profile: Default::default(),
        allowed_methods: methods.clone(),
        allowed_operations: vec!["expression.set_expression".into()],
        allowed_resources: vec![],
        approval_signer: None,
        approved_operations: vec![],
        approved_resources: vec![],
        require_approval: false,
        manage: Default::default(),
        native_schedule: Some(native_schedule_template()),
        trusted_extension_catalog: None,
        trusted_extension_catalogs: None,
    };
    let make_device_config = || DeviceConfig {
        hub,
        device,
        wal_root: root.path().join("wal"),
        quarantine: root.path().join("quarantine"),
        catalog: json!([{"events": [], "reads": [], "actions": ["expression.set_expression"], "exclusive": []}]),
        grants: json!({"coglet": "coglet:unused", "operations": [], "resources": []}),
        kill_switch: Some(kill_switch.clone()),
        targets: BTreeMap::new(),
        adapter: None,
        profile: None,
    };
    let handler = Arc::new(DeviceHandler::new_with_dynamic_targets(
        make_device_config(),
        device_authority,
        root.path().join("unused-validator"),
        Arc::new(|| Some(NOW)),
        device_policy.clone(),
    )?);

    let hub_addr = EndpointAddr::new(hub).with_ip_addr(
        hub_ep
            .bound_sockets()
            .into_iter()
            .find(|a| a.is_ipv4())
            .expect("hub v4 addr"),
    );
    let dev_conn = dev_ep.connect(hub_addr, ALPN).await?;
    let dev_session = Session::new(dev_conn, device, Role::Device)?;
    let dev_serve = tokio::spawn({
        let s = dev_session.clone();
        let h = handler.clone();
        async move { s.serve(h).await }
    });

    // Negotiate Router 2.3 on the live connection.
    let enrolled = dev_session
        .request(json!({
            "method": "hub.enroll",
            "target": Value::Null,
            "correlation_id": "10".repeat(16),
            "timeout_ms": 5000,
            "params": {"offer": {"versions": ["2.3", "2.2", "2.1", "2.0"]}, "invite": invite},
        }))
        .await?;
    assert_eq!(enrolled["type"], "reply", "{enrolled}");
    assert_eq!(enrolled["result"]["selection"]["version"], "2.3");

    // Wait briefly until hub attaches the enrolled session.
    let hub_session = loop {
        if let Some((_, s)) = service.gateway_session(&device.to_string()) {
            break s;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };

    // === LIVE HOT-LOAD OF BRAND-NEW COGLET Z (ZERO RESTARTS) ===
    let coglet_z_key = SecretKey::from_bytes(&[99; 32]);
    let method_refs: Vec<&str> = methods.iter().map(String::as_str).collect();
    let (coglet_z, delegation_z) =
        sign_delegation(&coglet_z_key, hub, device, 1, NOW + 900, &method_refs)?;

    // 1. Live coglet.register over operator.sock.
    let reg_reply = op_call(
        &hub_state,
        &json!({
            "version": "local-1",
            "operation_id": "20".repeat(16),
            "op": "coglet.register",
            "timeout_ms": 5000,
            "params": {
                "device": device.to_string(),
                "coglet": coglet_z,
                "grant_generation": 1,
                "delegation": delegation_z,
                "operations": ["expression.set_expression"],
                "resources": [],
                "events": [],
                "actions": [],
                "expires_unix_s": NOW + 900,
            }
        }),
    )
    .await?;
    assert_eq!(reg_reply["receipt"]["state"], "applied", "{reg_reply}");
    assert_eq!(reg_reply["result"]["coglet"], coglet_z);

    // 2. Live coglet.provision over operator.sock -> dispatches Router 2.3 hub.provision to cogletd!
    let prov_req = json!({
        "version": "local-1",
        "operation_id": "21".repeat(16),
        "op": "coglet.provision",
        "timeout_ms": 5000,
        "params": {
            "device": device.to_string(),
            "target": coglet_z,
        }
    });
    let prov_reply = op_call(&hub_state, &prov_req).await?;
    assert_eq!(prov_reply["receipt"]["state"], "applied", "{prov_reply}");
    assert_eq!(prov_reply["result"]["state"], "applied");
    let wire_prov_id = prov_reply["result"]["operation_id"]
        .as_str()
        .expect("wire op id")
        .to_owned();

    // Idempotent retry of the same coglet.provision returns the exact same receipt.
    let retry_reply = op_call(&hub_state, &prov_req).await?;
    assert_eq!(retry_reply["receipt"]["state"], "applied");
    assert_eq!(retry_reply["result"], prov_reply["result"]);

    // Verify hub.receipt on cogletd can look up the provision receipt.
    let receipt_lookup = hub_session
        .request(json!({
            "method": "hub.receipt",
            "target": coglet_z,
            "correlation_id": "22".repeat(16),
            "timeout_ms": 5000,
            "context": {"actor": actor},
            "params": {"operation_id": wire_prov_id},
        }))
        .await?;
    assert_eq!(receipt_lookup["type"], "reply", "{receipt_lookup}");
    assert_eq!(receipt_lookup["result"]["state"], "applied");

    // 3. Stream signed root manage.patch -> hub.install -> hub.start -> hub.status on SAME live session!
    let files = guest_files(&coglet_z, &["expression.set_expression"]);
    let (revision, patch_bytes) = signed_root_patch(&hub_key, &coglet_z, &files);
    let patch_reply = hub_session
        .patch(
            json!({
                "method": "manage.patch",
                "target": coglet_z,
                "correlation_id": "23".repeat(16),
                "timeout_ms": 10000,
                "context": {"actor": actor},
                "params": {"size": patch_bytes.len(), "sha256": sha256_hex(&patch_bytes)},
            }),
            &mut std::io::Cursor::new(patch_bytes.as_slice()),
        )
        .await?;
    assert_eq!(patch_reply["type"], "reply", "{patch_reply}");
    assert_eq!(patch_reply["result"]["state"], "applied", "{patch_reply}");

    let install_reply = hub_session
        .request(json!({
            "method": "hub.install",
            "target": coglet_z,
            "correlation_id": "24".repeat(16),
            "timeout_ms": 10000,
            "context": {"actor": actor},
            "params": {"initial": revision, "delegation": delegation_z},
        }))
        .await?;
    assert_eq!(install_reply["type"], "reply", "{install_reply}");
    assert_eq!(install_reply["result"]["state"], "applied");

    let start_reply = hub_session
        .request(json!({
            "method": "hub.start",
            "target": coglet_z,
            "correlation_id": "25".repeat(16),
            "timeout_ms": 10000,
            "context": {"actor": actor},
            "params": {},
        }))
        .await?;
    assert_eq!(start_reply["type"], "reply", "{start_reply}");
    assert_eq!(start_reply["result"]["state"], "applied");

    let status_reply = hub_session
        .request(json!({
            "method": "hub.status",
            "target": coglet_z,
            "correlation_id": "26".repeat(16),
            "timeout_ms": 5000,
            "context": {"actor": actor},
            "params": {},
        }))
        .await?;
    assert_eq!(status_reply["type"], "reply", "{status_reply}");
    assert_eq!(status_reply["result"]["state"], "running");
    assert_eq!(status_reply["result"]["live_tree"], revision);

    // Tear down live device handler to test durable restart recovery & ceiling tightening.
    dev_serve.abort();
    drop(handler);
    drop(dev_session);

    // 4. Restart with same DynamicTargetPolicy -> Coglet Z recovers as running!
    let reopened_handler = DeviceHandler::new_with_dynamic_targets(
        make_device_config(),
        Authority::open(&device_db)?,
        root.path().join("unused-validator"),
        Arc::new(|| Some(NOW)),
        device_policy.clone(),
    )?;
    reopened_handler.recover_running().await?;
    let recovered_svc = reopened_handler
        .share_service(&coglet_z)
        .expect("dynamic target recovered");
    assert_eq!(
        recovered_svc.lock().unwrap().managed_status()["state"],
        "running"
    );
    drop(recovered_svc);
    drop(reopened_handler);

    // 5. Restart with NARROWED DynamicTargetPolicy (removing expression.set_expression)
    //    -> restart recovery refuses continuity and durably faults Coglet Z!
    let mut narrowed = device_policy;
    narrowed.allowed_operations.clear();
    let fenced_handler = DeviceHandler::new_with_dynamic_targets(
        make_device_config(),
        Authority::open(&device_db)?,
        root.path().join("unused-validator"),
        Arc::new(|| Some(NOW)),
        narrowed,
    )?;
    fenced_handler.recover_running().await?;
    let faulted_svc = fenced_handler
        .share_service(&coglet_z)
        .expect("faulted dynamic target still visible");
    assert_eq!(
        faulted_svc.lock().unwrap().managed_status()["state"],
        "faulted"
    );
    // Attempting a live `hub.start` on the fenced handler CANNOT bypass the narrowed policy!
    let bypass_reply = coglet_proto::transport::OperationHandler::handle(
        &fenced_handler,
        coglet_proto::transport::RequestContext {
            peer: hub,
            local: device,
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
            invocation: Arc::new(()),
        },
        json!({
            "method": "hub.start",
            "target": coglet_z,
            "correlation_id": "27".repeat(16),
            "timeout_ms": 5000,
            "context": {"actor": actor},
            "params": {},
        }),
    )
    .await;
    assert_eq!(bypass_reply["type"], "error", "{bypass_reply}");
    assert_eq!(bypass_reply["error"]["code"], "permission_denied");
    assert_eq!(
        faulted_svc.lock().unwrap().managed_status()["state"],
        "faulted"
    );

    op_runner.abort();
    op_server.abort();
    hub_accept.abort();
    dev_ep.close().await;
    hub_ep.close().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_admit_vs_approval_gate_version_and_quota_refusals() -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    let hub_state = root.path().join("hub");
    std::fs::create_dir_all(&hub_state)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hub_state, std::fs::Permissions::from_mode(0o700))?;
    }

    let hub_key = SecretKey::from_bytes(&[81; 32]);
    let dev_key = SecretKey::from_bytes(&[82; 32]);
    let approver_key = SigningKey::from_bytes(&[83; 32]);
    let approver_pub = hex::encode(approver_key.verifying_key().as_bytes());
    let wrong_approver = SigningKey::from_bytes(&[84; 32]);

    let hub_ep = Endpoint::builder(presets::Minimal)
        .secret_key(hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let dev_ep = Endpoint::builder(presets::Minimal)
        .secret_key(dev_key)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let hub = hub_ep.id();
    let device = dev_ep.id();
    let actor = format!("hub:{hub}");
    // SAFETY: geteuid reads process UID with no memory effects.
    let uid = unsafe { libc::geteuid() };
    let methods = default_methods();
    let method_refs: Vec<&str> = methods.iter().map(String::as_str).collect();

    // Private capability cannot be placed in auto-admit allowed_operations on either hub or device.
    let bad_device_policy = DynamicTargetPolicy {
        max_targets: 1,
        provision_grant_generation: 1,
        contract_profile: Default::default(),
        allowed_methods: methods.clone(),
        allowed_operations: vec!["speech.speak_chunk".into()],
        allowed_resources: vec![],
        approval_signer: None,
        approved_operations: vec![],
        approved_resources: vec![],
        require_approval: false,
        manage: Default::default(),
        native_schedule: None,
        trusted_extension_catalog: None,
        trusted_extension_catalogs: None,
    };
    assert!(bad_device_policy.validate().is_err());

    let bad_spawn_policy = SpawnPolicy {
        devices: vec![device.to_string()],
        max_targets: 1,
        max_expires_unix_s: NOW + 1000,
        allowed_methods: methods.clone(),
        allowed_operations: vec!["mail.read".into()],
        allowed_resources: vec![],
        approval_signer: None,
        approved_operations: vec![],
        approved_resources: vec![],
        require_approval: false,
    };
    assert!(bad_spawn_policy.validate().is_err());

    // Valid policies: max_targets = 1, approval_signer required for "speech.speak_chunk".
    let spawn_policy = SpawnPolicy {
        devices: vec![device.to_string()],
        max_targets: 2,
        max_expires_unix_s: NOW + 1000,
        allowed_methods: methods.clone(),
        allowed_operations: vec!["expression.set_expression".into()],
        allowed_resources: vec![],
        approval_signer: Some(approver_pub.clone()),
        approved_operations: vec!["speech.speak_chunk".into()],
        approved_resources: vec!["audio.speaker".into()],
        require_approval: false,
    };
    let device_policy = DynamicTargetPolicy {
        max_targets: 1, // Deliberately 1 so second target hits device quota!
        provision_grant_generation: 1,
        contract_profile: Default::default(),
        allowed_methods: methods.clone(),
        allowed_operations: vec!["expression.set_expression".into()],
        allowed_resources: vec![],
        approval_signer: Some(approver_pub.clone()),
        approved_operations: vec!["speech.speak_chunk".into()],
        approved_resources: vec!["audio.speaker".into()],
        require_approval: false,
        manage: Default::default(),
        native_schedule: None,
        trusted_extension_catalog: None,
        trusted_extension_catalogs: None,
    };

    let kernel = Kernel::open(&hub_state, hub, Arc::new(|| Some(NOW)))?;
    let lock = StateLock::acquire(&hub_state)?;
    let provisioning = Provisioning {
        uid,
        actor: actor.clone(),
        operations: vec!["coglet.register".into(), "coglet.provision".into()],
        max_window_ms: 0,
        memory_sources: vec![],
        grants: vec![],
    };
    let service = Arc::new(
        Service::new(kernel.clone(), uid, provisioning)?.with_dynamic_spawns(spawn_policy)?,
    );
    let op_socket = OperatorSocket::bind_locked(&lock).await?;
    let op_server = tokio::spawn({
        let svc = service.clone();
        async move { server::serve(op_socket, svc, 16, std::future::pending()).await }
    });
    let op_runner = tokio::spawn({
        let svc = service.clone();
        async move { svc.run().await }
    });

    kernel.open_window(Duration::from_secs(60)).await?;
    let invite = kernel
        .invite(
            device,
            Duration::from_secs(60),
            vec![Grant {
                method: provision::METHOD.into(),
                target: None,
                generation: 1,
                expires: NOW + 1000,
            }],
        )
        .await?;

    let hub_accept = tokio::spawn({
        let hub_ep = hub_ep.clone();
        let svc = service.clone();
        async move {
            for token in 1..=2u64 {
                let Some(incoming) = hub_ep.accept().await else {
                    break;
                };
                let conn = incoming.await.expect("hub conn");
                let session = Session::new(conn, hub, Role::Hub).expect("hub session");
                let handler = svc.connection(session.clone(), token);
                tokio::spawn(async move { session.serve(handler).await });
            }
        }
    });

    let hub_addr = EndpointAddr::new(hub).with_ip_addr(
        hub_ep
            .bound_sockets()
            .into_iter()
            .find(|a| a.is_ipv4())
            .expect("hub v4 addr"),
    );

    // 1. Connect on Router 2.2 (NOT 2.3) -> hub.provision must fail with unsupported_version!
    let dev_authority_v22 =
        setup_device_authority(&root.path().join("dev22.db"), hub, &actor, 1, NOW + 1000)?;
    let handler_v22 = Arc::new(DeviceHandler::new_with_dynamic_targets(
        DeviceConfig {
            hub,
            device,
            wal_root: root.path().join("wal22"),
            quarantine: root.path().join("q22"),
            catalog: json!(["expression.set_expression", "speech.speak_chunk"]),
            grants: json!({"coglet": "coglet:unused", "operations": [], "resources": []}),
            kill_switch: None,
            targets: BTreeMap::new(),
            adapter: None,
            profile: None,
        },
        dev_authority_v22,
        root.path().join("unused"),
        Arc::new(|| Some(NOW)),
        device_policy.clone(),
    )?);
    let conn_v22 = dev_ep.connect(hub_addr.clone(), ALPN).await?;
    let sess_v22 = Session::new(conn_v22, device, Role::Device)?;
    let serve_v22 = tokio::spawn({
        let s = sess_v22.clone();
        async move { s.serve(handler_v22).await }
    });
    let enrolled22 = sess_v22
        .request(json!({
            "method": "hub.enroll",
            "target": Value::Null,
            "correlation_id": "30".repeat(16),
            "timeout_ms": 5000,
            "params": {"offer": {"versions": ["2.2", "2.0"]}, "invite": invite},
        }))
        .await?;
    assert_eq!(enrolled22["result"]["selection"]["version"], "2.2");
    while service.gateway_session(&device.to_string()).is_none() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let c1_key = SecretKey::from_bytes(&[91; 32]);
    let (c1, del1) = sign_delegation(&c1_key, hub, device, 1, NOW + 900, &method_refs)?;
    let ops = vec!["speech.speak_chunk".to_owned()];
    let res = vec!["audio.speaker".to_owned()];

    // Outside auto-admit ceiling WITHOUT approval -> permission_denied!
    let no_approval = op_call(
        &hub_state,
        &json!({
            "version": "local-1",
            "operation_id": "31".repeat(16),
            "op": "coglet.register",
            "timeout_ms": 5000,
            "params": {
                "device": device.to_string(),
                "coglet": c1,
                "grant_generation": 1,
                "delegation": del1,
                "operations": ops,
                "resources": res,
                "events": [],
                "actions": [],
                "expires_unix_s": NOW + 900,
            }
        }),
    )
    .await?;
    assert_eq!(no_approval["receipt"]["state"], "failed", "{no_approval}");
    assert_eq!(no_approval["receipt"]["error"]["code"], "permission_denied");

    // Smuggling a private event kind via `events` with empty `operations` -> permission_denied!
    let smuggled_event = op_call(
        &hub_state,
        &json!({
            "version": "local-1",
            "operation_id": "3a".repeat(16),
            "op": "coglet.register",
            "timeout_ms": 5000,
            "params": {
                "device": device.to_string(),
                "coglet": c1,
                "grant_generation": 1,
                "delegation": del1,
                "operations": [],
                "resources": [],
                "events": [{"source": format!("surface:{}", "a".repeat(64)), "kind": "speech.start"}],
                "actions": [],
                "expires_unix_s": NOW + 900,
            }
        }),
    )
    .await?;
    assert_eq!(
        smuggled_event["receipt"]["state"], "failed",
        "{smuggled_event}"
    );
    assert_eq!(
        smuggled_event["receipt"]["error"]["code"],
        "permission_denied"
    );

    // Calling coglet.provision for an unregistered target before any register -> clean permission_denied!
    let unreg_prov = op_call(
        &hub_state,
        &json!({
            "version": "local-1",
            "operation_id": "3b".repeat(16),
            "op": "coglet.provision",
            "timeout_ms": 5000,
            "params": {"device": device.to_string(), "target": c1},
        }),
    )
    .await?;
    assert_eq!(unreg_prov["receipt"]["state"], "failed", "{unreg_prov}");
    assert_eq!(unreg_prov["receipt"]["error"]["code"], "permission_denied");

    // Wrong approver signature -> permission_denied!
    let bad_approval = provision::sign_approval(
        &wrong_approver,
        &hub.to_string(),
        &device.to_string(),
        &c1,
        1,
        1,
        &ops,
        &res,
        NOW + 900,
    )?;
    let wrong_sig_reply = op_call(
        &hub_state,
        &json!({
            "version": "local-1",
            "operation_id": "32".repeat(16),
            "op": "coglet.register",
            "timeout_ms": 5000,
            "params": {
                "device": device.to_string(),
                "coglet": c1,
                "grant_generation": 1,
                "delegation": del1,
                "operations": ops,
                "resources": res,
                "events": [],
                "actions": [],
                "expires_unix_s": NOW + 900,
                "approval": bad_approval,
            }
        }),
    )
    .await?;
    assert_eq!(
        wrong_sig_reply["receipt"]["state"], "failed",
        "{wrong_sig_reply}"
    );
    assert_eq!(
        wrong_sig_reply["receipt"]["error"]["code"],
        "permission_denied"
    );

    // Valid signed approval -> coglet.register succeeds!
    let good_approval = provision::sign_approval(
        &approver_key,
        &hub.to_string(),
        &device.to_string(),
        &c1,
        1,
        1,
        &ops,
        &res,
        NOW + 900,
    )?;
    let reg_ok = op_call(
        &hub_state,
        &json!({
            "version": "local-1",
            "operation_id": "33".repeat(16),
            "op": "coglet.register",
            "timeout_ms": 5000,
            "params": {
                "device": device.to_string(),
                "coglet": c1,
                "grant_generation": 1,
                "delegation": del1,
                "operations": ops,
                "resources": res,
                "events": [],
                "actions": [],
                "expires_unix_s": NOW + 900,
                "approval": good_approval,
            }
        }),
    )
    .await?;
    assert_eq!(reg_ok["receipt"]["state"], "applied", "{reg_ok}");

    // Dispatching coglet.provision over a Router 2.2 session fails with unsupported_version!
    let prov_v22 = op_call(
        &hub_state,
        &json!({
            "version": "local-1",
            "operation_id": "34".repeat(16),
            "op": "coglet.provision",
            "timeout_ms": 5000,
            "params": {"device": device.to_string(), "target": c1},
        }),
    )
    .await?;
    assert_eq!(prov_v22["receipt"]["state"], "failed", "{prov_v22}");
    assert_eq!(prov_v22["receipt"]["error"]["code"], "unsupported_version");

    // 2. Reconnect on Router 2.3 with device_policy (max_targets = 1):
    serve_v22.abort();
    drop(sess_v22);
    let dev_authority_v23 =
        setup_device_authority(&root.path().join("dev23.db"), hub, &actor, 1, NOW + 1000)?;
    let handler_v23 = Arc::new(DeviceHandler::new_with_dynamic_targets(
        DeviceConfig {
            hub,
            device,
            wal_root: root.path().join("wal23"),
            quarantine: root.path().join("q23"),
            catalog: json!(["expression.set_expression", "speech.speak_chunk"]),
            grants: json!({"coglet": "coglet:unused", "operations": [], "resources": []}),
            kill_switch: None,
            targets: BTreeMap::new(),
            adapter: None,
            profile: None,
        },
        dev_authority_v23,
        root.path().join("unused"),
        Arc::new(|| Some(NOW)),
        device_policy,
    )?);
    let conn_v23 = dev_ep.connect(hub_addr, ALPN).await?;
    let sess_v23 = Session::new(conn_v23, device, Role::Device)?;
    let serve_v23 = tokio::spawn({
        let s = sess_v23.clone();
        async move { s.serve(handler_v23).await }
    });
    let enrolled23 = sess_v23
        .request(json!({
            "method": "hub.enroll",
            "target": Value::Null,
            "correlation_id": "35".repeat(16),
            "timeout_ms": 5000,
            "params": {"offer": {"versions": ["2.3", "2.2", "2.0"]}, "invite": Value::Null},
        }))
        .await?;
    assert_eq!(enrolled23["result"]["selection"]["version"], "2.3");
    loop {
        if let Some((tok, _)) = service.gateway_session(&device.to_string())
            && tok == 2
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Approved c1 now provisions cleanly onto cogletd over Router 2.3!
    let prov_ok = op_call(
        &hub_state,
        &json!({
            "version": "local-1",
            "operation_id": "36".repeat(16),
            "op": "coglet.provision",
            "timeout_ms": 5000,
            "params": {"device": device.to_string(), "target": c1},
        }),
    )
    .await?;
    assert_eq!(prov_ok["receipt"]["state"], "applied", "{prov_ok}");

    // Register a second auto-admitted coglet c2 on hub (hub max_targets=2), then
    // attempt coglet.provision -> hits device max_targets=1 quota -> resource_exhausted!
    let c2_key = SecretKey::from_bytes(&[92; 32]);
    let (c2, del2) = sign_delegation(&c2_key, hub, device, 1, NOW + 900, &method_refs)?;
    let reg2 = op_call(
        &hub_state,
        &json!({
            "version": "local-1",
            "operation_id": "37".repeat(16),
            "op": "coglet.register",
            "timeout_ms": 5000,
            "params": {
                "device": device.to_string(),
                "coglet": c2,
                "grant_generation": 1,
                "delegation": del2,
                "operations": ["expression.set_expression"],
                "resources": [],
                "events": [],
                "actions": [],
                "expires_unix_s": NOW + 900,
            }
        }),
    )
    .await?;
    assert_eq!(reg2["receipt"]["state"], "applied", "{reg2}");

    let quota_reply = op_call(
        &hub_state,
        &json!({
            "version": "local-1",
            "operation_id": "38".repeat(16),
            "op": "coglet.provision",
            "timeout_ms": 5000,
            "params": {"device": device.to_string(), "target": c2},
        }),
    )
    .await?;
    assert_eq!(quota_reply["receipt"]["state"], "failed", "{quota_reply}");
    assert_eq!(
        quota_reply["receipt"]["error"]["code"],
        "resource_exhausted"
    );

    serve_v23.abort();
    op_runner.abort();
    op_server.abort();
    hub_accept.abort();
    dev_ep.close().await;
    hub_ep.close().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disabled_dynamic_targets_and_static_collision_fail_closed() -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    let hub_key = SecretKey::from_bytes(&[101; 32]);
    let dev_key = SecretKey::from_bytes(&[102; 32]);
    let static_key = SecretKey::from_bytes(&[103; 32]);
    let hub_ep = Endpoint::builder(presets::Minimal)
        .secret_key(hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let dev_ep = Endpoint::builder(presets::Minimal)
        .secret_key(dev_key)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let hub = hub_ep.id();
    let device = dev_ep.id();
    let actor = format!("hub:{hub}");
    let methods = default_methods();
    let method_refs: Vec<&str> = methods.iter().map(String::as_str).collect();
    let (static_coglet, static_del) =
        sign_delegation(&static_key, hub, device, 1, NOW + 900, &method_refs)?;

    let hub_state = root.path().join("hub");
    std::fs::create_dir_all(&hub_state)?;
    let kernel = Kernel::open(&hub_state, hub, Arc::new(|| Some(NOW)))?;
    kernel.open_window(Duration::from_secs(60)).await?;
    let invite = kernel
        .invite(
            device,
            Duration::from_secs(60),
            vec![Grant {
                method: provision::METHOD.into(),
                target: None,
                generation: 1,
                expires: NOW + 1000,
            }],
        )
        .await?;

    let hub_addr = EndpointAddr::new(hub).with_ip_addr(
        hub_ep
            .bound_sockets()
            .into_iter()
            .find(|a| a.is_ipv4())
            .expect("hub v4 addr"),
    );

    // Case 1: DeviceHandler WITHOUT DynamicTargetPolicy refuses hub.provision with permission_denied.
    let hub_session_tx = tokio::sync::oneshot::channel();
    let hub_accept = tokio::spawn({
        let hub_ep = hub_ep.clone();
        let kernel = kernel.clone();
        async move {
            let incoming = hub_ep.accept().await.unwrap();
            let conn = incoming.await.unwrap();
            let session = Session::new(conn, hub, Role::Hub).unwrap();
            let _ = hub_session_tx.0.send(session.clone());
            session.serve(Arc::new(kernel)).await
        }
    });
    let auth_disabled =
        setup_device_authority(&root.path().join("disabled.db"), hub, &actor, 1, NOW + 1000)?;
    let handler_disabled = Arc::new(DeviceHandler::new(
        DeviceConfig {
            hub,
            device,
            wal_root: root.path().join("wal_dis"),
            quarantine: root.path().join("q_dis"),
            catalog: json!([]),
            grants: json!({"coglet": static_coglet, "operations": [], "resources": []}),
            kill_switch: None,
            targets: BTreeMap::new(),
            adapter: None,
            profile: None,
        },
        auth_disabled,
        root.path().join("unused"),
        Arc::new(|| Some(NOW)),
    )?);
    let conn = dev_ep.connect(hub_addr.clone(), ALPN).await?;
    let dev_sess = Session::new(conn, device, Role::Device)?;
    let dev_serve = tokio::spawn({
        let s = dev_sess.clone();
        async move { s.serve(handler_disabled).await }
    });
    let enrolled = dev_sess
        .request(json!({
            "method": "hub.enroll",
            "target": Value::Null,
            "correlation_id": "40".repeat(16),
            "timeout_ms": 5000,
            "params": {"offer": {"versions": ["2.3", "2.0"]}, "invite": invite},
        }))
        .await?;
    assert_eq!(enrolled["result"]["selection"]["version"], "2.3");
    let hub_sess = hub_session_tx.1.await?;
    let denied = hub_sess
        .request(json!({
            "method": provision::METHOD,
            "target": static_coglet,
            "correlation_id": "41".repeat(16),
            "timeout_ms": 5000,
            "context": {"actor": actor},
            "params": {
                "delegation": static_del,
                "grant_generation": 1,
                "operations": [],
                "resources": [],
            }
        }))
        .await?;
    assert_eq!(denied["type"], "error", "{denied}");
    assert_eq!(denied["error"]["code"], "permission_denied");
    dev_serve.abort();
    hub_accept.abort();
    drop(dev_sess);
    drop(hub_sess);

    // Case 2: DeviceHandler WITH DynamicTargetPolicy refuses collision with a static target -> conflict.
    let hub_session_tx2 = tokio::sync::oneshot::channel();
    let hub_accept2 = tokio::spawn({
        let hub_ep = hub_ep.clone();
        let kernel = kernel.clone();
        async move {
            let incoming = hub_ep.accept().await.unwrap();
            let conn = incoming.await.unwrap();
            let session = Session::new(conn, hub, Role::Hub).unwrap();
            let _ = hub_session_tx2.0.send(session.clone());
            session.serve(Arc::new(kernel)).await
        }
    });
    let auth_static =
        setup_device_authority(&root.path().join("static.db"), hub, &actor, 1, NOW + 1000)?;
    let handler_static = Arc::new(DeviceHandler::new_with_dynamic_targets(
        DeviceConfig {
            hub,
            device,
            wal_root: root.path().join("wal_st"),
            quarantine: root.path().join("q_st"),
            catalog: json!([]),
            grants: json!({"coglet": static_coglet, "operations": [], "resources": []}),
            kill_switch: None,
            targets: BTreeMap::from([(
                static_coglet.clone(),
                coglet_runtime::TargetPin {
                    grant_generation: 1,
                    delegation_generation: 1,
                    native_schedule: None,
                    manage: Default::default(),
                    trace_archive: None,
                    contract_profile: Default::default(),
                    trusted_extension_catalog: None,
                    trusted_extension_catalogs: None,
                    gateway_origin: None,
                },
            )]),
            adapter: None,
            profile: None,
        },
        auth_static,
        root.path().join("unused"),
        Arc::new(|| Some(NOW)),
        DynamicTargetPolicy {
            max_targets: 4,
            provision_grant_generation: 1,
            contract_profile: Default::default(),
            allowed_methods: methods,
            allowed_operations: vec![],
            allowed_resources: vec![],
            approval_signer: None,
            approved_operations: vec![],
            approved_resources: vec![],
            require_approval: false,
            manage: Default::default(),
            native_schedule: None,
            trusted_extension_catalog: None,
            trusted_extension_catalogs: None,
        },
    )?);
    let conn2 = dev_ep.connect(hub_addr, ALPN).await?;
    let dev_sess2 = Session::new(conn2, device, Role::Device)?;
    let dev_serve2 = tokio::spawn({
        let s = dev_sess2.clone();
        async move { s.serve(handler_static).await }
    });
    let enrolled2 = dev_sess2
        .request(json!({
            "method": "hub.enroll",
            "target": Value::Null,
            "correlation_id": "42".repeat(16),
            "timeout_ms": 5000,
            "params": {"offer": {"versions": ["2.3", "2.0"]}, "invite": Value::Null},
        }))
        .await?;
    assert_eq!(enrolled2["result"]["selection"]["version"], "2.3");
    let hub_sess2 = hub_session_tx2.1.await?;
    let conflict = hub_sess2
        .request(json!({
            "method": provision::METHOD,
            "target": static_coglet,
            "correlation_id": "43".repeat(16),
            "timeout_ms": 5000,
            "context": {"actor": actor},
            "params": {
                "delegation": static_del,
                "grant_generation": 1,
                "operations": [],
                "resources": [],
            }
        }))
        .await?;
    assert_eq!(conflict["type"], "error", "{conflict}");
    assert_eq!(conflict["error"]["code"], "conflict");

    dev_serve2.abort();
    hub_accept2.abort();
    dev_ep.close().await;
    hub_ep.close().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lost_reply_reconciles_after_approval_expiry_and_fresh_expired_refuses() -> Result<(), Error>
{
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicU64, Ordering};

    let root = tempfile::tempdir()?;
    let hub_state = root.path().join("hub");
    std::fs::create_dir_all(&hub_state)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hub_state, std::fs::Permissions::from_mode(0o700))?;
    }

    let clock_val = Arc::new(AtomicU64::new(NOW));
    let clock_fn = {
        let c = clock_val.clone();
        Arc::new(move || Some(c.load(Ordering::Acquire)))
    };

    let hub_key = SecretKey::from_bytes(&[91; 32]);
    let dev_key = SecretKey::from_bytes(&[92; 32]);
    let approver_key = SigningKey::from_bytes(&[93; 32]);
    let approver_pub = hex::encode(approver_key.verifying_key().as_bytes());
    let coglet_1_key = SecretKey::from_bytes(&[94; 32]);
    let coglet_2_key = SecretKey::from_bytes(&[95; 32]);
    let coglet_1 = format!("coglet:{}", coglet_1_key.public());
    let coglet_2 = format!("coglet:{}", coglet_2_key.public());

    let hub_ep = Endpoint::builder(presets::Minimal)
        .secret_key(hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let dev_ep = Endpoint::builder(presets::Minimal)
        .secret_key(dev_key)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let hub = hub_ep.id();
    let device = dev_ep.id();
    let actor = format!("hub:{hub}");
    // SAFETY: geteuid reads process UID with no memory effects.
    let uid = unsafe { libc::geteuid() };
    let methods = default_methods();
    let method_refs: Vec<&str> = methods.iter().map(String::as_str).collect();

    let kernel = Kernel::open(&hub_state, hub, clock_fn.clone())?;
    let lock = StateLock::acquire(&hub_state)?;
    let spawn_policy = SpawnPolicy {
        devices: vec![device.to_string()],
        max_targets: 4,
        max_expires_unix_s: NOW + 1000,
        allowed_methods: methods.clone(),
        allowed_operations: vec![],
        allowed_resources: vec![],
        approval_signer: Some(approver_pub.clone()),
        approved_operations: vec!["speech.speak_chunk".into()],
        approved_resources: vec!["audio.speaker".into()],
        require_approval: false,
    };
    let provisioning = Provisioning {
        uid,
        actor: actor.clone(),
        operations: vec!["coglet.register".into(), "coglet.provision".into()],
        max_window_ms: 0,
        memory_sources: vec![],
        grants: vec![GrantPolicy {
            peer: device.to_string(),
            method: provision::METHOD.into(),
            target: None,
            max_expires_unix_s: NOW + 1000,
        }],
    };
    let service = Arc::new(
        Service::new(kernel.clone(), uid, provisioning)?.with_dynamic_spawns(spawn_policy)?,
    );
    let op_socket = OperatorSocket::bind_locked(&lock).await?;
    let op_server = tokio::spawn({
        let svc = service.clone();
        async move { server::serve(op_socket, svc, 16, std::future::pending()).await }
    });
    let op_runner = tokio::spawn({
        let svc = service.clone();
        async move { svc.run().await }
    });

    kernel.open_window(Duration::from_secs(60)).await?;
    let invite = kernel
        .invite(
            device,
            Duration::from_secs(60),
            vec![Grant {
                method: provision::METHOD.into(),
                target: None,
                generation: 1,
                expires: NOW + 1000,
            }],
        )
        .await?;

    let hub_accept = tokio::spawn({
        let hub_ep = hub_ep.clone();
        let svc = service.clone();
        async move {
            let incoming = hub_ep.accept().await.expect("accept");
            let conn = incoming.await.expect("conn");
            let session = Session::new(conn, hub, Role::Hub).expect("session");
            let handler = svc.connection(session.clone(), 1);
            let _ = session.serve(handler).await;
        }
    });

    let device_authority =
        setup_device_authority(&root.path().join("device.db"), hub, &actor, 1, NOW + 1000)?;
    let device_policy = DynamicTargetPolicy {
        max_targets: 4,
        provision_grant_generation: 1,
        contract_profile: Default::default(),
        allowed_methods: methods.clone(),
        allowed_operations: vec![],
        allowed_resources: vec![],
        approval_signer: Some(approver_pub),
        approved_operations: vec!["speech.speak_chunk".into()],
        approved_resources: vec!["audio.speaker".into()],
        require_approval: false,
        manage: Default::default(),
        native_schedule: None,
        trusted_extension_catalog: None,
        trusted_extension_catalogs: None,
    };
    let handler = Arc::new(DeviceHandler::new_with_dynamic_targets(
        DeviceConfig {
            hub,
            device,
            wal_root: root.path().join("wal"),
            quarantine: root.path().join("quarantine"),
            catalog: json!([{
                "events": [],
                "reads": [],
                "actions": ["speech.speak_chunk"],
                "exclusive": ["audio.speaker"]
            }]),
            grants: json!({"coglet": "coglet:unused", "operations": [], "resources": []}),
            kill_switch: None,
            targets: BTreeMap::new(),
            adapter: None,
            profile: None,
        },
        device_authority,
        root.path().join("unused"),
        clock_fn,
        device_policy,
    )?);

    let hub_addr = EndpointAddr::new(hub).with_ip_addr(
        hub_ep
            .bound_sockets()
            .into_iter()
            .find(|a| a.is_ipv4())
            .expect("v4"),
    );
    let dev_conn = dev_ep.connect(hub_addr, ALPN).await?;
    let dev_session = Session::new(dev_conn, device, Role::Device)?;
    let dev_serve = tokio::spawn({
        let s = dev_session.clone();
        let h = handler.clone();
        async move { s.serve(h).await }
    });
    let enrolled = dev_session
        .request(json!({
            "method": "hub.enroll",
            "target": Value::Null,
            "correlation_id": "60".repeat(16),
            "timeout_ms": 5000,
            "params": {"offer": {"versions": ["2.3", "2.0"]}, "invite": invite},
        }))
        .await?;
    assert_eq!(enrolled["result"]["selection"]["version"], "2.3");
    let hub_session = loop {
        if let Some((_, s)) = service.gateway_session(&device.to_string()) {
            break s;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };

    // Register BOTH approval-gated coglets at NOW with short approval expiry (NOW + 50)
    // and longer delegation expiry (NOW + 500).
    let ops = vec!["speech.speak_chunk".to_owned()];
    let res = vec!["audio.speaker".to_owned()];
    let (_, del_1) = sign_delegation(&coglet_1_key, hub, device, 1, NOW + 500, &method_refs)?;
    let app_1 = provision::sign_approval(
        &approver_key,
        &hub.to_string(),
        &device.to_string(),
        &coglet_1,
        1,
        1,
        &ops,
        &res,
        NOW + 50,
    )?;
    let (_, del_2) = sign_delegation(&coglet_2_key, hub, device, 1, NOW + 500, &method_refs)?;
    let app_2 = provision::sign_approval(
        &approver_key,
        &hub.to_string(),
        &device.to_string(),
        &coglet_2,
        1,
        1,
        &ops,
        &res,
        NOW + 50,
    )?;
    for (op_id, cog, del, app) in [
        ("61".repeat(16), &coglet_1, &del_1, &app_1),
        ("62".repeat(16), &coglet_2, &del_2, &app_2),
    ] {
        let reg = op_call(
            &hub_state,
            &json!({
                "version": "local-1",
                "operation_id": op_id,
                "op": "coglet.register",
                "timeout_ms": 5000,
                "params": {
                    "device": device.to_string(),
                    "coglet": cog,
                    "grant_generation": 1,
                    "delegation": del,
                    "operations": ops,
                    "resources": res,
                    "events": [],
                    "actions": [],
                    "expires_unix_s": NOW + 500,
                    "approval": app,
                }
            }),
        )
        .await?;
        assert_eq!(reg["receipt"]["state"], "applied", "{reg}");
    }

    // Commit Coglet 1 directly on the device at NOW under the exact derived child
    // correlation_id for op_id "63..63", simulating a lost reply before hub finish.
    let op_1 = "63".repeat(16);
    let corr_1 = hex::encode(&Sha256::digest(format!("local-1/provision/{uid}/{op_1}"))[..16]);
    let dev_commit = hub_session
        .request(json!({
            "method": provision::METHOD,
            "target": coglet_1,
            "correlation_id": corr_1,
            "timeout_ms": 5000,
            "context": {"actor": actor},
            "params": {
                "delegation": del_1,
                "grant_generation": 1,
                "operations": ops,
                "resources": res,
                "approval": app_1,
            }
        }))
        .await?;
    assert_eq!(dev_commit["type"], "reply", "{dev_commit}");
    assert_eq!(dev_commit["result"]["state"], "applied");
    assert_eq!(dev_commit["result"]["operation_id"], corr_1);

    // Advance clock PAST approval expiry (NOW + 100 > NOW + 50), before delegation expiry.
    clock_val.store(NOW + 100, Ordering::Release);

    // 1. Coglet 1 (already committed on device) MUST reconcile via `hub.receipt`
    //    and report `applied` even though approval_expires has elapsed!
    let reconciled = op_call(
        &hub_state,
        &json!({
            "version": "local-1",
            "operation_id": op_1,
            "op": "coglet.provision",
            "timeout_ms": 5000,
            "params": {"device": device.to_string(), "target": coglet_1}
        }),
    )
    .await?;
    assert_eq!(reconciled["receipt"]["state"], "applied", "{reconciled}");
    assert_eq!(reconciled["result"]["operation_id"], corr_1);

    // 2. Coglet 2 (NEVER committed on device) MUST fail closed on fresh-admission
    //    approval expiry after `hub.receipt` confirms absence!
    let expired_fresh = op_call(
        &hub_state,
        &json!({
            "version": "local-1",
            "operation_id": "64".repeat(16),
            "op": "coglet.provision",
            "timeout_ms": 5000,
            "params": {"device": device.to_string(), "target": coglet_2}
        }),
    )
    .await?;
    assert_eq!(
        expired_fresh["receipt"]["state"], "failed",
        "{expired_fresh}"
    );
    assert_eq!(
        expired_fresh["receipt"]["error"]["code"],
        "permission_denied"
    );

    dev_serve.abort();
    op_runner.abort();
    op_server.abort();
    hub_accept.abort();
    dev_ep.close().await;
    hub_ep.close().await;
    Ok(())
}
