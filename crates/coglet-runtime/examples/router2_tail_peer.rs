//! Language-neutral manage.tail_log frames through either real router listener
//! into DeviceHandler. Trusted-local install/append are not Git fetch or native
//! guest qualification. Staging install is a prerequisite, not git-push-activate.
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    manage_patch::{Patch, code_tree_hash},
    signing,
    transport::{ALPN, Role, Session},
    wire,
};
use coglet_runtime::{
    DeviceConfig, DeviceHandler, Engine, EngineReport, ManageLimits, StepHost, TargetPin, digest,
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::io::AsyncWriteExt;
#[path = "../../coglet-mock/examples/support/router2_backend.rs"]
pub mod backend;
#[path = "support/router2_tail_oracle.rs"]
mod oracle;
use backend::Backend;
type Error = Box<dyn std::error::Error + Send + Sync>;
const NOW: u64 = 1_800_000_000;
const CASES: &[&str] = &[
    "tail-identical-jsonl",
    "tail-partial-cursor",
    "tail-catch-up",
    "tail-above-highwater",
    "tail-foreign-actor",
    "tail-cumulative-credit",
    "tail-wal-reopen",
    "tail-scoped-allowed",
    "tail-ended-ticket",
    "tail-missing-ticket",
];
/// Cases that must leave the original WAL bytes untouched: reads only, no append and
/// no production reopen (which may repair or extend the log).
const READ_ONLY_CASES: &[&str] = &[
    "tail-scoped-allowed",
    "tail-ended-ticket",
    "tail-missing-ticket",
];
const WASM: &str = r#"(module (memory (export "memory") 1 2)
    (func (export "abi_alloc") (param i32) (result i32) i32.const 0)
    (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))"#;

