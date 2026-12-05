//! Native missing-capability admission proof. Trusted-local raw router transport,
//! not sender-policy qualification. Each independent phase stages an actual signed
//! patch and installs under capable policy; denial withdraws only the catalog after
//! retiring the stopped handler. The original WAL and SQL are checked before the
//! denied reply is exposed to the language-neutral harness. A separate pending
//! original-acceptance case withdraws only the required operation grant, retaining
//! the full catalog; its capable native control executes before the denial.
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
#[path = "support/router2_handler_trace.rs"]
mod handler_trace;
#[allow(dead_code)]
#[path = "support/router2_caps_oracle.rs"]
mod oracle;
use backend::Backend;
type Error = Box<dyn std::error::Error + Send + Sync>;
const NOW: u64 = 1_800_000_000;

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
        .arg("crates/coglet-runtime/tools/generate_router2_caps_cases.py")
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

/// Withhold one actual required grant, not catalog availability, lifecycle
/// methods, target ownership or unrelated resources.
fn withdraw_required_grant(grants: &mut Value, required: &Value) -> Result<(), Error> {
    if !required.is_string() {
        return Err("required operation is not a name".into());
    }
    let operations = grants["operations"]
        .as_array_mut()
        .ok_or("operation grants")?;
    if !operations.contains(required) {
        return Err("required operation was not granted before withdrawal".into());
    }
    operations.retain(|name| name != required);
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let case = std::env::var("COGLET_CONFORMANCE_CASE")?;
    let grant_denial = case == "native-start-missing-required-grant";
    let directory = match case.as_str() {
        "native-start-missing-capability" => "conformance/hub2",
        "native-start-missing-required-grant" => "crates/coglet-mock/pending-router2/hub2",
        _ => return Err("unsupported caps fixture".into()),
    };
    let fixture: Value =
        serde_json::from_slice(&std::fs::read(format!("{directory}/{case}.json"))?)?;
    let steps = fixture["steps"].as_array().ok_or("missing steps")?;
    // The pending grant case runs the native positive first so a failing denial
    // assertion cannot mask whether the unchanged executable can actually start.
    let boundary = if grant_denial { "40" } else { "50" };
    let split = steps
        .iter()
        .position(|step| step["send"]["correlation_id"] == boundary.repeat(16))
        .ok_or("control boundary")?;
    if grant_denial {
        run_phase("capable", &steps[..split], true, false).await?;
        run_phase("denied", &steps[split..], false, true).await?;
    } else {
        run_phase("denied", &steps[..split], true, false).await?;
        run_phase("capable", &steps[split..], false, false).await?;
    }
    Ok(())
}

