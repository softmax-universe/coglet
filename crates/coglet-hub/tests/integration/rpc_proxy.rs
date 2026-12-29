#![cfg(unix)]
#[path = "rpc_proxy/fresh_peer.rs"]
mod fresh_peer;
#[path = "rpc_proxy/peer_revoke.rs"]
mod peer_revoke;
use coglet_hub::{Kernel, operator::service::Service, rpc_proxy::RpcProxyConfig};
use coglet_proto::{
    authority::Grant,
    transport::{ALPN, Role, Session},
};
use iroh::{Endpoint, EndpointAddr, endpoint::presets};
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
};

type Error = Box<dyn std::error::Error + Send + Sync>;

async fn spawn_rpc_server(
    socket_path: &Path,
    calls: Arc<AtomicUsize>,
    handler: impl Fn(Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = Value> + Send>>
    + Send
    + Sync
    + 'static,
) -> Result<tokio::task::JoinHandle<()>, Error> {
    let listener = UnixListener::bind(socket_path)?;
    let handler = Arc::new(handler);
    Ok(tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            calls.fetch_add(1, Ordering::SeqCst);
            let handler = handler.clone();
            tokio::spawn(async move {
                let Ok(len) = stream.read_u32().await else {
                    return;
                };
                let mut buf = vec![0u8; len as usize];
                if stream.read_exact(&mut buf).await.is_err() {
                    return;
                }
                let Ok(req) = serde_json::from_slice::<Value>(&buf) else {
                    return;
                };
                let resp = handler(req).await;
                let Ok(bytes) = serde_json::to_vec(&resp) else {
                    return;
                };
                let _ = stream.write_u32(bytes.len() as u32).await;
                let _ = stream.write_all(&bytes).await;
                let _ = stream.flush().await;
            });
        }
    }))
}

async fn connect_and_enroll(hub_ep: &Endpoint, dev_ep: &Endpoint) -> Result<Session, Error> {
    let conn = dev_ep
        .connect(
            EndpointAddr::new(hub_ep.id()).with_ip_addr(*hub_ep.bound_sockets().first().unwrap()),
            ALPN,
        )
        .await?;
    let session = Session::new(conn, dev_ep.id(), Role::Device)?;
    let enroll = session
        .request(json!({
            "method": "hub.enroll",
            "target": null,
            "correlation_id": "01".repeat(16),
            "timeout_ms": 2000,
            "params": {"offer": {"versions": ["2.0"]}, "invite": null}
        }))
        .await?;
    assert_eq!(enroll["type"], "reply", "enroll failed: {enroll}");
    Ok(session)
}

