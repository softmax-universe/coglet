//! Authenticated operator-session integration, not full publication qualification.
//! Both listeners use production Service::connection + run. No manual attach and
//! no synthetic runtime reply. Status is deliberately an uninstalled observation,
//! not a mutation receipt, native execution, or installed-target activation.
#![cfg(all(unix, feature = "device"))]
#[allow(dead_code)]
#[path = "../../../coglet-mock/examples/support/router2_backend.rs"]
mod backend;
use backend::Backend;
use coglet_hub::{
    Registration,
    kernel::saga::Executor,
    operator::{
        server,
        service::{GrantPolicy, Provisioning},
        socket::{OperatorSocket, StateLock},
    },
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
    transport::{ALPN, Role, Session},
};
use coglet_runtime::{DeviceConfig, DeviceHandler, TargetPin};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
type Error = Box<dyn std::error::Error + Send + Sync>;
const NOW: u64 = 1_800_000_000;

async fn call(root: &Path, request: &Value) -> Result<Value, Error> {
    let mut stream = tokio::net::UnixStream::connect(root.join("operator.sock")).await?;
    let bytes = serde_json::to_vec(request)?;
    stream.write_u32(bytes.len().try_into()?).await?;
    stream.write_all(&bytes).await?;
    let len = stream.read_u32().await?;
    assert!(len <= 1_048_576);
    let mut bytes = vec![0; len as usize];
    stream.read_exact(&mut bytes).await?;
    Ok(serde_json::from_slice(&bytes)?)
}
fn enroll(invite: Option<&str>, id: u8) -> Value {
    json!({"method":"hub.enroll","target":null,"timeout_ms":2000,
        "correlation_id":format!("{id:032x}"),
        "params":{"offer":{"versions":["2.0"]},"invite":invite}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_listeners_dispatch_idle_enrolled_device_via_real_operator_socket() -> Result<(), Error>
{
    for implementation in ["reference", "mock"] {
        exercise(implementation).await?;
    }
    Ok(())
}

async fn exercise(implementation: &str) -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    let endpoint = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::from_bytes(&[61; 32]))
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let device = endpoint.id();
    let router_key = SecretKey::from_bytes(&[2; 32]);
    let hub = router_key.public();
    let coglet_key = SecretKey::from_bytes(&[62; 32]);
    let target = format!("coglet:{}", coglet_key.public());
    let actor = format!("hub:{hub}");
    // SAFETY: geteuid has no arguments and no mutable memory access.
    let uid = unsafe { libc::geteuid() };
    let provisioning = Provisioning {
        uid,
        actor: actor.clone(),
        operations: vec!["status".into()],
        max_window_ms: 0,
        memory_sources: vec![],
        grants: vec![GrantPolicy {
            peer: device.to_string(),
            method: "hub.status".into(),
            target: Some(target.clone()),
            max_expires_unix_s: NOW + 1000,
        }],
    };
    let router = Backend::with_operator(
        implementation,
        provisioning,
        Executor {
            key: router_key,
            recipes: vec![],
        },
    )
    .await?;
    let grants = vec![Grant {
        method: "hub.status".into(),
        target: Some(target.clone()),
        generation: 1,
        expires: NOW + 1000,
    }];
    let statement = json!({"purpose":"delegation","hub":hub.to_string(),
        "device":device.to_string(),"coglet":target,"generation":1,
        "expires":NOW+1000,"methods":["hub.status"]});
    let signature = hex::encode(
        coglet_key
            .sign(&signing::preimage("delegation", &statement)?)
            .to_bytes(),
    );
    let delegation = json!({"statement":statement,"signer":coglet_key.public().to_string(),"signature":signature});
    router.kernel().open_window(Duration::from_secs(60)).await?;
    let invite = router
        .kernel()
        .invite(device, Duration::from_secs(60), grants.clone())
        .await?;
    router
        .kernel()
        .register(Registration {
            coglet: target.clone(),
            device: device.to_string(),
            grant_generation: 1,
            delegation: delegation.clone(),
            events: vec![],
            actions: vec![],
        })
        .await?;
    let authority = Authority::open(root.path().join("device.db"))?;
    authority.open_window(Duration::from_secs(60))?;
    let bootstrap = authority.issue_invite(hub, Duration::from_secs(60), grants.clone())?;
    authority.enroll(hub, Some(&bootstrap))?;
    authority.provision_scope(
        hub,
        &Scope {
            actor: actor.clone(),
            ticket: None,
        },
        &grants[0],
    )?;
    authority.accept_delegation(hub, device, &target, &delegation, || Some(NOW))?;
    let handler = Arc::new(DeviceHandler::new(
        DeviceConfig {
            hub,
            device,
            wal_root: root.path().join("wal"),
            quarantine: root.path().join("quarantine"),
            catalog: json!([]),
            grants: json!({"coglet":target,"operations":[],"resources":[]}),
            kill_switch: None,
            adapter: None,
            profile: None,
            targets: BTreeMap::from([(
                target.clone(),
                TargetPin {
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
        },
        authority,
        root.path().join("unused-validator"),
        Arc::new(|| Some(NOW)),
    )?);
    let first_connection = endpoint.connect(router.addr(), ALPN).await?;
    let device_session = Session::new(first_connection.clone(), device, Role::Device)?;
    let serving = tokio::spawn({
        let session = device_session.clone();
        async move { session.serve(handler).await }
    });
    assert_eq!(
        device_session.request(enroll(None, 1)).await?["error"]["code"],
        "unauthenticated"
    );
    assert!(
        router
            .service()
            .gateway_session(&device.to_string())
            .is_none(),
        "accepted QUIC is not enrollment"
    );
    assert_eq!(
        device_session.request(enroll(Some(&invite), 2)).await?["type"],
        "reply"
    );
    // The ONLY successful device request is enrollment: no health probe, direct
    // Service::attach, or raw accepted-connection dispatch may make it eligible.
    let (first_token, _) = router
        .service()
        .gateway_session(&device.to_string())
        .ok_or("idle enrollment did not attach")?;
    let first_pin = router.service().pin_gateway_session(&device.to_string())?;
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let control = coglet_llm::pool_http::Control {
        deadline: std::time::Instant::now() + Duration::from_secs(30),
        cancelled: &cancelled,
    };
    assert!(first_pin.try_with_current(&control, || Ok(())).is_ok());
    let state_lock = StateLock::acquire(router.state_path())?;
    let socket = OperatorSocket::bind_locked(&state_lock).await?;
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let operator = tokio::spawn(server::serve(socket, router.service().clone(), 16, async {
        let _ = stopped.await;
    }));
    let request = json!({"version":"local-1","operation_id":"71".repeat(16),"op":"status", "timeout_ms":10000,
        "params":{"device":device.to_string(),"target":target}});
    let observed =
        tokio::time::timeout(Duration::from_secs(15), call(router.state_path(), &request))
            .await??;
    assert_eq!(
        observed["error"],
        Value::Null,
        "{implementation}: {observed}"
    );
    assert_eq!(
        observed["receipt"]["state"], "applied",
        "{implementation}: {observed}"
    );
    // Independent sole-Store reopen: inspect exact original child and observed
    // result rather than trusting only the socket's terminal state.
    let db = rusqlite::Connection::open(router.state_path().join("kernel.db"))?;
    let progress: String = db.query_row(
        "SELECT progress FROM operator_sagas WHERE uid=?1 AND id=?2",
        rusqlite::params![uid, "71".repeat(16)],
        |row| row.get(0),
    )?;
    let progress: Value = serde_json::from_str(&progress)?;
    let child = &progress["children"][0];
    assert_eq!(progress["children"].as_array().unwrap().len(), 1);
    assert_eq!(child["method"], "hub.status");
    assert_eq!(child["target"], target);
    assert_eq!(child["context"], json!({"actor":actor}));
    assert!(child["context"].get("ticket").is_none());
    assert_eq!(
        progress["outcomes"][0]["observation"],
        json!({"state":"stopped", "live_tree":null, "generation":null,
            "step":0, "pending":0, "error":null})
    );
    assert_eq!(
        call(router.state_path(), &request).await?,
        observed,
        "original local ID retry"
    );
    drop(db);
    // Reconnect uses the same endpoint identity but a distinct connection token.
    // Closing the old stream must not retire the new Service selection.
    let newer = Session::new(
        endpoint.connect(router.addr(), ALPN).await?,
        device,
        Role::Device,
    )?;
    let newer_serving = tokio::spawn({
        let session = newer.clone();
        async move {
            // No reverse request is sent on this connection in this lifecycle check.
            session.serve(Arc::new(Refuse)).await
        }
    });
    assert_eq!(newer.request(enroll(None, 3)).await?["type"], "reply");
    let (new_token, _) = router
        .service()
        .gateway_session(&device.to_string())
        .ok_or("reconnect not selected")?;
    assert!(new_token > first_token);
    let control = coglet_llm::pool_http::Control {
        deadline: std::time::Instant::now() + Duration::from_secs(2),
        cancelled: &cancelled,
    };
    assert!(
        router
            .service()
            .pin_gateway_session(&device.to_string())?
            .try_with_current(&control, || Ok(()))
            .is_ok()
    );
    assert!(first_pin.try_with_current(&control, || Ok(())).is_err());
    router.service().detach(device, first_token);
    assert_eq!(
        router
            .service()
            .gateway_session(&device.to_string())
            .unwrap()
            .0,
        new_token
    );
    let mut retired = router.retirements();
    first_connection.close(0u32.into(), b"old connection teardown");
    tokio::time::timeout(Duration::from_secs(5), serving)
        .await??
        .ok();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if *retired.borrow_and_update() == Some((device, first_token)) {
                break;
            }
            retired.changed().await?;
        }
        Ok::<_, Error>(())
    })
    .await??;
    assert_eq!(
        router
            .service()
            .gateway_session(&device.to_string())
            .unwrap()
            .0,
        new_token,
        "actual old listener teardown must not detach replacement"
    );
    let _ = stop.send(());
    tokio::time::timeout(Duration::from_secs(5), operator).await???;
    endpoint.close().await;
    tokio::time::timeout(Duration::from_secs(5), newer_serving)
        .await??
        .ok();
    tokio::time::timeout(Duration::from_secs(5), async {
        while router
            .service()
            .gateway_session(&device.to_string())
            .is_some()
        {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    router.close().await?;
    Ok(())
}

// No synthetic success on a new connection used only for enrollment teardown.
struct Refuse;
impl coglet_proto::transport::OperationHandler for Refuse {
    fn handle<'a>(
        &'a self,
        _: coglet_proto::transport::RequestContext,
        request: Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            json!({"type":"error","correlation_id":request["correlation_id"],
            "error":{"code":"permission_denied","message":"no reverse operations expected","retryable":false,"details":{}}})
        })
    }
}