async fn run_phase(
    case: &str,
    steps: &[Value],
    ready: bool,
    grant_denial: bool,
) -> Result<(), Error> {
    let mut root = handler_trace::Custody::new()?;
    root.phase(&format!("{case}:expectation"), &json!(case))?;
    let wasm_path = counter_wasm_path()?;
    let wasm = std::fs::read(&wasm_path)?;
    let mut expected = expectation(case, &wasm_path)?;
    if expected["wasm_sha256"] != hex::encode(Sha256::digest(&wasm)) {
        return Err("expectation was not derived from the exact counter bytes".into());
    }
    let methods: Vec<&str> = expected["lifecycle_methods"]
        .as_array()
        .ok_or("lifecycle methods")?
        .iter()
        .map(|m| m.as_str().ok_or("method"))
        .collect::<Result<_, _>>()?;
    root.phase(&format!("{case}:router-setup"), &json!(case))?;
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
        catalog: expected["catalog"].clone(),
        grants: json!({"coglet":target,"operations":[expected["required_capability"]],"resources":[]}),
        kill_switch: Some(root.path().join("kill.json")),
        targets: BTreeMap::from([(target.clone(), pin)]),
        adapter: None,
        profile: None,
    };
    drop(authority);
    let mut handler = Arc::new(DeviceHandler::new(
        config.clone(),
        Authority::open(&authority_path)?,
        root.path().join("unused-validator"),
        Arc::new(|| Some(NOW)),
    )?);
    let device_session = Session::new(
        endpoint.connect(router.addr(), ALPN).await?,
        device,
        Role::Device,
    )?;
    let mut serving = tokio::spawn(device_session.clone().serve(Arc::new(
        handler_trace::Observed {
            inner: handler.clone(),
            trace: root.trace.clone(),
        },
    )));
    root.phase(&format!("{case}:enrollment"), &json!(case))?;
    let enrolled = device_session.request(json!({"method":"hub.enroll","target":null,"timeout_ms":2000,"correlation_id":"ff".repeat(16),"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await?;
    if enrolled["result"]["selection"]["version"] != "2.0" {
        return Err("real router enrollment failed".into());
    }
    let connection = router
        .connection(device)
        .await
        .ok_or("router lost accepted connection")?;
    let (patch, revision) = signed_patch(&hub.to_string(), &target, &expected)?;
    expected["signed_patch"] = wire::decode(&patch)?;
    let wal = root
        .path()
        .join("wal")
        .join(digest(target.as_bytes()))
        .join("state.wal");
    let patch_request = json!({"correlation_id":"01".repeat(16),"method":"manage.patch","target":target,"params":{"size":patch.len(),"sha256":hex::encode(Sha256::digest(&patch))},"context":{"actor":actor},"timeout_ms":10000});
    let staged = root
        .observe_serving(
            &wal,
            &format!("{case}:patch"),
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
            &format!("{case}:install"),
            &install_request,
            &mut serving,
            unary(&connection, install_request.clone()),
        )
        .await?;
    if installed["result"]["state"] != "applied" {
        return Err(format!("trusted-local install failed: {installed}").into());
    }

    let baseline = if case == "denied" {
        Some(oracle::Baseline::capture(&authority_path, &wal, &expected)?)
    } else {
        None
    };
    // Keep manifest, signed patch, original install identity, lifecycle grants
    // and delegation intact. Withdraw one local admission prerequisite only AFTER
    // install: either catalog availability (historical supplemental case), or the
    // required operation grant with the entire catalog retained (original case).
    // Reopening stopped state must not run a guest or manufacture a start receipt.
    if case == "denied" {
        root.phase("denied:abort-staging-handler", &json!(case))?;
        serving.abort();
        match serving.await {
            Err(e) if e.is_cancelled() => {}
            other => return Err(format!("staging receiver retirement: {other:?}").into()),
        }
        root.phase("denied:drain-staging-callbacks", &json!(case))?;
        if !root.trace.drain().await {
            return Err(
                "staging callback futures did not drain; worker retirement not established".into(),
            );
        }
        root.phase("denied:drop-staging-handler", &json!(case))?;
        drop(handler);
        let mut missing = config;
        if grant_denial {
            withdraw_required_grant(&mut missing.grants, &expected["required_capability"])?;
        } else {
            missing.catalog = json!([]);
        }
        root.phase(
            "denied:current-policy",
            &json!({"catalog":missing.catalog,"grants":missing.grants,
                "required_capability":expected["required_capability"],
                "required_grant_withdrawn":grant_denial}),
        )?;
        root.phase("denied:open-missing-capability-handler", &json!(case))?;
        handler = Arc::new(DeviceHandler::new(
            missing,
            Authority::open(&authority_path)?,
            root.path().join("unused-validator"),
            Arc::new(|| Some(NOW)),
        )?);
        root.phase("denied:recover-stopped", &json!(case))?;
        handler.recover_running().await?; // stopped remains stopped: no resume admission
        serving = tokio::spawn(
            device_session
                .clone()
                .serve(Arc::new(handler_trace::Observed {
                    inner: handler.clone(),
                    trace: root.trace.clone(),
                })),
        );
    }
    if let Some(baseline) = &baseline {
        baseline.verify(&authority_path, &wal, &expected)?;
    }
    if ready {
        eprintln!("COGLET_ROUTER_READY");
    }
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let mut first_reply: BTreeMap<String, (Value, Value)> = BTreeMap::new();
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
            let before = std::fs::read(&wal)?;
            let reply = root
                .observe_serving(
                    &wal,
                    &format!("{case}:neutral-request"),
                    &frame,
                    &mut serving,
                    async {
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
            if case == "denied" {
                // Immediately after the actual refusal, before the next request:
                // exact original bytes + strict WAL + all original SQL tables.
                baseline
                    .as_ref()
                    .ok_or("missing refusal baseline")?
                    .verify(&authority_path, &wal, &expected)?;
                let wanted = if method == "hub.start" && grant_denial {
                    // Forward the real canonical reply after the original-state
                    // oracle; the neutral fixture must show the actual mismatch,
                    // not an adapter-generated EOF or normalized error.
                    None
                } else if method == "hub.start" {
                    Some("unavailable")
                } else if matches!(method.as_str(), "manage.read" | "hub.receipt") {
                    Some("not_found")
                } else {
                    None
                };
                if let Some(code) = wanted
                    && (reply["type"] != "error" || reply["error"]["code"] != code)
                {
                    return Err(format!("capability refusal/control mismatch: {reply}").into());
                }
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
                return Err(format!("non-terminal frame on unary native op: {reply}").into());
            }

            // A rejected request or a pure read may not append to the original WAL.
            let read_only = matches!(method.as_str(), "hub.status" | "manage.read");
            if (reply["type"] == "error" || read_only) && std::fs::read(&wal)? != before {
                return Err(format!("{method} {} changed the original WAL", reply["type"]).into());
            }
            // Exact original-ID retries must return the original frame byte for byte.
            match first_reply.get(&id) {
                Some((request, original)) => {
                    if std::fs::read(&wal)? != before {
                        return Err("exact retry appended to original WAL".into());
                    }
                    if request != &frame || original != &reply {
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
    if serving.is_finished() {
        return Err(format!(
            "native receiver ended before intentional retirement: {:?}",
            serving.await
        )
        .into());
    }
    root.phase(&format!("{case}:abort-handler"), &json!(case))?;
    serving.abort();
    match serving.await {
        Err(e) if e.is_cancelled() => {}
        other => return Err(format!("unexpected native receiver retirement: {other:?}").into()),
    }
    root.phase(&format!("{case}:drain-callbacks"), &json!(case))?;
    if !root.trace.drain().await {
        return Err(
            "caps callback futures did not drain; worker retirement not established".into(),
        );
    }
    root.phase(&format!("{case}:drop-handler"), &json!(case))?;
    drop(handler);
    root.phase(&format!("{case}:durable-oracle"), &json!(case))?;
    if case == "denied" {
        baseline
            .as_ref()
            .ok_or("missing refusal baseline")?
            .verify(&authority_path, &wal, &expected)?;
    } else {
        oracle::verify_capable(&wal, &expected)?;
    }
    root.phase(&format!("{case}:close-device-endpoint"), &json!(case))?;
    endpoint.close().await;
    root.phase(&format!("{case}:close-router"), &json!(case))?;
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

#[cfg(test)]
mod grant_controls {
    use super::*;

    #[test]
    fn only_the_previously_granted_required_operation_is_withdrawn() {
        let mut grants = json!({"coglet":"original", "operations":["test.echo", "other.op"],
            "resources":["original.resource"]});
        withdraw_required_grant(&mut grants, &json!("test.echo")).unwrap();
        assert_eq!(
            grants,
            json!({"coglet":"original", "operations":["other.op"],
            "resources":["original.resource"]})
        );
        let unchanged = grants.clone();
        assert!(withdraw_required_grant(&mut grants, &json!("test.echo")).is_err());
        assert_eq!(grants, unchanged);
        assert!(withdraw_required_grant(&mut grants, &Value::Null).is_err());
        assert_eq!(grants, unchanged);
        let mut bad = json!({"operations":null});
        assert!(withdraw_required_grant(&mut bad, &json!("test.echo")).is_err());
    }
}
