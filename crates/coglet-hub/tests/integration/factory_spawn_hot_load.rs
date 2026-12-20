//! Full 5-step end-to-end hot-load test (ADR-0054 slice 2):
//! Factory `outbox` (`factory.spawn_proposal`) -> `SpawnProvisioner` (compile WAT,
//! ABI admission, real WAMR smoke test, mint Coglet Z key, live `coglet.register`
//! & `coglet.provision` over `operator.sock`, live `manage.patch` -> `hub.install`
//! -> `hub.start` -> `hub.status == "running"` over Router 2.3 iroh to `cogletd`).
#![cfg(unix)]
use coglet_hub::{
    Kernel,
    operator::{
        server,
        service::{GrantPolicy, Provisioning, Service, SpawnPolicy},
        socket::{OperatorSocket, StateLock},
    },
    spawn_provisioner::{
        ApprovalGate, OUTBOX_KIND, ProvisionerPolicy, SmokeTester, SpawnBudgets, SpawnProposal,
        SpawnProvisioner,
    },
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    provision,
    transport::{ALPN, Role, Session},
};
use coglet_runtime::{DeviceConfig, DeviceHandler, DynamicTargetPolicy};
use ed25519_dalek::SigningKey;
use iroh::{Endpoint, EndpointAddr, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

type Error = Box<dyn std::error::Error + Send + Sync>;
const NOW: u64 = 1_800_000_000;

const VALID_WAT: &str = "(module \
    (memory (export \"memory\") 1 2) \
    (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) \
    (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))";

const TRAPPING_WAT: &str = "(module \
    (memory (export \"memory\") 1 2) \
    (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) \
    (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) unreachable))";

/// Real WAMR sandbox smoke tester: instantiates compiled `step.wasm` in a
/// disposable `RuntimeService` with `NativeEngine` and executes a real step.
struct WamrSmokeTester;

impl SmokeTester for WamrSmokeTester {
    fn verify_wasm(&self, wasm: &[u8], manifest: &Value) -> Result<(), String> {
        use sha2::{Digest, Sha256};
        let wasm_hash = hex::encode(Sha256::digest(wasm));
        let provenance = json!({
            "version": "2.0",
            "source_tree": wasm_hash,
            "recipe_sha256": "aa".repeat(32),
            "policy_sha256": "bb".repeat(32),
            "transform_sha256": "cc".repeat(32),
            "original_sha256": wasm_hash,
            "rewritten_sha256": wasm_hash,
        });
        let prov_bytes = coglet_proto::wire::encode(&provenance).map_err(|e| e.to_string())?;
        let setup = json!({
            "manifest": manifest,
            "initial_files": {
                "/code/bin/step.wasm": hex::encode(wasm),
                "/code/build/provenance.cbor": hex::encode(prov_bytes),
                "/code/manifest.json": hex::encode(serde_json::to_vec(manifest).map_err(|e| e.to_string())?),
            },
            "initial_effect_ids": {"actions": [], "timers": [], "llm_requests": []},
            "initial_llm_requests": [],
            "initial_inbox_wakes": [],
            "initial_timers": [],
            "initial_time": 0,
        });
        // Execute one real native WAMR step with a synthetic event; traps fail closed.
        let mut engine = coglet_runtime::NativeEngine::new(
            wasm.to_vec(),
            &manifest["budgets"],
            1_048_576,
            65_536,
        )
        .map_err(|e| format!("smoke_init_failed: {e}"))?;
        let mut runtime = coglet_runtime::Runtime::from_fixture(&setup)?;
        let step_result = runtime
            .step(
                &json!({
                    "trace_id": "55".repeat(16),
                    "coglet": manifest["id"],
                    "step": 0,
                    "previous": Value::Null,
                    "logical_time": 1,
                    "seed": 1,
                    "boundary": [],
                    "grants": [],
                    "events": [{
                        "source": manifest["id"],
                        "kind": "hub.note",
                        "seq": 0,
                        "logical_time": 1,
                        "payload": {},
                        "correlation_id": "66".repeat(16),
                    }],
                    "budgets": manifest["budgets"],
                }),
                &mut engine,
            )
            .map_err(|e| format!("smoke_step_failed: {e}"))?;
        if step_result["journal"]["status"] != json!("committed") {
            return Err(format!(
                "smoke_step_failed: {}",
                step_result["journal"]["failure"]
            ));
        }
        Ok(())
    }
}

struct FlagApprovalGate(Arc<AtomicBool>);
impl ApprovalGate for FlagApprovalGate {
    fn approve(&self, _proposal: &SpawnProposal) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

fn factory_outbox_db() -> rusqlite::Connection {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../../../../coglets/factory/migrations/0001.sql"
    ))
    .unwrap();
    db
}