fn spawn_hub_accept_loop(
    hub_ep: Endpoint,
    kernel: Kernel,
    service: Arc<Service>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let hub_id = hub_ep.id();
        while let Some(incoming) = hub_ep.accept().await {
            let kernel = kernel.clone();
            let service = service.clone();
            tokio::spawn(async move {
                if let Ok(conn) = incoming.await
                    && let Ok(session) = Session::new(conn, hub_id, Role::Hub)
                    && let Ok(token) = kernel.transport_connected(session.peer()).await
                {
                    let _ = session
                        .clone()
                        .serve(service.connection(session, token))
                        .await;
                }
            });
        }
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_rpc_forwards_authenticated_call_and_structured_errors() -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    let sock_path = root.path().join("rpc.sock");

    let calls = Arc::new(AtomicUsize::new(0));
    let _server = spawn_rpc_server(&sock_path, calls.clone(), |req| {
        Box::pin(async move {
            match req["op"].as_str() {
                Some("demo.echo") => json!({
                    "ok": true,
                    "result": {
                        "peer": req["peer"],
                        "node_id": req["node_id"],
                        "role": req["role"],
                        "name": req["name"],
                        "correlation_id": req["correlation_id"],
                        "op": req["op"],
                        "args": req["args"],
                    }
                }),
                Some("demo.missing") => json!({
                    "ok": false,
                    "error": {
                        "code": "not_found",
                        "message": "item missing",
                        "retryable": false,
                        "details": {"op": "demo.missing"}
                    }
                }),
                _ => json!({
                    "ok": false,
                    "error": {"code": "invalid_argument", "message": "unknown op"}
                }),
            }
        })
    })
    .await?;

    let hub_ep = Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let dev_ep = Endpoint::builder(presets::Minimal)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let kernel = Kernel::open(root.path(), hub_ep.id(), Arc::new(move || Some(now + 1)))?
        .with_rpc_proxy(RpcProxyConfig {
            socket: sock_path,
            timeout_ms: 5000,
            max_bytes: 65536,
            allowed_roles: vec![],
        })?;
    kernel
        .set_peer_policy(dev_ep.id(), Some("pod".into()), Some("pod-1".into()), false)
        .await?;
    kernel
        .pre_enroll(
            dev_ep.id(),
            vec![
                Grant {
                    method: "device.register".into(),
                    target: None,
                    generation: 1,
                    expires: now + 3600,
                },
                Grant {
                    method: "hub.rpc".into(),
                    target: None,
                    generation: 1,
                    expires: now + 3600,
                },
            ],
        )
        .await?;

    let service = Arc::new(Service::unprovisioned(kernel.clone()));
    let accept = spawn_hub_accept_loop(hub_ep.clone(), kernel.clone(), service);
    let session = connect_and_enroll(&hub_ep, &dev_ep).await?;

    // Register device so name/role/node_id are populated.
    let reg = session
        .request(json!({
            "method": "device.register",
            "target": null,
            "correlation_id": "02".repeat(16),
            "timeout_ms": 2000,
            "params": {
                "node_id": "pod-1",
                "role": "pod",
                "name": "Living Room",
                "capabilities": [],
                "metadata": {}
            }
        }))
        .await?;
    assert_eq!(reg["type"], "reply");

    // 1. Authorized hub.rpc call with args.
    let corr = "03".repeat(16);
    let reply = session
        .request(json!({
            "method": "hub.rpc",
            "target": null,
            "correlation_id": corr,
            "timeout_ms": 2000,
            "params": {
                "op": "demo.echo",
                "args": {"k": "v", "n": 7}
            }
        }))
        .await?;
    assert_eq!(reply["type"], "reply", "reply: {reply}");
    assert_eq!(reply["result"]["peer"], dev_ep.id().to_string());
    assert_eq!(reply["result"]["node_id"], "pod-1");
    assert_eq!(reply["result"]["role"], "pod");
    assert_eq!(reply["result"]["name"], "Living Room");
    assert_eq!(reply["result"]["correlation_id"], corr);
    assert_eq!(reply["result"]["op"], "demo.echo");
    assert_eq!(reply["result"]["args"], json!({"k": "v", "n": 7}));

    // 2. Authorized hub.rpc call with omitted args defaults to {}.
    let reply_no_args = session
        .request(json!({
            "method": "hub.rpc",
            "target": null,
            "correlation_id": "04".repeat(16),
            "timeout_ms": 2000,
            "params": {"op": "demo.echo"}
        }))
        .await?;
    assert_eq!(reply_no_args["type"], "reply");
    assert_eq!(reply_no_args["result"]["args"], json!({}));

    // 3. Structured upstream error maps to hub-failure frame.
    let err_reply = session
        .request(json!({
            "method": "hub.rpc",
            "target": null,
            "correlation_id": "05".repeat(16),
            "timeout_ms": 2000,
            "params": {"op": "demo.missing", "args": {}}
        }))
        .await?;
    assert_eq!(err_reply["type"], "error");
    assert_eq!(err_reply["error"]["code"], "not_found");
    assert_eq!(err_reply["error"]["message"], "item missing");
    assert_eq!(err_reply["error"]["details"]["op"], "demo.missing");
    assert_eq!(calls.load(Ordering::SeqCst), 3);

    accept.abort();
    hub_ep.close().await;
    dev_ep.close().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_rpc_rejects_ungranted_and_revoked_peers_without_dialing_socket() -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    let sock_path = root.path().join("rpc.sock");

    let calls = Arc::new(AtomicUsize::new(0));
    let _server = spawn_rpc_server(&sock_path, calls.clone(), |_| {
        Box::pin(async { json!({"ok": true, "result": {"unexpected": true}}) })
    })
    .await?;

    let hub_ep = Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let ungranted_ep = Endpoint::builder(presets::Minimal)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let revoked_ep = Endpoint::builder(presets::Minimal)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;

    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let kernel = Kernel::open(root.path(), hub_ep.id(), Arc::new(move || Some(now + 1)))?
        .with_rpc_proxy(RpcProxyConfig {
            socket: sock_path,
            timeout_ms: 5000,
            max_bytes: 65536,
            allowed_roles: vec![],
        })?;
    kernel
        .pre_enroll(
            ungranted_ep.id(),
            vec![Grant {
                method: "device.register".into(),
                target: None,
                generation: 1,
                expires: now + 3600,
            }],
        )
        .await?;
    kernel
        .pre_enroll(
            revoked_ep.id(),
            vec![Grant {
                method: "hub.rpc".into(),
                target: None,
                generation: 1,
                expires: now + 3600,
            }],
        )
        .await?;

    let service = Arc::new(Service::unprovisioned(kernel.clone()));
    let accept = spawn_hub_accept_loop(hub_ep.clone(), kernel.clone(), service);

    let ungranted_session = connect_and_enroll(&hub_ep, &ungranted_ep).await?;
    let denied = ungranted_session
        .request(json!({
            "method": "hub.rpc",
            "target": null,
            "correlation_id": "10".repeat(16),
            "timeout_ms": 2000,
            "params": {"op": "demo.echo", "args": {}}
        }))
        .await?;
    assert_eq!(denied["type"], "error");
    assert_eq!(denied["error"]["code"], "permission_denied");

    let revoked_session = connect_and_enroll(&hub_ep, &revoked_ep).await?;
    kernel.revoke_peer(revoked_ep.id()).await?;
    let denied_revoked = revoked_session
        .request(json!({
            "method": "hub.rpc",
            "target": null,
            "correlation_id": "11".repeat(16),
            "timeout_ms": 2000,
            "params": {"op": "demo.echo", "args": {}}
        }))
        .await?;
    assert_eq!(denied_revoked["type"], "error");
    assert_eq!(denied_revoked["error"]["code"], "permission_denied");
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    accept.abort();
    hub_ep.close().await;
    ungranted_ep.close().await;
    revoked_ep.close().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_rpc_rejects_when_unconfigured() -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;

    let hub_ep = Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let granted_ep = Endpoint::builder(presets::Minimal)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let ungranted_ep = Endpoint::builder(presets::Minimal)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;

    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let kernel = Kernel::open(root.path(), hub_ep.id(), Arc::new(move || Some(now + 1)))?;
    kernel
        .pre_enroll(
            granted_ep.id(),
            vec![Grant {
                method: "hub.rpc".into(),
                target: None,
                generation: 1,
                expires: now + 3600,
            }],
        )
        .await?;
    kernel
        .pre_enroll(
            ungranted_ep.id(),
            vec![Grant {
                method: "device.register".into(),
                target: None,
                generation: 1,
                expires: now + 3600,
            }],
        )
        .await?;

    let service = Arc::new(Service::unprovisioned(kernel.clone()));
    let accept = spawn_hub_accept_loop(hub_ep.clone(), kernel.clone(), service);

    let granted_session = connect_and_enroll(&hub_ep, &granted_ep).await?;
    let unavail = granted_session
        .request(json!({
            "method": "hub.rpc",
            "target": null,
            "correlation_id": "20".repeat(16),
            "timeout_ms": 2000,
            "params": {"op": "demo.echo", "args": {}}
        }))
        .await?;
    assert_eq!(unavail["type"], "error");
    assert_eq!(unavail["error"]["code"], "unavailable");

    // Ungranted peer still gets permission_denied (no config disclosure).
    let ungranted_session = connect_and_enroll(&hub_ep, &ungranted_ep).await?;
    let denied = ungranted_session
        .request(json!({
            "method": "hub.rpc",
            "target": null,
            "correlation_id": "21".repeat(16),
            "timeout_ms": 2000,
            "params": {"op": "demo.echo", "args": {}}
        }))
        .await?;
    assert_eq!(denied["type"], "error");
    assert_eq!(denied["error"]["code"], "permission_denied");

    accept.abort();
    hub_ep.close().await;
    granted_ep.close().await;
    ungranted_ep.close().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_rpc_enforces_timeout_and_allowed_roles() -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    let sock_path = root.path().join("rpc.sock");

    let calls = Arc::new(AtomicUsize::new(0));
    let _server = spawn_rpc_server(&sock_path, calls.clone(), |_| {
        Box::pin(async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            json!({"ok": true, "result": {"slow": true}})
        })
    })
    .await?;

    let hub_ep = Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let pod_ep = Endpoint::builder(presets::Minimal)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let client_ep = Endpoint::builder(presets::Minimal)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;

    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let kernel = Kernel::open(root.path(), hub_ep.id(), Arc::new(move || Some(now + 1)))?
        .with_rpc_proxy(RpcProxyConfig {
            socket: sock_path,
            timeout_ms: 150,
            max_bytes: 65536,
            allowed_roles: vec!["pod".into()],
        })?;
    kernel
        .set_peer_policy(pod_ep.id(), Some("pod".into()), Some("pod-1".into()), false)
        .await?;
    kernel
        .set_peer_policy(
            client_ep.id(),
            Some("client".into()),
            Some("client-1".into()),
            false,
        )
        .await?;
    for peer in [pod_ep.id(), client_ep.id()] {
        kernel
            .pre_enroll(
                peer,
                vec![Grant {
                    method: "hub.rpc".into(),
                    target: None,
                    generation: 1,
                    expires: now + 3600,
                }],
            )
            .await?;
    }

    let service = Arc::new(Service::unprovisioned(kernel.clone()));
    let accept = spawn_hub_accept_loop(hub_ep.clone(), kernel.clone(), service);

    // Client role is denied by allowed_roles without touching the socket.
    let client_session = connect_and_enroll(&hub_ep, &client_ep).await?;
    let denied = client_session
        .request(json!({
            "method": "hub.rpc",
            "target": null,
            "correlation_id": "30".repeat(16),
            "timeout_ms": 2000,
            "params": {"op": "demo.slow", "args": {}}
        }))
        .await?;
    assert_eq!(denied["type"], "error");
    assert_eq!(denied["error"]["code"], "permission_denied");
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Pod role reaches the socket and times out at rpc_proxy.timeout_ms (150ms).
    let pod_session = connect_and_enroll(&hub_ep, &pod_ep).await?;
    let timed_out = pod_session
        .request(json!({
            "method": "hub.rpc",
            "target": null,
            "correlation_id": "31".repeat(16),
            "timeout_ms": 2000,
            "params": {"op": "demo.slow", "args": {}}
        }))
        .await?;
    assert_eq!(timed_out["type"], "error");
    assert_eq!(timed_out["error"]["code"], "deadline_exceeded");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    accept.abort();
    hub_ep.close().await;
    pod_ep.close().await;
    client_ep.close().await;
    Ok(())
}
