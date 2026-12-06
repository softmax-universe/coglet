//! Test-only raw wire bridge to either actual filesystem receiver. No patch
//! generation, expected-result lookup or native qualification here.
use coglet_mock::manage::{MockPatchConfig, MockPatchReceiver};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
    transport::{ALPN, OperationHandler, RequestContext, Role, Session},
    wire,
};
use coglet_runtime::{DeviceConfig, DeviceHandler, Engine, EngineReport, StepHost, TargetPin};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio::io::AsyncWriteExt;
type Error = Box<dyn std::error::Error + Send + Sync>;
const NOW: u64 = 1_800_000_000;
// Trusted-local synthetic producer; not a wire method or native Wasm engine.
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
enum Local {
    Mock(Arc<MockPatchReceiver>),
    Reference(Arc<DeviceHandler>, Value),
}
impl Local {
    fn append(&self, target: &str, ops: Vec<(String, Vec<u8>)>) -> Result<(), Error> {
        match self {
            Self::Mock(receiver) => receiver.append_logs(target, &ops)?,
            Self::Reference(handler, trace_id) => {
                let service = handler
                    .share_service(target)
                    .ok_or("installed service missing")?;
                let mut service = service.lock().map_err(|_| "poisoned service")?;
                let setup = service.managed_setup().clone();
                let seq = service.records().len() as u64;
                let now = NOW * 1_000_000 + seq;
                service.managed_start()?;
                let context = json!({"trace_id":trace_id,"logical_time":now,"seed":7,"engine":{"build":"synthetic-log-producer","policy":"TBD-by-ADR-0003"},"budgets":setup["manifest"]["budgets"],"grants":[],"boundary":[]});
                let event = json!({"source":target,"correlation_id":"ab".repeat(16),"seq":seq,"logical_time":now,"kind":"sensor.tick","payload":{}});
                service.enqueue(event)?;
                let result = service
                    .run_next(&context, &mut LogScript(ops))?
                    .ok_or("no committed step")?;
                if result["journal"]["status"] != "committed" {
                    return Err(format!("log step failed: {result}").into());
                }
                service.managed_stop(now)?;
            }
        }
        Ok(())
    }
}
struct Enroll;
impl OperationHandler for Enroll {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        req: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            assert_eq!(req["method"], "hub.enroll");
            json!({"type":"reply","correlation_id":req["correlation_id"],"result":{"selection":{"version":"2.0"},"hub":ctx.local.to_string(),"device":ctx.peer.to_string()}})
        })
    }
}
#[tokio::main]
async fn main() -> Result<(), Error> {
    let kind = std::env::args()
        .nth(1)
        .ok_or("reference or mock required")?;
    if kind != "reference" && kind != "mock" {
        return Err("unsupported receiver".into());
    }
    let root = tempfile::tempdir()?;
    let hub = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::from_bytes(&[2; 32]))
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await?;
    let device = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::generate())
        .bind()
        .await?;
    let listener = hub.clone();
    let accepted = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
    let device_connection = device.connect(hub.addr(), ALPN).await?;
    let connection = accepted.await?;
    let hub_session = Session::new(connection.clone(), hub.id(), Role::Hub)?;
    let device_session = Session::new(device_connection, device.id(), Role::Device)?;
    let key = SecretKey::from_bytes(&[3; 32]);
    let target = format!("coglet:{}", key.public());
    let authority = Authority::open(root.path().join("authority.db"))?;
    authority.open_window(Duration::from_secs(30))?;
    let grants: Vec<_> = [
        "manage.patch",
        "manage.tail_log",
        "hub.receipt",
        "hub.install",
        "hub.status",
    ]
    .iter()
    .map(|m| Grant {
        method: (*m).into(),
        target: Some(target.clone()),
        expires: NOW + 1000,
        generation: 7,
    })
    .collect();
    let invite = authority.issue_invite(hub.id(), Duration::from_secs(30), grants.clone())?;
    authority.enroll(hub.id(), Some(&invite))?;
    for grant in &grants {
        authority.provision_scope(
            hub.id(),
            &Scope {
                actor: format!("hub:{}", hub.id()),
                ticket: None,
            },
            grant,
        )?;
    }
    let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.id().to_string(),"coglet":target,"generation":9,"expires":NOW+1000,"methods":["hub.install","hub.receipt","hub.status","manage.patch","manage.tail_log"]});
    let signature = hex::encode(
        key.sign(&signing::preimage("delegation", &statement)?)
            .to_bytes(),
    );
    authority.accept_delegation(
        hub.id(),
        device.id(),
        &target,
        &json!({"statement":statement,"signer":key.public().to_string(),"signature":signature}),
        || Some(NOW),
    )?;
    let reopen = |paths: Vec<String>| -> Result<(Arc<dyn OperationHandler>, Local), Error> {
        let authority = Authority::open(root.path().join("authority.db"))?;
        let target = target.clone();
        let pair: (Arc<dyn OperationHandler>, Local) = if kind == "mock" {
            let receiver = Arc::new(
                MockPatchReceiver::open(
                    authority,
                    MockPatchConfig {
                        hub: hub.id(),
                        device: device.id(),
                        quarantine: root.path().join("quarantine"),
                        targets: BTreeMap::from([(target.clone(), (7, 9))]),
                    },
                    Arc::new(|| Some(NOW)),
                )?
                .with_log_read_paths(BTreeMap::from([(target, paths)])),
            );
            (receiver.clone(), Local::Mock(receiver))
        } else {
            // Read the original retired WAL before the handler reacquires custody.
            // This selects actual current trace identity after installed code cuts.
            let mut trace_id = Value::Null;
            let wal = root
                .path()
                .join("wal")
                .join(coglet_runtime::digest(target.as_bytes()))
                .join("state.wal");
            if wal.is_file() {
                let deadline = std::time::Instant::now() + Duration::from_secs(3);
                let store = loop {
                    match coglet_runtime::DurableStore::open(&wal) {
                        Ok(store) => break store,
                        Err(error)
                            if error.starts_with("WAL already owned:")
                                && std::time::Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(error) => return Err(error.into()),
                    }
                };
                trace_id = store.state().ok_or("missing WAL state")?["runtime"]["trace_id"].clone();
            }
            let receiver = Arc::new(DeviceHandler::new(
                DeviceConfig {
                    hub: hub.id(),
                    device: device.id(),
                    wal_root: root.path().join("wal"),
                    quarantine: root.path().join("quarantine"),
                    catalog: json!([]),
                    grants: json!({"coglet":target,"operations":[],"resources":[]}),
                    kill_switch: None,
                    targets: BTreeMap::from([(
                        target,
                        TargetPin {
                            contract_profile: Default::default(),
                            trusted_extension_catalog: None,
                            trusted_extension_catalogs: None,
                            gateway_origin: None,
                            trace_archive: None,
                            manage: coglet_runtime::ManageLimits {
                                read_paths: paths,
                                ..Default::default()
                            },
                            grant_generation: 7,
                            delegation_generation: 9,
                            native_schedule: None,
                        },
                    )]),
                    adapter: None,
                    profile: None,
                },
                authority,
                root.path().join("never-invoked-git-validator"),
                Arc::new(|| Some(NOW)),
            )?);
            (receiver.clone(), Local::Reference(receiver, trace_id))
        };
        Ok(pair)
    };
    drop(authority);
    let mut paths = vec!["/logs/".to_string()];
    let (handler, local) = reopen(paths.clone())?;
    let mut local = Some(local);
    let hub_task = tokio::spawn(hub_session.serve(Arc::new(Enroll)));
    let mut device_task = tokio::spawn(device_session.clone().serve(handler));
    let enrolled = device_session.request(json!({"correlation_id":"01".repeat(16),"method":"hub.enroll","target":null,"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":10000})).await?;
    if enrolled["result"]["selection"]["version"] != "2.0" {
        return Err("negotiation failed".into());
    }
    eprintln!("COGLET_CONFORMANCE_READY");
    // Sequential raw streams. The harness sends {frame hex, finish bool} on
    // stdin and explicitly requests each output frame with {read:true}. No
    // Session client validation or method-specific framing hides refusals.
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let mut stream: Option<(iroh::endpoint::SendStream, iroh::endpoint::RecvStream)> = None;
    loop {
        let command = match wire::read_frame(&mut input).await {
            Ok(command) => command,
            Err(error) => return Err(error.into()),
        };
        if command == json!({"close":true}) {
            break;
        }
        if command == json!({"identity":true}) {
            wire::write_frame(&mut output, &json!({"hub":hub.id().to_string(),"device":device.id().to_string(),"target":target})).await?;
        } else if command.get("append_logs").is_some() {
            let ops = command["append_logs"]
                .as_array()
                .ok_or("append array required")?
                .iter()
                .map(|op| {
                    Ok((
                        op["path"].as_str().ok_or("path required")?.to_string(),
                        hex::decode(op["hex"].as_str().ok_or("hex required")?)?,
                    ))
                })
                .collect::<Result<Vec<_>, Error>>()?;
            local
                .as_ref()
                .ok_or("missing handler")?
                .append(&target, ops)?;
            wire::write_frame(&mut output, &json!({"appended":true})).await?;
        } else if command.get("read_paths").is_some() || command == json!({"restart":true}) {
            if stream.is_some() {
                return Err("retire only between completed operations".into());
            }
            device_task.abort();
            let _ = (&mut device_task).await;
            // Retire the original handler/SQL and reopen the same file. This is
            // not process death, daemon restart or a fresh authenticated link.
            drop(local.take());
            if let Some(value) = command.get("read_paths") {
                paths = serde_json::from_value(value.clone())?;
            }
            let (handler, control) = reopen(paths.clone())?;
            local = Some(control);
            device_task = tokio::spawn(device_session.clone().serve(handler));
            wire::write_frame(&mut output, &json!({"restarted":true})).await?;
        } else if command == json!({"open":true}) {
            if stream.is_some() {
                return Err("stream already open".into());
            }
            stream = Some(connection.open_bi().await?);
            wire::write_frame(&mut output, &json!({"opened":true})).await?;
        } else if command == json!({"drop":true}) {
            stream.take().ok_or("no stream")?;
            wire::write_frame(&mut output, &json!({"dropped":true})).await?;
        } else {
            let (send, recv) = stream.as_mut().ok_or("no stream")?;
            if command == json!({"read":true}) {
                let frame = tokio::time::timeout(Duration::from_secs(10), read_raw(recv)).await??;
                wire::write_frame(&mut output, &json!({"hex":hex::encode(frame)})).await?;
            } else if command == json!({"eof":true}) {
                let end =
                    tokio::time::timeout(Duration::from_secs(10), recv.read(&mut [0])).await??;
                if end.is_some() {
                    return Err("unexpected bytes after terminal reply".into());
                }
                wire::write_frame(&mut output, &json!({"eof":true})).await?;
            } else {
                let bytes = hex::decode(command["hex"].as_str().ok_or("missing hex")?)?;
                if bytes.is_empty() || bytes.len() > 1_048_576 {
                    return Err("invalid frame size".into());
                }
                let mut framed = (bytes.len() as u32).to_be_bytes().to_vec();
                framed.extend_from_slice(&bytes);
                // A receiver may STOP_SENDING unread input after its terminal
                // rejection; report the code so the harness decides, never
                // crash the peer or hide the stop as a successful send.
                match send.write_all(&framed).await {
                    Err(iroh::endpoint::WriteError::Stopped(code)) => {
                        wire::write_frame(
                            &mut output,
                            &json!({"sent":false,"stopped":code.into_inner()}),
                        )
                        .await?;
                    }
                    Err(error) => return Err(error.into()),
                    Ok(()) => {
                        if command["finish"] == true {
                            send.finish()?;
                        }
                        wire::write_frame(&mut output, &json!({"sent":true})).await?;
                    }
                }
            }
        }
        output.flush().await?;
    }
    hub_task.abort();
    device_task.abort();
    let _ = hub_task.await;
    let _ = device_task.await;
    hub.close().await;
    device.close().await;
    Ok(())
}
async fn read_raw(recv: &mut iroh::endpoint::RecvStream) -> Result<Vec<u8>, Error> {
    let mut size = [0; 4];
    recv.read_exact(&mut size).await?;
    let size = u32::from_be_bytes(size) as usize;
    if !(1..=1_048_576).contains(&size) {
        return Err("invalid receiver frame size".into());
    }
    let mut bytes = vec![0; size];
    recv.read_exact(&mut bytes).await?;
    Ok(bytes)
}
