//! Language-neutral current-2.0 native lifecycle frames through either real router
//! listener into the actual DeviceHandler with the qualified coglet-counter guest
//! running in the native WAMR engine (`hub.start`, `manage.pause`, `manage.step`).
//!
//! The signed root patch and `hub.install` are trusted-local setup frames written on
//! the encrypted router connection, exactly like the other router2 peers. The harness
//! frames reach the device through a raw bridge: this is NOT Kernel sender policy and
//! no synthetic Engine runs the guest. Expected durable state comes from the neutral
//! Python generator over the same counter bytes; the retired ORIGINAL WAL is parsed
//! by an independent strict reader after the last reply.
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
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::io::AsyncWriteExt;
#[path = "../../coglet-mock/examples/support/router2_backend.rs"]
pub mod backend;
#[path = "support/router2_handler_trace.rs"]
mod handler_trace;
#[path = "support/router2_observation_isolation.rs"]
mod observation_isolation;
#[path = "support/router2_observation_oracle.rs"]
mod observation_oracle;
#[allow(dead_code)]
#[path = "support/router2_native_oracle.rs"]
mod oracle;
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
    "sender-native-observe-read-tail",
    "sender-native-pause-step-receipt",
    "native-pause-single-step",
    "native-single-step-requires-pause",
    "native-lifecycle-start-stop",
    "native-alias-pause-step-canonical-retry",
];

fn counter_wasm_path() -> Result<std::path::PathBuf, Error> {
    if let Ok(path) = std::env::var("COGLET_COUNTER_WASM") {
        return Ok(path.into());
    }
    for path in [
        "target/guests/wasm32-wasip1/release/coglet_counter.wasm",
        "coglets/counter/target/wasm32-wasip1/release/coglet_counter.wasm",
    ] {
        if std::path::Path::new(path).is_file() {
            return Ok(path.into());
        }
    }
    Err("qualified coglet-counter wasm missing; set COGLET_COUNTER_WASM or run sdk/guest-rust/build-guests.sh".into())
}