struct LogScript(Vec<(String, Vec<u8>)>);
impl Engine for LogScript {
    fn execute(&mut self, _: &Value, host: &mut StepHost) -> Result<EngineReport, String> {
        for (path, bytes) in &self.0 {
            let mut file = host
                .files
                .files()
                .get(path)
                .map(|h| hex::decode(h).unwrap())
                .unwrap_or_default();
            file.extend_from_slice(bytes);
            host.guest_write(path, &file)?;
        }
        Ok(EngineReport {
            usage: json!({"compute":10,"memory_pages":1,"wall_time_us":20,"host_bytes":0}),
            failure: None,
        })
    }
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let case = std::env::var("COGLET_CONFORMANCE_CASE")?;
    if !CASES.contains(&case.as_str()) {
        return Err("unsupported tail fixture".into());
    }
    let fixture: Value =
        serde_json::from_slice(&std::fs::read(format!("conformance/hub2/{case}.json"))?)?;
    let steps = fixture["steps"].as_array().ok_or("missing steps")?;
    let expected: Value = serde_json::from_slice(&std::fs::read(
        "crates/coglet-runtime/examples/support/router2-tail-expected.json",
    )?)?;
    let initial = hex::decode(expected["bytes_hex"].as_str().ok_or("bytes")?)?;
    let suffix = hex::decode(expected["suffix_hex"].as_str().ok_or("suffix")?)?;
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
    let tickets = &expected["tickets"];
    let ticket_of = |name: &str| -> Result<String, Error> {
        Ok(tickets[name]
            .as_str()
            .ok_or("Python-generated ticket missing")?
            .to_owned())
    };
    let (ticket_allowed, ticket_other, ticket_ended) = (
        ticket_of("allowed")?,
        ticket_of("other_actor")?,
        ticket_of("ended")?,
    );
    let methods = [
        "manage.patch",
        "manage.tail_log",
        "hub.receipt",
        "hub.status",
        "hub.install",
    ];
    let grants: Vec<_> = methods
        .iter()
        .map(|m| Grant {
            method: (*m).into(),
            target: Some(target.clone()),
            expires: NOW + 1000,
            generation: 7,
        })
        .collect();
    let statement = json!({"purpose":"delegation","hub":hub.to_string(),"device":device.to_string(),"coglet":target,"generation":9,"expires":NOW+1000,"methods":methods});
    let signature = hex::encode(
        key.sign(&signing::preimage("delegation", &statement)?)
            .to_bytes(),
    );
    let delegation =
        json!({"statement":statement,"signer":key.public().to_string(),"signature":signature});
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
            grant_generation: 7,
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
    for grant in &grants {
        authority.provision_scope(
            hub,
            &Scope {
                actor: actor.clone(),
                ticket: None,
            },
            grant,
        )?;
    }
    // Original scope/ticket authorities, all for manage.tail_log only. The coglet
    // actor deliberately has NO ticketless scope.
    let tail_grant = grants
        .iter()
        .find(|g| g.method == "manage.tail_log")
        .ok_or("tail grant")?
        .clone();
    let scope = |actor: &str, ticket: Option<&str>| Scope {
        actor: actor.into(),
        ticket: ticket.map(str::to_owned),
    };
    let probe = |scope: &Scope| authority.authorize_scope(hub, scope, &tail_grant, Some(NOW));
    authority.provision_scope(hub, &scope(&target, Some(&ticket_allowed)), &tail_grant)?;
    authority.provision_scope(hub, &scope(&actor, Some(&ticket_other)), &tail_grant)?;
    authority.provision_scope(hub, &scope(&target, Some(&ticket_ended)), &tail_grant)?;
    // Independent setup controls before any wire request: every scope that the
    // cases rely on is positively granted, and each denial has a distinct cause.
    if probe(&scope(&target, Some(&ticket_ended))).is_err() {
        return Err("ended-ticket control: ticket was never granted".into());
    }
    authority.end_ticket(&scope(&target, Some(&ticket_ended)))?;
    for (label, want_ok, wanted) in [
        ("hub actor, no ticket", true, scope(&actor, None)),
        (
            "coglet actor + allowed ticket",
            true,
            scope(&target, Some(&ticket_allowed)),
        ),
        (
            "hub actor + its own ticket",
            true,
            scope(&actor, Some(&ticket_other)),
        ),
        (
            "coglet actor borrowing hub ticket",
            false,
            scope(&target, Some(&ticket_other)),
        ),
        (
            "hub actor borrowing coglet ticket",
            false,
            scope(&actor, Some(&ticket_allowed)),
        ),
        ("ended ticket", false, scope(&target, Some(&ticket_ended))),
        ("coglet actor, missing ticket", false, scope(&target, None)),
        (
            "foreign actor",
            false,
            scope(
                &format!("hub:{}", SecretKey::from_bytes(&[4; 32]).public()),
                None,
            ),
        ),
    ] {
        if probe(&wanted).is_ok() != want_ok {
            return Err(format!("authority control failed for {label}").into());
        }
    }
    authority.accept_delegation(hub, device, &target, &delegation, || Some(NOW))?;
    let config = DeviceConfig {
        hub,
        device,
        wal_root: root.path().join("wal"),
        quarantine: root.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":target,"operations":[],"resources":[]}),
        kill_switch: None,
        targets: BTreeMap::from([(
            target.clone(),
            TargetPin {
                grant_generation: 7,
                delegation_generation: 9,
                native_schedule: None,
                manage: ManageLimits {
                    read_paths: vec!["/logs/".into()],
                    ..Default::default()
                },
                trace_archive: None,
                contract_profile: Default::default(),
                trusted_extension_catalog: None,
                trusted_extension_catalogs: None,
                gateway_origin: None,
            },
        )]),
        adapter: None,
        profile: None,
    };
    drop(authority);
    let mut handler = Arc::new(DeviceHandler::new(
        config.clone(),
        Authority::open(&authority_path)?,
        root.path().join("unused-git-validator"),
        Arc::new(|| Some(NOW)),
    )?);
    let device_session = Session::new(
        endpoint.connect(router.addr(), ALPN).await?,
        device,
        Role::Device,
    )?;
    let mut serving = tokio::spawn(device_session.clone().serve(handler.clone()));
    let enrolled = device_session.request(json!({"method":"hub.enroll","target":null,"timeout_ms":2000,"correlation_id":"ff".repeat(16),"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await?;
    if enrolled["result"]["selection"]["version"] != "2.0" {
        return Err("real router enrollment failed".into());
    }
    let connection = router
        .connection(device)
        .await
        .ok_or("router lost accepted connection")?;
    let (patch, revision) = signed_patch(&hub.to_string(), &target)?;
    let applied = transfer(
        &connection,
        json!({"correlation_id":"01".repeat(16),"method":"manage.patch","target":target,"params":{"size":patch.len(),"sha256":hex::encode(Sha256::digest(&patch))},"context":{"actor":actor},"timeout_ms":10000}),
        &patch,
    )
    .await?;
    if applied["result"]["state"] != "applied" {
        return Err(format!("trusted-local staging failed: {applied}").into());
    }
    let installed = unary(
        &connection,
        json!({"correlation_id":"02".repeat(16),"method":"hub.install","target":target,"params":{"initial":revision,"delegation":delegation},"context":{"actor":actor},"timeout_ms":10000}),
    )
    .await?;
    if installed["result"]["state"] != "applied" {
        return Err(format!("trusted-local install failed: {installed}").into());
    }
    let setup = handler
        .share_service(&target)
        .ok_or("installed service missing")?
        .lock()
        .map_err(|_| "poisoned")?
        .managed_setup()
        .clone();
    append(&handler, &target, &setup, initial_ops())?;
    let wal = root
        .path()
        .join("wal")
        .join(digest(target.as_bytes()))
        .join("state.wal");
    // Original bytes before any fixture request; observation only, no reopen.
    let wal_before = std::fs::read(&wal)?;
    eprintln!("COGLET_ROUTER_READY");
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let mut active: Option<(iroh::endpoint::SendStream, iroh::endpoint::RecvStream)> = None;
    let mut completed = 0usize;
    let mut pending_request = None;
    for (index, step) in steps.iter().enumerate() {
        if step.get("send").is_some() {
            let frame = wire::read_frame(&mut input).await?;
            if frame.get("method").is_some() {
                if active.is_some() {
                    return Err("fixture opened overlapping operation".into());
                }
                let (send, recv) = connection.open_bi().await?;
                active = Some((send, recv));
            }
            let (send, _) = active.as_mut().ok_or("frame without request")?;
            // Coalesce immediate request+credit into one QUIC write, avoiding a
            // race where the receiver stops its input before the second write.
            // The credit is still actual wire input, not an inferred observation.
            if frame.get("method").is_some()
                && steps
                    .get(index + 1)
                    .is_some_and(|s| s["send"]["type"] == "credit")
            {
                pending_request = Some(frame);
            } else if let Some(request) = pending_request.take() {
                let mut bytes = Vec::new();
                for value in [request, frame] {
                    let raw = wire::encode(&value)?;
                    bytes.extend_from_slice(&(u32::try_from(raw.len())?).to_be_bytes());
                    bytes.extend_from_slice(&raw);
                }
                send.write_all(&bytes).await?;
            } else {
                wire::write_frame(send, &frame).await?;
            }
        } else if step.get("match").is_some() {
            let (_, recv) = active.as_mut().ok_or("read without request")?;
            let expects_denial = step["match"].get("error.code").is_some();
            let reply = oracle::read_checked(recv, expects_denial).await?;
            if matches!(reply["type"].as_str(), Some("reply" | "error")) {
                active.take();
                completed += 1;
                if case == "tail-catch-up" && completed == 1 {
                    append(
                        &handler,
                        &target,
                        &setup,
                        vec![("/logs/stdout".into(), b"after".to_vec())],
                    )?;
                }
                if case == "tail-wal-reopen" && completed == 1 {
                    serving.abort();
                    let _ = (&mut serving).await;
                    drop(handler);
                    handler = Arc::new(DeviceHandler::new(
                        config.clone(),
                        Authority::open(&authority_path)?,
                        root.path().join("unused-git-validator"),
                        Arc::new(|| Some(NOW)),
                    )?);
                    serving = tokio::spawn(device_session.clone().serve(handler.clone()));
                }
            }
            wire::write_frame(&mut output, &reply).await?;
            output.flush().await?;
        } else {
            return Err("unsupported tail schedule step".into());
        }
    }
    if active.is_some() {
        return Err("unterminated tail operation".into());
    }
    serving.abort();
    let _ = serving.await;
    drop(handler);
    let want = if case == "tail-catch-up" {
        [initial.as_slice(), suffix.as_slice()].concat()
    } else {
        initial
    };
    // Strict read-only inspection of the ORIGINAL bytes first, then the existing
    // production-reopen observation (which is not read-only).
    let raw = oracle::verify_raw(&wal, &want)?;
    if READ_ONLY_CASES.contains(&case.as_str()) && std::fs::read(&wal)? != wal_before {
        return Err("read-only tail case changed the original WAL bytes".into());
    }
    if raw.frames == 0 {
        return Err("raw WAL had no frames".into());
    }
    tokio::task::spawn_blocking(move || oracle::verify(&wal, &setup, &want)).await??;
    endpoint.close().await;
    router.close().await?;
    Ok(())
}

fn initial_ops() -> Vec<(String, Vec<u8>)> {
    vec![
        ("/logs/stdout".into(), b"out".to_vec()),
        ("/logs/stderr".into(), b"err".to_vec()),
        ("/logs/日本 語/é à.log".into(), "héllo".as_bytes().to_vec()),
        ("/logs/stdout".into(), b"2".to_vec()),
    ]
}

fn append(
    handler: &DeviceHandler,
    target: &str,
    setup: &Value,
    ops: Vec<(String, Vec<u8>)>,
) -> Result<(), Error> {
    let service = handler
        .share_service(target)
        .ok_or("installed service missing")?;
    let mut service = service.lock().map_err(|_| "poisoned service")?;
    let seq = service.records().len() as u64;
    let now = NOW * 1_000_000 + seq;
    service.managed_start()?;
    let context = json!({"trace_id":"55".repeat(16),"logical_time":now,"seed":7,"engine":{"build":"synthetic-log-producer","policy":"TBD-by-ADR-0003"},"budgets":setup["manifest"]["budgets"],"grants":[],"boundary":[]});
    let event = json!({"source":target,"correlation_id":"ab".repeat(16),"seq":seq,"logical_time":now,"kind":"sensor.tick","payload":{}});
    service.enqueue(event)?;
    let result = service
        .run_next(&context, &mut LogScript(ops))?
        .ok_or("no committed step")?;
    if result["journal"]["status"] != "committed" {
        return Err(format!("log step failed: {result}").into());
    }
    service.managed_stop(now)?;
    Ok(())
}

fn signed_patch(hub: &str, target: &str) -> Result<(Vec<u8>, String), Error> {
    let wasm = wat::parse_str(WASM)?;
    let record = json!({"version":"2.0","source_tree":"ab".repeat(32),"recipe_sha256":"11".repeat(32),"policy_sha256":"22".repeat(32),"transform_sha256":"33".repeat(32),"original_sha256":hex::encode(Sha256::digest(&wasm)),"rewritten_sha256":hex::encode(Sha256::digest(&wasm))});
    let manifest = json!({"version":"1.0","id":target,"subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],"budgets":{"compute":10000,"compute_mode":"fixture.interpreter","memory_pages":2,"wall_time_us":2_000_000,"max_events":16,"host_bytes":65536}});
    let files = BTreeMap::from([
        ("bin/step.wasm".to_owned(), hex::encode(&wasm)),
        (
            "build/provenance.cbor".to_owned(),
            hex::encode(wire::encode(&record)?),
        ),
        (
            "manifest.json".to_owned(),
            hex::encode(serde_json::to_vec(&manifest)?),
        ),
    ]);
    let revision = code_tree_hash(&files)?;
    let changes: Vec<_> = files
        .iter()
        .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
        .collect();
    let mut value =
        json!({"revision":revision,"generation":5,"files":changes,"signature":"00".repeat(64)});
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
mod expected_controls {
    #[test]
    fn python_jsonl_is_independently_nonempty_and_split_from_suffix() {
        let expected: serde_json::Value =
            serde_json::from_str(include_str!("support/router2-tail-expected.json")).unwrap();
        let bytes = hex::decode(expected["bytes_hex"].as_str().unwrap()).unwrap();
        let suffix = hex::decode(expected["suffix_hex"].as_str().unwrap()).unwrap();
        assert_eq!(
            bytes.len(),
            expected["highwater"].as_u64().unwrap() as usize
        );
        assert_eq!(
            bytes.len() + suffix.len(),
            expected["catch_up_highwater"].as_u64().unwrap() as usize
        );
        assert!(std::str::from_utf8(&bytes).unwrap().contains("日本 語"));
        assert!(!bytes.windows(suffix.len()).any(|w| w == suffix));
    }
}
