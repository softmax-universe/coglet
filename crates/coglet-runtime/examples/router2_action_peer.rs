//! Language-neutral current-2.0 `hub.actions` logical-expiry frames through either real router
//! listener into the actual DeviceHandler, with the qualified coglet-counter guest executed by
//! native WAMR before and after the rejections (`hub.start`, `manage.pause`, `manage.step`).
//!
//! Expired actions (deadline 0 and 1 in the RECEIVING runtime epoch) must produce a terminal
//! `accepted=false` `deadline_exceeded` accept under grants and a delegation that stay valid;
//! the receiver's ORIGINAL WAL is parsed by the independent strict reader before the live-deadline
//! control, before the healing native step and after retirement. A live-deadline control, a
//! foreign actor and an actually grant-expired authority clock must not create action custody.
//! Frames reach the device through the raw router bridge: this is NOT Kernel sender policy, no
//! adapter admission is fabricated, and no synthetic Engine runs the guest.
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
#[allow(dead_code)]
#[path = "support/router2_native_oracle.rs"]
mod native_oracle;
#[allow(dead_code)]
#[path = "support/router2_action_oracle.rs"]
mod oracle;
#[path = "support/router2_positive_action.rs"]
mod positive;
use backend::Backend;
type Error = Box<dyn std::error::Error + Send + Sync>;
const NOW: u64 = 1_800_000_000;
const CASES: &[&str] = &["action-expired-current"];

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
fn expectation(wasm: &std::path::Path) -> Result<Value, Error> {
    let out = std::process::Command::new("python3")
        .arg("crates/coglet-runtime/tools/generate_router2_action_cases.py")
        .args(["--expected", "--wasm"])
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
    if matches!(
        case.as_str(),
        "sender-action-semantic-relay" | "sender-action-ticketed-semantic-relay"
    ) {
        return positive::run(&case).await;
    }
    if !CASES.contains(&case.as_str()) {
        return Err("unsupported native fixture".into());
    }
    let fixture: Value =
        serde_json::from_slice(&std::fs::read(format!("conformance/hub2/{case}.json"))?)?;
    let steps = fixture["steps"].as_array().ok_or("missing steps")?;
    let wasm_path = counter_wasm_path()?;
    let wasm = std::fs::read(&wasm_path)?;
    let mut expected = expectation(&wasm_path)?;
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
    // Router-wall seconds the device authority samples; only the final grant-expiry probes move it.
    let authority_clock = Arc::new(AtomicU64::new(NOW));
    if expected["router_wall_seconds"] != NOW {
        return Err("router wall seconds drifted from the generated expectation".into());
    }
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
    for checkpoint in expected["checkpoints"]
        .as_object_mut()
        .ok_or("checkpoints")?
        .values_mut()
    {
        checkpoint["delegation"] = delegation.clone();
    }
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
        {
            let clock = authority_clock.clone();
            Arc::new(move || Some(clock.load(Ordering::SeqCst)))
        },
    )?);
    let device_session = Session::new(
        endpoint.connect(router.addr(), ALPN).await?,
        device,
        Role::Device,
    )?;
    let observed = Arc::new(handler_trace::Observed {
        inner: handler.clone(),
        trace: root.trace.clone(),
    });
    let serving = tokio::spawn(device_session.clone().serve(observed));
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
    let wal = root
        .path()
        .join("wal")
        .join(digest(target.as_bytes()))
        .join("state.wal");
    eprintln!("COGLET_ROUTER_READY");
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let mut first_reply: BTreeMap<String, (Value, Value)> = BTreeMap::new();
    let mut sent_count: BTreeMap<String, u64> = BTreeMap::new();
    let action_frames = expected["action_frames"]
        .as_array()
        .ok_or("action frames")?
        .clone();
    let expiry_op = expected["grant_expiry"]["before"]
        .as_str()
        .ok_or("grant expiry op")?
        .to_owned();
    let expiry_seconds = expected["grant_expiry"]["authority_seconds"]
        .as_u64()
        .ok_or("grant expiry seconds")?;
    for step in steps {
        if step.get("send").is_some() {
            let frame = wire::read_frame(&mut input).await?;
            let method = frame["method"]
                .as_str()
                .ok_or("native fixture sends one request per op")?
                .to_owned();
            let id = frame["correlation_id"]
                .as_str()
                .ok_or("correlation id")?
                .to_owned();
            let nth = {
                let n = sent_count.entry(id.clone()).or_insert(0);
                *n += 1;
                *n
            };
            // The kind of every hub.actions send comes from the generated schedule analysis.
            let kind: Option<String> = if method == "hub.actions" {
                let item = action_frames
                    .iter()
                    .find(|f| f["op"] == id && f["nth"] == nth)
                    .ok_or("unclassified hub.actions send")?;
                Some(item["kind"].as_str().ok_or("kind")?.to_owned())
            } else {
                None
            };
            // The live original WAL must already equal the whole independent expectation here.
            if let Some(checkpoint) = expected["checkpoints"].get(format!("{id}#{nth}")).cloned() {
                let live = wal.clone();
                tokio::task::spawn_blocking(move || oracle::verify_live(&live, &checkpoint))
                    .await?
                    .map_err(|e| format!("live WAL before {method} {id}#{nth}: {e}"))?;
            }
            if id == expiry_op && nth == 1 {
                // Real grant expiry: only now does the authority clock pass the unchanged grants.
                authority_clock.store(expiry_seconds, Ordering::SeqCst);
            }
            let before = std::fs::read(&wal)?;
            let (mut send, mut recv) = connection.open_bi().await?;
            wire::write_frame(&mut send, &frame).await?;
            send.finish()?;
            let received =
                tokio::time::timeout(Duration::from_secs(8), wire::read_frame(&mut recv)).await;
            let reply = match received {
                Ok(Ok(reply)) => reply,
                other => {
                    let error = format!("receiver frame failed for {method} {id}#{nth}: {other:?}");
                    // Capture original bytes BEFORE serving retirement or any recovery.
                    if let Err(capture) = root.capture(&wal, &frame, &error) {
                        eprintln!(
                            "failure snapshot error (original root still retained): {capture}"
                        );
                    }
                    serving.abort();
                    let retirement = serving.await;
                    eprintln!("receiver retirement after failure: {retirement:?}");
                    let drained = root.trace.drain().await;
                    eprintln!(
                        "observed callback futures drained={drained}; native worker retirement NOT established"
                    );
                    return Err(error.into());
                }
            };
            match &kind {
                Some(kind) => {
                    let prior = first_reply.get(&id).map(|(_, original)| original);
                    oracle::check_reply(kind, &frame, &reply, prior)?;
                }
                None => native_oracle::check_error(&reply)?,
            }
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
                return Err(format!("non-terminal frame on unary op: {reply}").into());
            }
            let eof = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
            if eof.is_some() {
                return Err("unexpected trailing receiver bytes".into());
            }
            let after = std::fs::read(&wal)?;
            // A rejected request or a pure read may not append to the original WAL; a first
            // expired action must have durably retained its rejection before the reply.
            let read_only = matches!(method.as_str(), "hub.status" | "manage.read");
            if (reply["type"] == "error" || read_only) && after != before {
                return Err(format!("{method} {} changed the original WAL", reply["type"]).into());
            }
            if kind.as_deref() == Some("expired") && after == before {
                return Err("expired action rejection was not durably retained".into());
            }
            // Exact original-ID retries must return the original frame byte for byte.
            if kind.as_deref() != Some("conflict") {
                match first_reply.get(&id) {
                    Some((request, original)) => {
                        if after != before {
                            return Err("exact retry appended to original WAL".into());
                        }
                        if request != &frame || original != &reply {
                            return Err("original-ID retry did not reuse the original reply".into());
                        }
                    }
                    None => {
                        first_reply.insert(id, (frame, reply.clone()));
                    }
                }
            }
            wire::write_frame(&mut output, &reply).await?;
            output.flush().await?;
        } else if step.get("match").is_none() {
            return Err("unsupported native schedule step".into());
        }
    }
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
    let verify_wal = wal.clone();
    tokio::task::spawn_blocking(move || oracle::verify(&verify_wal, &expected)).await??;
    endpoint.close().await;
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