/// Independent Python expectation for this case over the exact counter bytes.
fn expectation(case: &str, wasm: &std::path::Path) -> Result<Value, Error> {
    let out = std::process::Command::new("python3")
        .arg("crates/coglet-runtime/tools/generate_router2_native_cases.py")
        .args(["--expected", case, "--wasm"])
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
    let sender_mode = case == "sender-native-pause-step-receipt";
    if !CASES.contains(&case.as_str()) {
        return Err("unsupported native fixture".into());
    }
    let fixture: Value =
        serde_json::from_slice(&std::fs::read(format!("conformance/hub2/{case}.json"))?)?;
    let steps = fixture["steps"].as_array().ok_or("missing steps")?;
    let wasm_path = counter_wasm_path()?;
    let wasm = std::fs::read(&wasm_path)?;
    let mut expected = expectation(&case, &wasm_path)?;
    if expected["wasm_sha256"] != hex::encode(Sha256::digest(&wasm)) {
        return Err("expectation was not derived from the exact counter bytes".into());
    }
    let methods: Vec<&str> = expected["lifecycle_methods"]
        .as_array()
        .ok_or("lifecycle methods")?
        .iter()
        .map(|m| m.as_str().ok_or("method"))
        .collect::<Result<_, _>>()?;
    let mut root = handler_trace::Custody::new()?;
    root.phase("native:router-setup", &json!(case))?;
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
    let handler = Arc::new(DeviceHandler::new(
        config,
        Authority::open(&authority_path)?,
        root.path().join("unused-git-validator"),
        Arc::new(|| Some(NOW)),
    )?);
    // Setup and alias-acceptance clocks are distinct from receiver authority time.
    let session_time = Arc::new(AtomicU64::new(NOW));
    let read_time = session_time.clone();
    let device_session = Session::with_clock(
        endpoint.connect(router.addr(), ALPN).await?,
        device,
        Role::Device,
        Arc::new(move || Some(read_time.load(Ordering::Acquire))),
    )?;
    let observation_requests = observation_oracle::Requests::default();
    let mut serving = tokio::spawn(device_session.clone().serve(Arc::new(
        observation_oracle::Observed {
            inner: handler_trace::Observed {
                inner: handler.clone(),
                trace: root.trace.clone(),
            },
            requests: observation_requests.clone(),
        },
    )));
    root.phase("native:enrollment", &json!(case))?;
    let enrolled = device_session.request(json!({"method":"hub.enroll","target":null,"timeout_ms":2000,"correlation_id":"ff".repeat(16),"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await?;
    if enrolled["result"]["selection"]["version"] != "2.0" {
        return Err("real router enrollment failed".into());
    }
    let connection = router
        .connection(device)
        .await
        .ok_or("router lost accepted connection")?;
    let (patch, revision) = signed_patch(&hub.to_string(), &target, &expected)?;
    let wal = root
        .path()
        .join("wal")
        .join(digest(target.as_bytes()))
        .join("state.wal");
    let patch_request = json!({"correlation_id":"01".repeat(16),"method":"manage.patch","target":target,"params":{"size":patch.len(),"sha256":hex::encode(Sha256::digest(&patch))},"context":{"actor":actor},"timeout_ms":10000});
    let staged = root
        .observe_serving(
            &wal,
            "native:patch",
            &patch_request,
            &mut serving,
            transfer(&connection, patch_request.clone(), &patch),
        )
        .await?;
    if staged["result"]["state"] != "applied" {
        return Err(format!("trusted-local patch staging failed: {staged}").into());
    }
    let install_request = json!({"correlation_id":"02".repeat(16),"method":"hub.install","target":target,"params":{"initial":revision,"delegation":delegation},"context":{"actor":actor},"timeout_ms":10000});
    let installed = root
        .observe_serving(
            &wal,
            "native:install",
            &install_request,
            &mut serving,
            unary(&connection, install_request.clone()),
        )
        .await?;
    if installed["result"]["state"] != "applied" {
        return Err(format!("trusted-local install failed: {installed}").into());
    }

    if case == "native-alias-pause-step-canonical-retry" {
        // Independently pinned normative cutoff, not the producer constant.
        session_time.store(1_803_513_599, Ordering::Release);
    }
    let sender_policy = if sender_mode {
        use coglet_hub::operator::service::{SenderMapping, SenderPolicy};
        let policy = SenderPolicy {
            uid: 1000,
            mappings: vec![SenderMapping {
                actor: actor.clone(),
                ticket: None,
                device: device.to_string(),
                target: target.clone(),
                methods: vec![
                    "manage.pause".into(),
                    "manage.step".into(),
                    "hub.receipt".into(),
                ],
                write_paths: vec![],
                inbox_senders: vec![],
                max_expires_unix_s: NOW + 1000,
            }],
        };
        router.service().configure_sender(policy.clone()).await?;
        Some(policy)
    } else {
        None
    };
    let observation = if case == "sender-native-observe-read-tail" {
        use coglet_hub::operator::service::{ObservationMapping, ObservationPolicy, Service};
        let service = Service::unprovisioned(router.kernel().clone()).with_observation(
            1000,
            ObservationPolicy {
                uid: 1000,
                actor: actor.clone(),
                quota_bytes: 16 * 1024 * 1024,
                max_workers: 2,
                mappings: vec![ObservationMapping {
                    device: device.to_string(),
                    target: target.clone(),
                    read_paths: vec!["/data/count".into()],
                    tail: true,
                    max_expires_unix_s: NOW + 1000,
                }],
            },
        )?;
        service.attach(
            router
                .session(device)
                .await
                .ok_or("missing enrolled observation Session")?,
        )?;
        service.provision_observation().await?;
        Some(service)
    } else {
        None
    };
    eprintln!("COGLET_ROUTER_READY");
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let mut first_reply: BTreeMap<String, (Value, Value)> = BTreeMap::new();
    let mut observation_isolation_checked = false;
    for (index, step) in steps.iter().enumerate() {
        if let Some(neutral_request) = step.get("send") {
            let frame = wire::read_frame(&mut input).await?;
            if neutral_request["version"] == "local-2" {
                if &frame != neutral_request {
                    return Err("bridge changed neutral local-2 request".into());
                }
                use coglet_hub::operator::{Request, server::Handler};
                if !observation_isolation_checked {
                    observation_isolation::verify(&router, steps, &wal, &root.trace, &actor)
                        .await?;
                    observation_isolation_checked = true;
                }
                let before = std::fs::read(&wal)?;
                let callbacks = root.trace.snapshot();
                let request_count = observation_requests.snapshot().len();
                let service = observation
                    .as_ref()
                    .ok_or("local-2 without observation setup")?;
                let reply = service
                    .admit(
                        coglet_hub::operator::PeerIdentity {
                            uid: 1000,
                            gid: None,
                            pid: None,
                        },
                        Request::parse(&serde_json::to_vec(&frame)?)?,
                    )
                    .await?
                    .response(tokio::time::Instant::now() + Duration::from_secs(8))
                    .await?;
                if std::fs::read(&wal)? != before {
                    return Err("observation changed original WAL".into());
                }
                let neutral_match = steps
                    .get(index + 1)
                    .and_then(|step| step.get("match"))
                    .ok_or("missing neutral observation match")?;
                if neutral_match["receipt.state"] == "applied" {
                    observation_oracle::verify(
                        &router.state_path().join("kernel.db"),
                        &frame,
                        &reply,
                        neutral_match,
                        &observation_requests.snapshot()[request_count..],
                        &actor,
                        &expected,
                    )?;
                } else if root.trace.snapshot() != callbacks {
                    return Err("local observation denial invoked receiver".into());
                }
                wire::write_frame(&mut output, &reply).await?;
                output.flush().await?;
                continue;
            }
            let method = frame["method"]
                .as_str()
                .ok_or("native fixture sends one request per op")?
                .to_owned();
            let id = frame["correlation_id"]
                .as_str()
                .ok_or("correlation id")?
                .to_owned();
            let before = std::fs::read(&wal)?;
            let reply = root
                .observe_serving(
                    &wal,
                    "native:neutral-request",
                    &frame,
                    &mut serving,
                    async {
                        if sender_mode
                            && matches!(
                                method.as_str(),
                                "manage.pause" | "manage.step" | "hub.receipt"
                            )
                        {
                            sender::exact_authority(
                                &router,
                                sender_policy.as_ref().ok_or("sender policy")?,
                                &wal,
                                &authority_path,
                                &root.trace,
                                &frame,
                            )
                            .await?;
                            return Ok(router
                                .service()
                                .send_client(
                                    coglet_hub::operator::PeerIdentity {
                                        uid: 1000,
                                        gid: None,
                                        pid: None,
                                    },
                                    frame.clone(),
                                )
                                .await?);
                        }
                        let (mut send, mut recv) = connection.open_bi().await?;
                        wire::write_frame(&mut send, &frame).await?;
                        send.finish()?;
                        let reply = tokio::time::timeout(
                            Duration::from_secs(8),
                            wire::read_frame(&mut recv),
                        )
                        .await??;
                        let eof = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0]))
                            .await??;
                        if eof.is_some() {
                            return Err("unexpected trailing receiver bytes".into());
                        }
                        Ok(reply)
                    },
                )
                .await?;
            oracle::check_error(&reply)?;
            if let Some(metadata) = expected["reads"].get(&id) {
                for field in ["step", "snapshot_hash"] {
                    if reply["result"][field] != metadata[field] {
                        return Err(format!(
                            "read {id} {field} differs: {} expected {}",
                            reply["result"][field], metadata[field]
                        )
                        .into());
                    }
                }
            }
            if !matches!(reply["type"].as_str(), Some("reply" | "error")) {
                return Err(format!("non-terminal frame on unary native op: {reply}").into());
            }

            // A rejected request or a pure read may not append to the original WAL.
            let read_only = matches!(
                method.as_str(),
                "hub.status" | "manage.read" | "hub.receipt"
            );
            if (reply["type"] == "error" || read_only) && std::fs::read(&wal)? != before {
                return Err(format!("{method} {} changed the original WAL", reply["type"]).into());
            }
            // Exact original-ID retries must return the original frame byte for byte.
            match first_reply.get(&id) {
                Some((request, original)) => {
                    if std::fs::read(&wal)? != before {
                        return Err("exact retry appended to original WAL".into());
                    }
                    let canonical = |request: &Value| {
                        let mut request = request.clone();
                        request["method"] = match request["method"].as_str() {
                            Some("debug.pause") => json!("manage.pause"),
                            Some("debug.step") => json!("manage.step"),
                            _ => request["method"].clone(),
                        };
                        request
                    };
                    if canonical(request) != canonical(&frame) || original != &reply {
                        return Err("original-ID retry did not reuse the original receipt".into());
                    }
                }
                None => {
                    first_reply.insert(id, (frame, reply.clone()));
                }
            }
            wire::write_frame(&mut output, &reply).await?;
            output.flush().await?;
        } else if step.get("match").is_none() {
            return Err("unsupported native schedule step".into());
        }
    }
    if sender_mode {
        let requests: Vec<Value> = steps
            .iter()
            .filter_map(|s| {
                s.get("send")
                    .filter(|r| {
                        matches!(r["method"].as_str(), Some("manage.pause" | "manage.step"))
                    })
                    .cloned()
            })
            .collect();
        sender_oracle::verify(&router.state_path().join("kernel.db"), &requests)?;
    }
    if serving.is_finished() {
        return Err(format!(
            "native receiver ended before intentional retirement: {:?}",
            serving.await
        )
        .into());
    }
    root.phase("native:abort-handler", &json!(case))?;
    serving.abort();
    match serving.await {
        Err(e) if e.is_cancelled() => {}
        other => return Err(format!("unexpected native receiver retirement: {other:?}").into()),
    }
    root.phase("native:drain-callbacks", &json!(case))?;
    if !root.trace.drain().await {
        return Err(
            "native callback futures did not drain; worker retirement not established".into(),
        );
    }
    root.phase("native:drop-handler", &json!(case))?;
    drop(handler);
    root.phase("native:durable-oracle", &json!(case))?;
    let verify_wal = wal.clone();
    tokio::task::spawn_blocking(move || oracle::verify(&verify_wal, &expected)).await??;
    root.phase("native:close-device-endpoint", &json!(case))?;
    endpoint.close().await;
    root.phase("native:close-router", &json!(case))?;
    router.close().await?;
    root.success();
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
