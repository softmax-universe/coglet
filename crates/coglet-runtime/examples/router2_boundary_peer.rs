//! Current-router2 dual-backend native active-boundary inbox/cancel peer.
//! Raw trusted-local transport: does not qualify Kernel sender relay policy.
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    manage_patch::{Patch, code_tree_hash},
    signing,
    transport::{ALPN, Role, Session},
    wire,
};
use coglet_runtime::{DeviceConfig, DeviceHandler, TargetPin, digest};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::io::AsyncWriteExt;
#[path = "../../coglet-mock/examples/support/router2_backend.rs"]
pub mod backend;
#[allow(dead_code)]
#[path = "support/router2_handler_trace.rs"]
mod handler_trace;
#[allow(dead_code)]
#[path = "support/router2_boundary_oracle.rs"]
mod oracle;
#[path = "support/router2_pressure.rs"]
mod pressure;
#[allow(dead_code)]
#[path = "support/router2_sender.rs"]
mod sender;
#[path = "support/router2_sender_oracle.rs"]
mod sender_oracle;
#[path = "../../coglet-mock/examples/support/router2_sql_snapshot.rs"]
mod sql_snapshot;
use backend::Backend;
type Error = Box<dyn std::error::Error + Send + Sync>;
const NOW: u64 = 1_800_000_000;
const CASES: &[&str] = &[
    "native-inbox-boundary-queued",
    "native-queue-backpressure",
    "sender-native-inbox-cancel",
];
// Step zero commits without host effects. A later step really enters native
// WAMR and runs until its admitted wall budget; no synthetic engine or latch.
const BUSY: &str = r#"(module (memory (export "memory") 1 2)
    (func (export "abi_alloc") (param i32) (result i32) i32.const 0)
    (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
      local.get 2 i64.const 0 i64.gt_u
      if (loop $busy i32.const 0 i32.const 0 i32.const 65536 memory.fill br $busy) end i32.const 0))"#;

