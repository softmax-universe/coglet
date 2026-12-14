//! Encrypted iroh -> production receiver -> real WAL log entries. Installation
//! is explicitly locally seeded; no patch/install or daemon SIGKILL claim.
use super::*;
use crate::{Engine, EngineReport, StepHost};
use coglet_proto::{
    signing,
    transport::{ALPN, Role, Session},
    wire,
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use std::time::Duration;

// Cold receiver recovery authenticates the original install, independently of
// the delegated manage methods exercised by these synthetic fixtures.
fn signed_install_identity(hub: &iroh::SecretKey, target: &str, delegation: Value) -> Value {
    let statement = json!({"purpose":"hub-ref","hub":hub.public().to_string(),
        "coglet":target,"ref":"refs/heads/hub","old":null,"new":"a".repeat(40),
        "archive_sha256":"0".repeat(64),"generation":1});
    let signature = hex::encode(
        hub.sign(&signing::preimage("hub-ref", &statement).unwrap())
            .to_bytes(),
    );
    json!({"live_commit":"a".repeat(40),"delegation":delegation,
        "initial":{"signer":hub.public().to_string(),"statement":statement,"signature":signature}})
}

struct Enrollment;
impl OperationHandler for Enrollment {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        req: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            json!({"type":"reply","correlation_id":req["correlation_id"],"result":{"selection":{"version":"2.0"},"device":ctx.peer.to_string(),"hub":ctx.local.to_string()}})
        })
    }
}
struct Appender {
    path: String,
    bytes: Vec<u8>,
}
impl Engine for Appender {
    fn execute(&mut self, _: &Value, host: &mut StepHost) -> Result<EngineReport> {
        host.guest_write(&self.path, &self.bytes)?;
        Ok(EngineReport {
            usage: json!({"compute":10,"memory_pages":1,"wall_time_us":20,"host_bytes":0}),
            failure: None,
        })
    }
}
fn append(service: &mut RuntimeService, setup: &Value, seq: u64, path: &str, bytes: Vec<u8>) {
    service.managed_start().unwrap();
    let mut event = setup["inputs"]["events"][0].clone();
    event["seq"] = json!(seq);
    event["logical_time"] = json!(10 + seq);
    service.enqueue(event).unwrap();
    let mut context = setup["inputs"].clone();
    context["logical_time"] = json!(10 + seq);
    let result = service
        .run_next(
            &context,
            &mut Appender {
                path: path.into(),
                bytes,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(result["journal"]["status"], "committed", "{result}");
}
fn request(target: &str, actor: &str, id: u64, from: u64) -> Value {
    json!({"method":"manage.tail_log","target":target,"correlation_id":format!("{id:032x}"),"params":{"from_offset":from},"context":{"actor":actor},"timeout_ms":150})
}

/// Committed-history reads assert byte caps, not deadlines: give them enough
/// wall time that a loaded host cannot expire them before the first chunk.
fn history_request(target: &str, actor: &str, id: u64, from: u64) -> Value {
    let mut request = request(target, actor, id, from);
    request["timeout_ms"] = json!(10_000);
    request
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_tail_wait_credit_cursor_chunks_paths_and_revocation() {
    let root = tempfile::tempdir().unwrap();
    let hub_key = SecretKey::from_bytes(&[71; 32]);
    let device_key = SecretKey::from_bytes(&[72; 32]);
    let coglet_key = SecretKey::from_bytes(&[73; 32]);
    let coglet = format!("coglet:{}", coglet_key.public());
    let actor = format!("hub:{}", hub_key.public());
    let hub = Endpoint::builder(presets::Minimal)
        // Local encrypted peer tests must not depend on LAN firewall admission.
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .secret_key(hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let device = Endpoint::builder(presets::Minimal)
        // Local encrypted peer tests must not depend on LAN firewall admission.
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .secret_key(device_key)
        .bind()
        .await
        .unwrap();
    let advertised: Vec<_> = hub.addr().ip_addrs().copied().collect();
    assert!(
        !advertised.is_empty() && advertised.iter().all(|addr| addr.ip().is_loopback()),
        "local manage receiver test must advertise only loopback: {advertised:?}"
    );
    let listener = hub.clone();
    let accepted = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
    let connection = device.connect(hub.addr(), ALPN).await.unwrap();
    let hub_connection = accepted.await.unwrap();
    let hub_session = Session::new(hub_connection.clone(), hub.id(), Role::Hub).unwrap();
    let device_session = Session::new(connection, device.id(), Role::Device).unwrap();
    let authority = Authority::open(root.path().join("authority.db")).unwrap();
    authority.open_window(Duration::from_secs(30)).unwrap();
    let grant = Grant {
        method: "manage.tail_log".into(),
        target: Some(coglet.clone()),
        expires: 1000,
        generation: 7,
    };
    let invite = authority
        .issue_invite(hub.id(), Duration::from_secs(30), vec![grant.clone()])
        .unwrap();
    authority.enroll(hub.id(), Some(&invite)).unwrap();
    let scope = Scope {
        actor: actor.clone(),
        ticket: None,
    };
    authority.provision_scope(hub.id(), &scope, &grant).unwrap();
    let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.id().to_string(),"coglet":coglet,"generation":9,"expires":1000,"methods":["manage.tail_log"]});
    let proof = json!({"statement":statement,"signer":coglet_key.public().to_string(),"signature":hex::encode(coglet_key.sign(&signing::preimage("delegation", &statement).unwrap()).to_bytes())});
    authority
        .accept_delegation(hub.id(), device.id(), &coglet, &proof, || Some(10))
        .unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "log")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["id"] = json!(coglet);
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|path, _| !path.starts_with("/data/"));
    setup["manifest"]["budgets"]["host_bytes"] = json!(1_000_000);
    let config = DeviceConfig {
        hub: hub.id(),
        device: device.id(),
        wal_root: root.path().join("wal"),
        quarantine: root.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":coglet,"operations":[],"resources":[]}),
        kill_switch: None,
        targets: BTreeMap::from([(
            coglet.clone(),
            TargetPin {
                contract_profile: Default::default(),
                trusted_extension_catalog: None,
                trusted_extension_catalogs: None,
                gateway_origin: None,
                trace_archive: None,
                manage: ManageLimits {
                    read_paths: vec!["/logs/".into()],
                    write_paths: vec![],
                },
                grant_generation: 7,
                delegation_generation: 9,
                native_schedule: None,
            },
        )]),
        adapter: None,
        profile: None,
    };
    let handler = DeviceHandler::new(
        config.clone(),
        authority.clone(),
        root.path().join("no-validator"),
        Arc::new(|| Some(10)),
    )
    .unwrap();
    let wal = handler.wal(&coglet);
    create_private_dir(wal.parent().unwrap()).unwrap();
    {
        let mut service = RuntimeService::open(&wal, &setup, QUEUE).unwrap();
        service
            .managed_install(
                &signed_install_identity(&hub_key, &coglet, proof),
                &"f".repeat(32),
            )
            .unwrap();
    }
    let service = handler.open_service(&coglet, &setup).unwrap();
    let handler = Arc::new(handler);
    let serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
    let mut serving_device = tokio::spawn(device_session.clone().serve(handler.clone()));
    let enroll = json!({"method":"hub.enroll","target":null,"correlation_id":"01".repeat(16),"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":5000});
    assert_eq!(
        device_session.request(enroll).await.unwrap()["result"]["selection"]["version"],
        "2.0"
    );
    let empty = hub_session
        .tail_log(request(&coglet, &actor, 2, 0))
        .await
        .unwrap();
    assert!(empty.chunks.is_empty());
    assert_eq!(empty.terminal["result"]["next_offset"], 0);
    let invalid = hub_session
        .tail_log(request(&coglet, &actor, 3, 1))
        .await
        .unwrap();
    assert_eq!(invalid.terminal["error"]["code"], "invalid_argument");
    // Equality is a wait, not EOF. Append only after the observation starts.
    let waiting = tokio::spawn({
        let s = hub_session.clone();
        let mut r = request(&coglet, &actor, 4, 0);
        // This is the append-while-waiting oracle, not the short timeout
        // oracle above. WAL fsync and parallel native initialization may exceed
        // 150 ms legitimately: allow the append to commit inside this request.
        r["timeout_ms"] = json!(5000);
        async move { s.tail_log(r).await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!waiting.is_finished());
    append(
        &mut service.lock().unwrap(),
        &setup,
        0,
        "/logs/λ space",
        b"hello".to_vec(),
    );
    let first = waiting.await.unwrap();
    let original = service.lock().unwrap().read_log(0, 65536).unwrap();
    assert_eq!(first.chunks.concat(), original);
    let high = original.len() as u64;
    assert_eq!(first.terminal["result"]["next_offset"], high);
    assert!(String::from_utf8(original).unwrap().contains("λ space"));
    // No credit is implicit. Pending data times out with a typed error.
    let (mut send, mut recv) = hub_connection.open_bi().await.unwrap();
    wire::write_frame(&mut send, &request(&coglet, &actor, 5, 0))
        .await
        .unwrap();
    let terminal = wire::read_frame(&mut recv).await.unwrap();
    assert_eq!(terminal["error"]["code"], "deadline_exceeded");
    assert!(recv.read(&mut [0]).await.unwrap().is_none());
    // Cumulative credits are relative to from, not additive grants. Duplicate
    // credit cannot release another byte; timeout resumes at first unsent byte.
    let (mut send, mut recv) = hub_connection.open_bi().await.unwrap();
    let partial = request(&coglet, &actor, 10, 1);
    wire::write_frame(&mut send, &partial).await.unwrap();
    for credit in [3, 3, 7] {
        wire::write_frame(
            &mut send,
            &json!({"type":"credit","correlation_id":partial["correlation_id"],"bytes":credit}),
        )
        .await
        .unwrap();
    }
    let mut cursor = 1;
    let terminal = loop {
        let frame = wire::read_frame(&mut recv).await.unwrap();
        if frame["type"] != "log" {
            break frame;
        }
        assert_eq!(frame["offset"], cursor);
        cursor += hex::decode(frame["hex"].as_str().unwrap()).unwrap().len() as u64;
    };
    assert_eq!(cursor, 8);
    assert_eq!(terminal["error"]["code"], "deadline_exceeded");
    for (id, credits) in [(11, vec![65537]), (12, vec![7, 6])] {
        let (mut send, mut recv) = hub_connection.open_bi().await.unwrap();
        let req = request(&coglet, &actor, id, high);
        wire::write_frame(&mut send, &req).await.unwrap();
        for credit in credits {
            wire::write_frame(
                &mut send,
                &json!({"type":"credit","correlation_id":req["correlation_id"],"bytes":credit}),
            )
            .await
            .unwrap();
        }
        assert_eq!(
            wire::read_frame(&mut recv).await.unwrap()["error"]["code"],
            "invalid_argument"
        );
    }
    // Cancellation must not mutate history or poison the next observation.
    let (mut send, mut recv) = hub_connection.open_bi().await.unwrap();
    wire::write_frame(&mut send, &request(&coglet, &actor, 13, high))
        .await
        .unwrap();
    send.finish().unwrap();
    assert!(wire::read_frame(&mut recv).await.is_err());
    assert_eq!(service.lock().unwrap().log_highwater(), high);
    // Large committed history crosses record and frame boundaries but caps at 64K.
    append(
        &mut service.lock().unwrap(),
        &setup,
        1,
        "/logs/large",
        vec![9; 40000],
    );
    let capped = hub_session
        .tail_log(history_request(&coglet, &actor, 6, 0))
        .await
        .unwrap();
    assert_eq!(
        capped.chunks.iter().map(Vec::len).collect::<Vec<_>>(),
        [32768, 32768]
    );
    assert_eq!(capped.terminal["result"]["next_offset"], 65536);
    assert_eq!(
        capped.chunks.concat(),
        service.lock().unwrap().read_log(0, 65536).unwrap()
    );
    let rest = hub_session
        .tail_log(history_request(&coglet, &actor, 7, 65536))
        .await
        .unwrap();
    assert_eq!(
        rest.terminal["result"]["next_offset"],
        service.lock().unwrap().log_highwater()
    );
    let invalid = hub_session
        .tail_log(request(&coglet, &actor, 30, u64::MAX))
        .await
        .unwrap();
    assert_eq!(invalid.terminal["error"]["code"], "invalid_argument");
    // A path grant must cover old represented paths even when reading from
    // highwater, where no current chunk would contain the forbidden path.
    for (id, paths) in [(20, vec!["/logs/large".into()]), (21, Vec::new())] {
        serving_device.abort();
        let _ = serving_device.await;
        let mut narrow_config = config.clone();
        narrow_config
            .targets
            .get_mut(&coglet)
            .unwrap()
            .manage
            .read_paths = paths;
        let narrow = DeviceHandler::new(
            narrow_config,
            authority.clone(),
            root.path().join("no-validator"),
            Arc::new(|| Some(10)),
        )
        .unwrap();
        // Reuse the same seeded coordinator, not a fabricated acceptance record.
        narrow
            .inner
            .services
            .lock()
            .unwrap()
            .insert(coglet.clone(), service.clone());
        serving_device = tokio::spawn(device_session.clone().serve(Arc::new(narrow)));
        let end = service.lock().unwrap().log_highwater();
        let denied = hub_session
            .tail_log(request(&coglet, &actor, id, end))
            .await
            .unwrap();
        assert_eq!(denied.terminal["error"]["code"], "permission_denied");
    }
    serving_device.abort();
    let _ = serving_device.await;
    serving_device = tokio::spawn(device_session.clone().serve(handler.clone()));
    // Actor scope is live, not frozen by the connection negotiation.
    let mut foreign = request(&coglet, &actor, 8, 0);
    foreign["context"]["actor"] =
        json!(format!("hub:{}", SecretKey::from_bytes(&[74; 32]).public()));
    assert_eq!(
        hub_session.tail_log(foreign).await.unwrap().terminal["error"]["code"],
        "permission_denied"
    );
    // A second tail has received one credited frame and must not disclose
    // another frame once the same live delegation is revoked.
    let (mut send, mut recv) = hub_connection.open_bi().await.unwrap();
    let mut req = request(&coglet, &actor, 31, 0);
    req["timeout_ms"] = json!(5000);
    wire::write_frame(&mut send, &req).await.unwrap();
    wire::write_frame(
        &mut send,
        &json!({"type":"credit","correlation_id":req["correlation_id"],"bytes":32768}),
    )
    .await
    .unwrap();
    let chunk = wire::read_frame(&mut recv).await.unwrap();
    assert_eq!(chunk["type"], "log");
    assert_eq!(chunk["hex"].as_str().unwrap().len(), 65536);
    // Revoke while waiting at highwater: no new bytes needed to notice it.
    let end = service.lock().unwrap().log_highwater();
    let waiting = tokio::spawn({
        let s = hub_session.clone();
        let mut r = request(&coglet, &actor, 9, end);
        r["timeout_ms"] = json!(5000);
        async move { s.tail_log(r).await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    authority.revoke_delegation(hub.id(), &coglet).unwrap();
    // The receiver may already have stopped unread credit after detecting
    // revocation. A racing STOP_SENDING must not replace the required typed
    // permission_denied reply in the opposite direction.
    let credit = wire::write_frame(
        &mut send,
        &json!({"type":"credit","correlation_id":req["correlation_id"],"bytes":65536}),
    )
    .await;
    if let Err(error) = credit {
        assert!(
            matches!(error, wire::FrameError::Io(ref io) if io.kind() == std::io::ErrorKind::ConnectionReset),
            "{error}"
        );
    }
    assert_eq!(
        wire::read_frame(&mut recv).await.unwrap()["error"]["code"],
        "permission_denied"
    );
    assert_eq!(
        waiting.await.unwrap().terminal["error"]["code"],
        "permission_denied"
    );
    serving_device.abort();
    serving_hub.abort();
    let _ = serving_device.await;
    let _ = serving_hub.await;
    hub.close().await;
    device.close().await;
}