fn insert_outbox_proposal(db: &rusqlite::Connection, intent_id: &str, proposal: &SpawnProposal) {
    let proposal_json = serde_json::to_string(proposal).unwrap();
    let payload_cbor = coglet_types::encode_profile(&coglet_types::Value::Map(vec![
        (
            coglet_types::Value::Text("owner".into()),
            coglet_types::Value::Text(proposal.owner.clone()),
        ),
        (
            coglet_types::Value::Text("proposal_json".into()),
            coglet_types::Value::Text(proposal_json),
        ),
        (
            coglet_types::Value::Text("ticket".into()),
            coglet_types::Value::Text(proposal.ticket.clone()),
        ),
    ]))
    .unwrap();
    db.execute(
        "INSERT INTO outbox(intent_id, idempotency_key, kind, payload_cbor_hex, correlation_id, state, attempt, version)
         VALUES(?1, ?1, ?2, ?3, ?4, 'pending', 0, 1)",
        rusqlite::params![intent_id, OUTBOX_KIND, hex::encode(payload_cbor), proposal.ticket],
    )
    .unwrap();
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

fn setup_device_authority(
    path: &Path,
    hub: iroh::EndpointId,
    actor: &str,
    expires: u64,
) -> Result<Authority, Error> {
    let authority = Authority::open(path)?;
    let prov_grant = Grant {
        method: provision::METHOD.into(),
        target: None,
        generation: 1,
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
async fn factory_outbox_to_running_coglet_z_and_refusal_gates() -> Result<(), Error> {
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

    let hub_key = SecretKey::from_bytes(&[111; 32]);
    let dev_key = SecretKey::from_bytes(&[112; 32]);
    let approval_key = SigningKey::from_bytes(&[113; 32]);
    let approval_pub = hex::encode(approval_key.verifying_key().as_bytes());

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

    // Start live coglet-hub with SpawnPolicy (auto-admit expression, approval-gated speech).
    let kernel = Kernel::open(&hub_state, hub, Arc::new(|| Some(NOW)))?;
    let lock = StateLock::acquire(&hub_state)?;
    let spawn_policy = SpawnPolicy {
        devices: vec![device.to_string()],
        max_targets: 4,
        max_expires_unix_s: NOW + 2000,
        allowed_methods: methods.clone(),
        allowed_operations: vec!["expression.set_expression".into()],
        allowed_resources: vec![],
        approval_signer: Some(approval_pub.clone()),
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
            max_expires_unix_s: NOW + 2000,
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
                expires: NOW + 2000,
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

    // Start live cogletd DeviceHandler with zero static targets and matching DynamicTargetPolicy.
    let device_authority =
        setup_device_authority(&root.path().join("device.db"), hub, &actor, NOW + 2000)?;
    let device_policy = DynamicTargetPolicy {
        max_targets: 4,
        provision_grant_generation: 1,
        contract_profile: Default::default(),
        allowed_methods: methods.clone(),
        allowed_operations: vec!["expression.set_expression".into()],
        allowed_resources: vec![],
        approval_signer: Some(approval_pub),
        approved_operations: vec!["speech.speak_chunk".into()],
        approved_resources: vec!["audio.speaker".into()],
        require_approval: false,
        manage: Default::default(),
        native_schedule: Some(json!({
            "trace_id": "00".repeat(16),
            "seed": 7,
            "runtime_bytes": 1_048_576,
            "stack_bytes": 65_536,
        })),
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
                "actions": ["expression.set_expression", "speech.speak_chunk"],
                "exclusive": ["audio.speaker"]
            }]),
            grants: json!({"coglet": "coglet:unused", "operations": [], "resources": []}),
            kill_switch: Some(kill_switch),
            targets: BTreeMap::new(),
            adapter: None,
            profile: None,
        },
        device_authority,
        root.path().join("unused-validator"),
        Arc::new(|| Some(NOW)),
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
            "correlation_id": "50".repeat(16),
            "timeout_ms": 5000,
            "params": {"offer": {"versions": ["2.3", "2.2", "2.0"]}, "invite": invite},
        }))
        .await?;
    assert_eq!(enrolled["result"]["selection"]["version"], "2.3");
    let hub_session = loop {
        if let Some((_, s)) = service.gateway_session(&device.to_string()) {
            break s;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let sessions = BTreeMap::from([(device.to_string(), hub_session)]);

    // Construct SpawnProvisioner with real WamrSmokeTester + controllable ApprovalGate.
    let approve_flag = Arc::new(AtomicBool::new(false));
    let provisioner = SpawnProvisioner::new(
        ProvisionerPolicy {
            hub_state_dir: hub_state.clone(),
            hub_key: hub_key.clone(),
            actor: actor.clone(),
            compute_mode: coglet_engine_wamr::COMPUTE_MODE.into(),
            allowed_devices: BTreeSet::from([device.to_string()]),
            allowed_methods: methods.iter().cloned().collect(),
            allowed_operations: BTreeSet::from(["expression.set_expression".into()]),
            allowed_resources: BTreeSet::new(),
            approved_operations: BTreeSet::from(["speech.speak_chunk".into()]),
            approved_resources: BTreeSet::from(["audio.speaker".into()]),
            require_approval: false,
            max_budgets: SpawnBudgets {
                compute: 50_000,
                memory_pages: 4,
                wall_time_us: 5_000_000,
                max_events: 32,
                host_bytes: 131_072,
            },
            grant_ttl_secs: 600,
            approval_key: Some(approval_key),
        },
        Arc::new(WamrSmokeTester),
        Some(Arc::new(FlagApprovalGate(approve_flag.clone()))),
    )?;

    let mut factory_db = factory_outbox_db();
    let coglet_a = format!("coglet:{}", "a".repeat(64));

    // Proposal 1 (Auto-admit happy path): valid WAT + allowed operation -> Coglet Z running!
    let p_ok = SpawnProposal {
        owner: coglet_a.clone(),
        ticket: "11".repeat(16),
        device: device.to_string(),
        name: "helper-z".into(),
        goal: "Emit expressions".into(),
        source_wat: VALID_WAT.into(),
        operations: vec!["expression.set_expression".into()],
        resources: vec![],
        methods: methods.clone(),
        budgets: SpawnBudgets {
            compute: 10_000,
            memory_pages: 2,
            wall_time_us: 2_000_000,
            max_events: 16,
            host_bytes: 65_536,
        },
        expires_at: NOW + 900,
    };
    // Proposal 2 (Trapping Wasm): fails WamrSmokeTester BEFORE touching hub/cogletd!
    let mut p_trap = p_ok.clone();
    p_trap.ticket = "22".repeat(16);
    p_trap.source_wat = TRAPPING_WAT.into();

    // Proposal 3 (Over budget): rejected before compile!
    let mut p_budget = p_ok.clone();
    p_budget.ticket = "33".repeat(16);
    p_budget.budgets.compute = 999_999;

    // Proposal 4 (Private capability without operator approval): rejected by ApprovalGate!
    let mut p_denied = p_ok.clone();
    p_denied.ticket = "44".repeat(16);
    p_denied.operations = vec!["speech.speak_chunk".into()];
    p_denied.resources = vec!["audio.speaker".into()];

    // Proposal 5 (Syntax-invalid multiline WAT): compile error is sanitized to single-line <= 1024 bytes.
    let mut p_syntax = p_ok.clone();
    p_syntax.ticket = "45".repeat(16);
    p_syntax.source_wat = "(module\n  (not_a_real_opcode\n    invalid))".into();

    // Pre-mutation offline device: valid proposal returns to `pending` (NOT `uncertain`)
    // and succeeds once the device session connects.
    insert_outbox_proposal(&factory_db, "intent-1-ok", &p_ok);
    let empty_sessions = BTreeMap::new();
    let offline_outcomes = provisioner
        .process_outbox_once(&mut factory_db, &empty_sessions, NOW)
        .await?;
    assert!(offline_outcomes.is_empty());
    let state_after_offline: String = factory_db.query_row(
        "SELECT state FROM outbox WHERE intent_id='intent-1-ok'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(state_after_offline, "pending");

    insert_outbox_proposal(&factory_db, "intent-2-trap", &p_trap);
    insert_outbox_proposal(&factory_db, "intent-3-budget", &p_budget);
    insert_outbox_proposal(&factory_db, "intent-4-denied", &p_denied);
    insert_outbox_proposal(&factory_db, "intent-4b-syntax", &p_syntax);

    let outcomes = provisioner
        .process_outbox_once(&mut factory_db, &sessions, NOW)
        .await?;
    assert_eq!(outcomes.len(), 5);

    // 1. Coglet Z is genuinely running on live cogletd!
    assert_eq!(outcomes[0].status, "running", "{:?}", outcomes[0]);
    let coglet_z = outcomes[0].coglet_id.as_ref().expect("coglet_id");
    let svc_z = handler
        .share_service(coglet_z)
        .expect("Coglet Z opened on running cogletd");
    assert_eq!(svc_z.lock().unwrap().managed_status()["state"], "running");

    // 2. Trapping Wasm failed smoke test.
    assert_eq!(outcomes[1].status, "failed");
    assert!(
        outcomes[1]
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("smoke_step_failed")),
        "{:?}",
        outcomes[1]
    );

    // 3. Over-budget failed ceiling check.
    assert_eq!(outcomes[2].status, "failed");
    assert_eq!(outcomes[2].reason.as_deref(), Some("budget_exceeded"));

    // 4. Unapproved private capability denied by ApprovalGate.
    assert_eq!(outcomes[3].status, "failed");
    assert_eq!(outcomes[3].reason.as_deref(), Some("approval_denied"));

    // 4b. Syntax-invalid WAT error is sanitized (no control chars / newlines, <= 1024 bytes).
    assert_eq!(outcomes[4].status, "failed");
    let syntax_reason = outcomes[4].reason.as_deref().expect("syntax reason");
    assert!(
        syntax_reason.starts_with("compile_failed:"),
        "{syntax_reason}"
    );
    assert!(syntax_reason.len() <= 1024);
    assert!(!syntax_reason.chars().any(char::is_control));

    // Every failed outcome conforms to Factory's `factory.spawn_result` text contract.
    for out in &outcomes[1..] {
        let r = out.reason.as_deref().expect("reason");
        assert!(!r.is_empty() && r.len() <= 1024 && !r.chars().any(char::is_control));
    }

    // Re-polling outbox is idempotent (all 4 rows already terminal, 0 new spawns!).
    let second_poll = provisioner
        .process_outbox_once(&mut factory_db, &sessions, NOW)
        .await?;
    assert!(second_poll.is_empty());

    // 5. Now flip ApprovalGate ON and enqueue an approval-gated private-op proposal -> succeeds end-to-end!
    approve_flag.store(true, Ordering::Release);
    let mut p_approved = p_denied;
    p_approved.ticket = "55".repeat(16);
    insert_outbox_proposal(&factory_db, "intent-5-approved", &p_approved);
    let approved_outcomes = provisioner
        .process_outbox_once(&mut factory_db, &sessions, NOW)
        .await?;
    assert_eq!(approved_outcomes.len(), 1);
    assert_eq!(
        approved_outcomes[0].status, "running",
        "{:?}",
        approved_outcomes[0]
    );
    let coglet_z2 = approved_outcomes[0].coglet_id.as_ref().expect("coglet_z2");
    assert_ne!(coglet_z, coglet_z2);
    assert_eq!(
        handler
            .share_service(coglet_z2)
            .expect("approved coglet running")
            .lock()
            .unwrap()
            .managed_status()["state"],
        "running"
    );

    dev_serve.abort();
    op_runner.abort();
    op_server.abort();
    hub_accept.abort();
    dev_ep.close().await;
    hub_ep.close().await;
    Ok(())
}