/// Independent Python expectation for this case over the exact counter bytes.
fn expectation(case: &str, wasm: &std::path::Path) -> Result<Value, Error> {
    let out = std::process::Command::new("python3")
        .arg("crates/coglet-runtime/tools/generate_router2_boundary_cases.py")
        .arg("--case")
        .arg(case)
        .arg("--wasm")
        .arg(wasm)
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "independent expectation failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}

fn grant_for(
    authority: &Authority,
    hub: iroh::EndpointId,
    grants: &[Grant],
    actor: &str,
) -> Result<(), Error> {
    let scope = Scope {
        actor: actor.into(),
        ticket: None,
    };
    for grant in grants {
        authority.provision_scope(hub, &scope, grant)?;
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let case = std::env::var("COGLET_CONFORMANCE_CASE")?;
    let sender_mode = case == "sender-native-inbox-cancel";
    if !CASES.contains(&case.as_str()) {
        return Err("unsupported native fixture".into());
    }
    let fixture: Value =
        serde_json::from_slice(&std::fs::read(format!("conformance/hub2/{case}.json"))?)?;
    let steps = fixture["steps"].as_array().ok_or("missing steps")?;
    let module = tempfile::NamedTempFile::new()?;
    // Bulk-memory work keeps both real native holds wall-bound within WAMR's
    // admitted compute range; a cheap spin can exhaust compute on faster hosts.
    let wasm = wat::parse_str(BUSY)?;
    std::fs::write(module.path(), &wasm)?;
    let wasm_path = module.path().to_owned();
    let mut expected = expectation(
        if sender_mode {
            "native-inbox-boundary-queued"
        } else {
            &case
        },
        &wasm_path,
    )?;
    if expected["wasm_sha256"] != hex::encode(Sha256::digest(&wasm)) {
        return Err("expectation was not derived from the exact counter bytes".into());
    }
    let methods: Vec<&str> = expected["lifecycle_methods"]
        .as_array()
        .ok_or("lifecycle methods")?
        .iter()
        .map(|m| m.as_str().ok_or("method"))
        .collect::<Result<_, _>>()?;
    let root = tempfile::tempdir()?;
    let router = Backend::start().await?;
    let hub = router.addr().id;
    let endpoint = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::from_bytes(&[5; 32]))
        .bind()
        .await?;
    let device = endpoint.id();
    let key = SecretKey::from_bytes(&[3; 32]);
    let target = format!("coglet:{}", key.public());
    let actor = format!("hub:{hub}");
    if target != expected["target"]
        || actor != expected["actor"]
        || hub.to_string() != expected["hub"]
    {
        return Err("fixed identities drifted from the Python-generated expectations".into());
    }
    let grant_generation = expected["grant_generation"]
        .as_u64()
        .ok_or("grant generation")?;
    let delegation_generation = expected["delegation_generation"]
        .as_u64()
        .ok_or("delegation generation")?;
    let grants: Vec<_> = methods
        .iter()
        .map(|m| Grant {
            method: (*m).into(),
            target: Some(target.clone()),
            expires: NOW + 1000,
            generation: grant_generation,
        })
        .collect();
    let statement = json!({"purpose":"delegation","hub":hub.to_string(),"device":device.to_string(),
        "coglet":target,"generation":delegation_generation,"expires":NOW+1000,"methods":methods});
    let signature = hex::encode(
        key.sign(&signing::preimage("delegation", &statement)?)
            .to_bytes(),
    );
    let delegation =
        json!({"statement":statement,"signer":key.public().to_string(),"signature":signature});
    expected["delegation"] = delegation.clone();
    router.kernel().open_window(Duration::from_secs(60)).await?;
    let invite = router
        .kernel()
        .invite(device, Duration::from_secs(60), grants.clone())
        .await?;
    router
        .kernel()
        .register(coglet_hub::Registration {
            coglet: target.clone(),
            device: device.to_string(),
            grant_generation,
            delegation: delegation.clone(),
            events: vec![],
            actions: vec![],
        })
        .await?;
    let authority_path = root.path().join("authority.db");
    let authority = Authority::open(&authority_path)?;
    authority.open_window(Duration::from_secs(60))?;
    let invite_hub = authority.issue_invite(hub, Duration::from_secs(60), grants.clone())?;
    authority.enroll(hub, Some(&invite_hub))?;
    grant_for(&authority, hub, &grants, &actor)?;
    // The foreign actor has exact method authority, but cannot borrow the
    // original actor's receipt/cancellation scope.
    grant_for(
        &authority,
        hub,
        &grants,
        "hub:ca93ac1705187071d67b83c7ff0efe8108e8ec4530575d7726879333dbdabe7c",
    )?;
    authority.accept_delegation(hub, device, &target, &delegation, || Some(NOW))?;
    std::fs::write(root.path().join("kill.json"), b"{\"latched\":false}")?;
    let pin: TargetPin = serde_json::from_value(json!({
        "grant_generation": grant_generation,
        "delegation_generation": delegation_generation,
        "native_schedule": expected["schedule"],
        "manage": {"read_paths":["/data/","/logs/"],"write_paths":[]},
    }))?;
    let config = DeviceConfig {
        hub,
        device,
        wal_root: root.path().join("wal"),
        quarantine: root.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":target,"operations":[],"resources":[]}),
        kill_switch: Some(root.path().join("kill.json")),
        targets: BTreeMap::from([(target.clone(), pin)]),
        adapter: None,
        profile: None,
    };
    drop(authority);
    let config_for_reopen = config.clone();
    let handler = Arc::new(DeviceHandler::new(
        config,
        Authority::open(&authority_path)?,
        root.path().join("unused-git-validator"),
        Arc::new(|| Some(NOW)),
    )?);
    let device_session = Session::new(
        endpoint.connect(router.addr(), ALPN).await?,
        device,
        Role::Device,
    )?;
    let trace = handler_trace::Trace::default();
    let serving = tokio::spawn(
        device_session
            .clone()
            .serve(Arc::new(handler_trace::Observed {
                inner: handler.clone(),
                trace: trace.clone(),
            })),
    );
    let enrolled = device_session.request(json!({"method":"hub.enroll","target":null,"timeout_ms":2000,"correlation_id":"ff".repeat(16),"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await?;
    if enrolled["result"]["selection"]["version"] != "2.0" {
        return Err("real router enrollment failed".into());
    }
    let connection = router
        .connection(device)
        .await
        .ok_or("router lost accepted connection")?;
    let (patch, revision) = signed_patch(&hub.to_string(), &target, &expected)?;
    let staged = transfer(
        &connection,
        json!({"correlation_id":"01".repeat(16),"method":"manage.patch","target":target,"params":{"size":patch.len(),"sha256":hex::encode(Sha256::digest(&patch))},"context":{"actor":actor},"timeout_ms":10000}),
        &patch,
    )
    .await?;
    if staged["result"]["state"] != "applied" {
        return Err(format!("trusted-local patch staging failed: {staged}").into());
    }
    let installed = unary(
        &connection,
        json!({"correlation_id":"02".repeat(16),"method":"hub.install","target":target,"params":{"initial":revision,"delegation":delegation},"context":{"actor":actor},"timeout_ms":10000}),
    )
    .await?;
    if installed["result"]["state"] != "applied" {
        return Err(format!("trusted-local install failed: {installed}").into());
    }
    let sender_policy = if sender_mode {
        use coglet_hub::operator::service::{SenderMapping, SenderPolicy};
        let mappings = [
            &actor,
            &format!("hub:{}", SecretKey::from_bytes(&[4; 32]).public()),
        ]
        .into_iter()
        .map(|owner| SenderMapping {
            actor: owner.clone(),
            ticket: None,
            device: device.to_string(),
            target: target.clone(),
            methods: vec![
                "hub.inbox".into(),
                "hub.cancel".into(),
                "hub.receipt".into(),
            ],
            write_paths: vec![],
            inbox_senders: vec![actor.clone()],
            max_expires_unix_s: NOW + 1000,
        })
        .collect();
        let policy = SenderPolicy {
            uid: 1000,
            mappings,
        };
        router.service().configure_sender(policy.clone()).await?;
        Some(policy)
    } else {
        None
    };
    let wal = root
        .path()
        .join("wal")
        .join(digest(target.as_bytes()))
        .join("state.wal");
    for name in ["start", "pause", "first"] {
        let request = expected["requests"]
            .get(name)
            .ok_or("missing prerequisite request")?
            .clone();
        let method = request["method"].as_str().ok_or("prerequisite method")?;
        let op = request["correlation_id"].clone();
        let reply = unary(&connection, request.clone()).await?;
        let receipt = if method == "manage.step" {
            &reply["result"]["receipt"]
        } else {
            &reply["result"]
        };
        if receipt != &json!({"operation_id":op,"state":"applied","step":0,"error":null}) {
            return Err(format!("native boundary prerequisite {method} failed: {reply}").into());
        }
    }
    let before_hold = std::fs::read(&wal)?;
    oracle::check_baseline(&before_hold, &expected)?;
    let held_connection = connection.clone();
    let held_request = expected["requests"]["hold"].clone();
    let hold = tokio::spawn(async move { unary(&held_connection, held_request).await });
    let shared = handler
        .share_service(&target)
        .ok_or("missing native service")?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if shared.try_lock().is_ok_and(|s| s.has_unresolved_attempt()) {
                break Ok::<(), Error>(());
            }
            if hold.is_finished() {
                return Err("native step ended before active-attempt fence".into());
            }
            tokio::task::yield_now().await;
        }
    })
    .await??;
    if case == "native-queue-backpressure" {
        pressure::run(&connection, &shared, &wal, &expected, steps, hold).await?;
        drop(shared);
        serving.abort();
        match serving.await {
            Err(e) if e.is_cancelled() => {}
            other => return Err(format!("pressure receiver retirement: {other:?}").into()),
        }
        drop(handler);
        pressure::verify(&std::fs::read(&wal)?, &expected, 1)?;
        endpoint.close().await;
        router.close().await?;
        return Ok(());
    }
    // No repair/reopen/valid successor is allowed before this strict observation.
    oracle::checkpoint(&std::fs::read(&wal)?, &expected, "held")?;
    eprintln!("COGLET_ROUTER_READY");
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let mut first_reply: BTreeMap<String, (Value, Value)> = BTreeMap::new();
    let mut phase = "held";
    for step in steps {
        if step.get("send").is_some() {
            if hold.is_finished()
                || !shared
                    .lock()
                    .map_err(|_| "poisoned service")?
                    .has_unresolved_attempt()
            {
                return Err("boundary case lost its real active guest fence".into());
            }
            let frame = wire::read_frame(&mut input).await?;
            let id = frame["correlation_id"]
                .as_str()
                .ok_or("correlation id")?
                .to_owned();
            let before = std::fs::read(&wal)?;
            let reply = if sender_mode {
                if frame["method"] == "hub.cancel" {
                    let mut foreign = frame.clone();
                    foreign["correlation_id"] = json!("e1".repeat(16));
                    foreign["context"]["actor"] =
                        json!(format!("hub:{}", SecretKey::from_bytes(&[4; 32]).public()));
                    let callbacks = trace.snapshot();
                    let router_db = router.state_path().join("kernel.db");
                    let sql_before = (
                        sql_snapshot::dump(&authority_path)?,
                        sql_snapshot::dump(&router_db)?,
                    );
                    if !matches!(
                        router.service().send_client(client_peer(), foreign).await,
                        Err(coglet_hub::Error::Denied)
                    ) || std::fs::read(&wal)? != before
                        || trace.snapshot() != callbacks
                    {
                        return Err(
                            "sender accepted cross-actor cancellation or changed WAL".into()
                        );
                    }
                    sql_snapshot::identical(&sql_before.0, &sql_snapshot::dump(&authority_path)?)?;
                    sql_snapshot::identical(&sql_before.1, &sql_snapshot::dump(&router_db)?)?;
                }
                sender::exact_authority(
                    &router,
                    sender_policy.as_ref().ok_or("sender policy")?,
                    &wal,
                    &authority_path,
                    &trace,
                    &frame,
                )
                .await?;
                router
                    .service()
                    .send_client(client_peer(), frame.clone())
                    .await?
            } else {
                unary(&connection, frame.clone()).await?
            };
            if reply["type"] == "error" {
                let want = json!({"type":"error","correlation_id":id,"error":{"code":"not_found","message":"not_found","retryable":false}});
                if reply != want || std::fs::read(&wal)? != before {
                    return Err(
                        "cross-actor cancellation changed/disclosed original custody".into(),
                    );
                }
            } else {
                if frame["method"] == "hub.inbox" {
                    phase = "queued";
                }
                if frame["method"] == "hub.cancel" {
                    phase = "cancelled";
                }
                let want = if phase == "queued" {
                    &expected["receiver"][phase]["operations"]
                        [expected["requests"]["inbox"]["correlation_id"]
                            .as_str()
                            .ok_or("inbox id")?]["receipt"]
                } else {
                    &expected["receiver"][phase]["cancellations"]
                        [expected["requests"]["cancel"]["correlation_id"]
                            .as_str()
                            .ok_or("cancel id")?]["receipt"]
                };
                if reply != json!({"type":"reply","correlation_id":id,"result":want}) {
                    return Err(format!("complete boundary receipt differs: {reply}").into());
                }
            }
            if let Some((original_request, original_reply)) = first_reply.get(&id) {
                if original_request != &frame
                    || original_reply != &reply
                    || std::fs::read(&wal)? != before
                {
                    return Err("boundary exact retry changed original custody".into());
                }
            } else {
                first_reply.insert(id, (frame, reply.clone()));
            }
            oracle::checkpoint(&std::fs::read(&wal)?, &expected, phase)?;
            if hold.is_finished() {
                return Err("guest completed before queued/cancelled checkpoint".into());
            }
            wire::write_frame(&mut output, &reply).await?;
            output.flush().await?;
        } else if step.get("match").is_none() {
            return Err("unsupported boundary schedule step".into());
        }
    }
    if sender_mode {
        let requests: Vec<Value> = steps
            .iter()
            .filter_map(|s| s.get("send").cloned())
            .collect();
        sender_oracle::verify(&router.state_path().join("kernel.db"), &requests)?;
    }
    let held_reply = tokio::time::timeout(Duration::from_secs(8), hold).await???;
    if held_reply
        != json!({"type":"reply","correlation_id":expected["requests"]["hold"]["correlation_id"],"result":expected["receiver"]["final"]["operations"][expected["requests"]["hold"]["correlation_id"].as_str().ok_or("hold id")?]["response"]})
    {
        return Err(format!(
            "real bounded guest did not finish with its retained failure: {held_reply}"
        )
        .into());
    }
    oracle::checkpoint(&std::fs::read(&wal)?, &expected, "final")?;
    // Retry cancellation after native progress, before reopen: immutable original receipt.
    let before = std::fs::read(&wal)?;
    let reply = if sender_mode {
        sender::exact_authority(
            &router,
            sender_policy.as_ref().ok_or("sender policy")?,
            &wal,
            &authority_path,
            &trace,
            &expected["requests"]["cancel"],
        )
        .await?;
        router
            .service()
            .send_client(client_peer(), expected["requests"]["cancel"].clone())
            .await?
    } else {
        unary(&connection, expected["requests"]["cancel"].clone()).await?
    };
    if reply["result"]
        != expected["receiver"]["final"]["cancellations"]
            [expected["requests"]["cancel"]["correlation_id"]
                .as_str()
                .ok_or("cancel id")?]["receipt"]
        || std::fs::read(&wal)? != before
    {
        return Err("old cancel retry after guest progress changed custody".into());
    }
    drop(shared);
    if serving.is_finished() {
        return Err(format!(
            "native receiver ended before intentional retirement: {:?}",
            serving.await
        )
        .into());
    }
    serving.abort();
    match serving.await {
        Err(e) if e.is_cancelled() => {}
        other => return Err(format!("unexpected native receiver retirement: {other:?}").into()),
    }
    drop(handler);
    let original = std::fs::read(&wal)?;
    oracle::verify(&original, &expected)?;
    // A real receiver reopen must retain the cancelled operation and exact retry.
    // The original WAL is checked BEFORE reopening, so recovery cannot heal proof.
    let recovered = Arc::new(DeviceHandler::new(
        config_for_reopen,
        Authority::open(&authority_path)?,
        root.path().join("unused-git-validator"),
        Arc::new(|| Some(NOW)),
    )?);
    let reopened_serving = tokio::spawn(device_session.serve(recovered.clone()));
    let retry = if sender_mode {
        sender::exact_authority(
            &router,
            sender_policy.as_ref().ok_or("sender policy")?,
            &wal,
            &authority_path,
            &trace,
            &expected["requests"]["cancel"],
        )
        .await?;
        router
            .service()
            .send_client(client_peer(), expected["requests"]["cancel"].clone())
            .await?
    } else {
        unary(&connection, expected["requests"]["cancel"].clone()).await?
    };
    if retry != reply || std::fs::read(&wal)? != original {
        return Err("receiver reopen lost original cancellation receipt or changed WAL".into());
    }
    if reopened_serving.is_finished() {
        return Err("reopened receiver ended unexpectedly".into());
    }
    reopened_serving.abort();
    match reopened_serving.await {
        Err(e) if e.is_cancelled() => {}
        other => return Err(format!("reopened receiver retirement: {other:?}").into()),
    }
    drop(recovered);
    oracle::verify(&std::fs::read(&wal)?, &expected)?;
    endpoint.close().await;
    router.close().await?;
    Ok(())
}

fn signed_patch(hub: &str, target: &str, expected: &Value) -> Result<(Vec<u8>, String), Error> {
    // Code bytes (incl. the qualified counter) were assembled by the Python generator.
    let mut files = BTreeMap::new();
    for (path, bytes) in expected["code_files"].as_object().ok_or("code_files")? {
        files.insert(path.clone(), bytes.as_str().ok_or("hex")?.to_owned());
    }
    let revision = code_tree_hash(&files)?;
    if revision != expected["code_revision"] {
        return Err("Rust and Python code tree hashes differ".into());
    }
    let changes: Vec<_> = files
        .iter()
        .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
        .collect();
    let generation = expected["generation"].as_u64().ok_or("generation")?;
    let mut value = json!({"revision":revision,"generation":generation,"files":changes,"signature":"00".repeat(64)});
    let parsed = Patch::from_value(value.clone())?;
    let hub_key = SecretKey::from_bytes(&[2; 32]);
    value["signature"] = json!(hex::encode(
        hub_key.sign(&parsed.preimage(hub, target)?).to_bytes()
    ));
    Ok((wire::encode(&value)?, revision))
}

async fn transfer(
    connection: &iroh::endpoint::Connection,
    request: Value,
    data: &[u8],
) -> Result<Value, Error> {
    let (mut send, mut recv) = connection.open_bi().await?;
    wire::write_frame(&mut send, &request).await?;
    let mut sent = 0usize;
    let id = request["correlation_id"].clone();
    loop {
        let frame =
            tokio::time::timeout(Duration::from_secs(10), wire::read_frame(&mut recv)).await??;
        if frame["type"] == "credit" {
            let allow = frame["bytes"].as_u64().ok_or("credit")? as usize;
            while sent < allow.min(data.len()) {
                let end = (sent + 32768).min(allow).min(data.len());
                wire::write_frame(
                    &mut send,
                    &json!({"type":"chunk","correlation_id":id,"offset":sent,"hex":hex::encode(&data[sent..end])}),
                )
                .await?;
                sent = end;
            }
            if sent == data.len() {
                wire::write_frame(&mut send, &json!({"type":"end","correlation_id":id})).await?;
                send.finish()?;
            }
            continue;
        }
        let eof = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
        if eof.is_some() {
            return Err("trailing patch bytes".into());
        }
        return Ok(frame);
    }
}

fn client_peer() -> coglet_hub::operator::PeerIdentity {
    coglet_hub::operator::PeerIdentity {
        uid: 1000,
        gid: None,
        pid: None,
    }
}

async fn unary(connection: &iroh::endpoint::Connection, request: Value) -> Result<Value, Error> {
    let (mut send, mut recv) = connection.open_bi().await?;
    wire::write_frame(&mut send, &request).await?;
    send.finish()?;
    let reply =
        tokio::time::timeout(Duration::from_secs(10), wire::read_frame(&mut recv)).await??;
    let eof = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
    if eof.is_some() {
        return Err("trailing unary bytes".into());
    }
    Ok(reply)
}
