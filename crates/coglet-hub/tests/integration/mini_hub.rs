#![cfg(unix)]
use coglet_hub::{
    Kernel,
    operator::{
        server,
        service::{GrantPolicy, Provisioning, Service},
        socket::{OperatorSocket, StateLock},
    },
    private_rows::PrivateRows,
};
use coglet_proto::{
    authority::Grant,
    transport::{ALPN, OperationHandler, RequestContext, Role, Session},
};
use iroh::{Endpoint, EndpointAddr, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    future::Future,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type Error = Box<dyn std::error::Error + Send + Sync>;

async fn op_call(root: &Path, request: &Value) -> Result<Value, Error> {
    let mut stream = tokio::net::UnixStream::connect(root.join("operator.sock")).await?;
    let bytes = serde_json::to_vec(request)?;
    stream.write_u32(bytes.len().try_into()?).await?;
    stream.write_all(&bytes).await?;
    let len = stream.read_u32().await?;
    assert!(len <= 1_048_576);
    let mut buf = vec![0; len as usize];
    stream.read_exact(&mut buf).await?;
    Ok(serde_json::from_slice(&buf)?)
}

struct EchoCommandHandler;
impl OperationHandler for EchoCommandHandler {
    fn handle<'a>(
        &'a self,
        _context: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let id = request["correlation_id"].clone();
            if request["method"] == "device.command" {
                if request["params"]["command"] == "pod.sleep" {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                return json!({
                    "type": "reply",
                    "correlation_id": id,
                    "result": {
                        "ok": true,
                        "data": {
                            "echo_command": request["params"]["command"],
                            "args": request["params"]["args"],
                        },
                        "error": null
                    }
                });
            }
            json!({
                "type": "error",
                "correlation_id": id,
                "error": {"code": "permission_denied", "message": "unsupported", "retryable": false}
            })
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn device_register_dispatch_list_and_revoke_lifecycle() -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    let lock = StateLock::acquire(root.path())?;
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
    let kernel = Kernel::open(root.path(), hub_ep.id(), Arc::new(move || Some(now + 1)))?;
    let uid = unsafe { libc::geteuid() };
    let provisioning = Provisioning {
        uid,
        actor: format!("hub:{}", hub_ep.id()),
        operations: vec![
            "device.dispatch".into(),
            "device.list".into(),
            "peer.policy.set".into(),
        ],
        max_window_ms: 60_000,
        memory_sources: vec![],
        grants: vec![GrantPolicy {
            peer: dev_ep.id().to_string(),
            method: "device.register".into(),
            target: None,
            max_expires_unix_s: now + 3600,
        }],
    };
    let service = Arc::new(Service::new(kernel.clone(), uid, provisioning)?);
    let socket = OperatorSocket::bind_locked(&lock).await?;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let saga_task = tokio::spawn(service.clone().run());
    let op_task = tokio::spawn(server::serve(socket, service.clone(), 32, async {
        let _ = stop_rx.await;
    }));

    // Policy restricts peer to role="pod", node_id="echo-1", browser_allowed=false.
    let policy_resp = op_call(
        root.path(),
        &json!({
            "version": "local-1",
            "operation_id": "01".repeat(16),
            "op": "peer.policy.set",
            "timeout_ms": 5000,
            "params": {
                "peer": dev_ep.id().to_string(),
                "role": "pod",
                "node_id": "echo-1",
                "browser_allowed": false
            }
        }),
    )
    .await?;
    assert_eq!(policy_resp["receipt"]["state"], "applied");

    // Pre-enroll peer with device.register grant so it can enroll with invite: null.
    assert!(
        kernel
            .pre_enroll(
                dev_ep.id(),
                vec![Grant {
                    method: "device.register".into(),
                    target: None,
                    generation: 1,
                    expires: now + 3600,
                }],
            )
            .await?
    );

    let accept_task = tokio::spawn({
        let kernel = kernel.clone();
        let service = service.clone();
        let hub_ep = hub_ep.clone();
        let hub_id = hub_ep.id();
        async move {
            let incoming = hub_ep.accept().await.unwrap();
            let conn = incoming.await.unwrap();
            let session = Session::new(conn, hub_id, Role::Hub).unwrap();
            let token = kernel.transport_connected(session.peer()).await.unwrap();
            let _ = session
                .clone()
                .serve(service.connection(session, token))
                .await;
        }
    });

    let dev_conn = dev_ep
        .connect(
            EndpointAddr::new(hub_ep.id()).with_ip_addr(*hub_ep.bound_sockets().first().unwrap()),
            ALPN,
        )
        .await?;
    let dev_session = Session::new(dev_conn, dev_ep.id(), Role::Device)?;
    let _responder = tokio::spawn(dev_session.clone().serve(Arc::new(EchoCommandHandler)));

    let enroll = dev_session
        .request(json!({
            "method": "hub.enroll",
            "target": null,
            "correlation_id": "02".repeat(16),
            "timeout_ms": 2000,
            "params": {"offer": {"versions": ["2.0"]}, "invite": null}
        }))
        .await?;
    assert_eq!(enroll["type"], "reply");

    // Attempting to escalate role to "client" is denied by peer_policies.
    let bad_reg = dev_session
        .request(json!({
            "method": "device.register",
            "target": null,
            "correlation_id": "03".repeat(16),
            "timeout_ms": 2000,
            "params": {
                "node_id": "echo-1",
                "role": "client",
                "name": "EchoEar",
                "capabilities": ["audio.stream"],
                "metadata": {}
            }
        }))
        .await?;
    assert_eq!(bad_reg["type"], "error");
    assert_eq!(bad_reg["error"]["code"], "permission_denied");

    // Valid pod registration succeeds.
    let good_reg = dev_session
        .request(json!({
            "method": "device.register",
            "target": null,
            "correlation_id": "04".repeat(16),
            "timeout_ms": 2000,
            "params": {
                "node_id": "echo-1",
                "role": "pod",
                "name": "EchoEar",
                "capabilities": ["audio.stream"],
                "metadata": {"room": "kitchen"}
            }
        }))
        .await?;
    assert_eq!(good_reg["type"], "reply");
    assert_eq!(good_reg["result"]["node_id"], "echo-1");

    // device.list shows connected=true.
    let list_resp = op_call(
        root.path(),
        &json!({
            "version": "local-1",
            "operation_id": "05".repeat(16),
            "op": "device.list",
            "timeout_ms": 2000,
            "params": {}
        }),
    )
    .await?;
    assert_eq!(list_resp["receipt"]["state"], "applied");
    let devices = list_resp["result"]["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0]["node_id"], "echo-1");
    assert_eq!(devices[0]["connected"], true);

    // device.dispatch sends device.command over QUIC and does NOT persist to operator_operations.
    let dispatch_resp = op_call(
        root.path(),
        &json!({
            "version": "local-1",
            "operation_id": "06".repeat(16),
            "op": "device.dispatch",
            "timeout_ms": 5000,
            "params": {
                "peer": dev_ep.id().to_string(),
                "command": "pod.ping",
                "args": {"hello": "world"}
            }
        }),
    )
    .await?;
    assert_eq!(dispatch_resp["receipt"]["state"], "applied");
    assert_eq!(dispatch_resp["result"]["ok"], true);
    assert_eq!(dispatch_resp["result"]["data"]["echo_command"], "pod.ping");

    let db = rusqlite::Connection::open(root.path().join("kernel.db"))?;
    let persisted_ops: i64 =
        db.query_row("SELECT COUNT(*) FROM operator_operations", [], |r| r.get(0))?;
    assert_eq!(persisted_ops, 0);

    // Expired grants on already-enrolled peers are skipped cleanly without failing.
    assert!(
        kernel
            .sync_enrolled_peer_grants(
                dev_ep.id(),
                vec![Grant {
                    method: "hub.realtime_token".into(),
                    target: None,
                    generation: 2,
                    expires: now,
                }],
            )
            .await?
    );

    // Deadline expiry returns structured error response instead of EOF.
    let timeout_resp = op_call(
        root.path(),
        &json!({
            "version": "local-1",
            "operation_id": "08".repeat(16),
            "op": "device.dispatch",
            "timeout_ms": 50,
            "params": {
                "peer": dev_ep.id().to_string(),
                "command": "pod.sleep",
                "args": {}
            }
        }),
    )
    .await?;
    if timeout_resp["receipt"].is_null() {
        assert_eq!(timeout_resp["error"]["code"], "unavailable");
        assert_eq!(timeout_resp["error"]["retryable"], false);
    } else {
        assert_eq!(timeout_resp["receipt"]["state"], "failed");
        assert_eq!(timeout_resp["receipt"]["error"]["code"], "unavailable");
        assert_eq!(timeout_resp["receipt"]["error"]["retryable"], false);
        assert!(timeout_resp["error"].is_null());
    }

    // Direct Reply::Async outer-deadline path returns structured timeout_response cleanly.
    let direct_timeout = coglet_hub::operator::server::Reply::Async {
        future: Box::pin(std::future::pending()),
        timeout_response: json!({
            "version": "local-1",
            "operation_id": "09".repeat(16),
            "op": "device.dispatch",
            "receipt": null,
            "result": null,
            "error": {"code": "unavailable", "message": "deadline exceeded", "retryable": false}
        }),
    }
    .response(tokio::time::Instant::now() + Duration::from_millis(10))
    .await?;
    assert!(direct_timeout["receipt"].is_null());
    assert_eq!(direct_timeout["error"]["code"], "unavailable");
    assert_eq!(direct_timeout["error"]["retryable"], false);

    // Revoking peer immediately closes active session and blocks further dispatch.
    kernel.revoke_peer(dev_ep.id()).await?;
    service.evict_revoked();
    let denied_dispatch = op_call(
        root.path(),
        &json!({
            "version": "local-1",
            "operation_id": "07".repeat(16),
            "op": "device.dispatch",
            "timeout_ms": 2000,
            "params": {
                "peer": dev_ep.id().to_string(),
                "command": "pod.ping",
                "args": {}
            }
        }),
    )
    .await?;
    assert_eq!(denied_dispatch["receipt"]["state"], "failed");
    assert_eq!(
        denied_dispatch["receipt"]["error"]["code"],
        "permission_denied"
    );
    assert!(denied_dispatch["error"].is_null());

    let _ = stop_tx.send(());
    op_task.await??;
    saga_task.abort();
    accept_task.abort();
    dev_ep.close().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_rows_get_and_put_via_operator_socket() -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    let lock = StateLock::acquire(root.path())?;
    let hub_id = SecretKey::generate().public();
    let kernel = Kernel::open(root.path(), hub_id, Arc::new(|| Some(1_800_000_000)))?;
    let rows = Arc::new(PrivateRows::open([
        ("mail".to_owned(), root.path().join("mail.sqlite")),
        ("person".to_owned(), root.path().join("person.sqlite")),
    ])?);
    let uid = unsafe { libc::geteuid() };
    let provisioning = Provisioning {
        uid,
        actor: format!("hub:{hub_id}"),
        operations: vec!["private_row.get".into(), "private_row.put".into()],
        max_window_ms: 1000,
        memory_sources: vec![],
        grants: vec![],
    };
    let service = Arc::new(Service::new(kernel, uid, provisioning)?.with_private_rows(rows));
    let socket = OperatorSocket::bind_locked(&lock).await?;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let op_task = tokio::spawn(server::serve(socket, service, 16, async {
        let _ = stop_rx.await;
    }));

    let put = op_call(
        root.path(),
        &json!({
            "version": "local-1",
            "operation_id": "11".repeat(16),
            "op": "private_row.put",
            "timeout_ms": 2000,
            "params": {"store": "mail", "id": "msg-1", "value": "{\"subject\":\"hi\"}"}
        }),
    )
    .await?;
    assert_eq!(put["receipt"]["state"], "applied");

    let get = op_call(
        root.path(),
        &json!({
            "version": "local-1",
            "operation_id": "12".repeat(16),
            "op": "private_row.get",
            "timeout_ms": 2000,
            "params": {"store": "mail", "id": "msg-1"}
        }),
    )
    .await?;
    assert_eq!(get["receipt"]["state"], "applied");
    assert_eq!(get["result"]["value"], "{\"subject\":\"hi\"}");

    // Unconfigured store fails cleanly.
    let missing = op_call(
        root.path(),
        &json!({
            "version": "local-1",
            "operation_id": "13".repeat(16),
            "op": "private_row.get",
            "timeout_ms": 2000,
            "params": {"store": "health", "id": "h-1"}
        }),
    )
    .await?;
    assert_eq!(missing["receipt"]["state"], "failed");

    let _ = stop_tx.send(());
    op_task.await??;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn coglet_hub_binary_emits_ticket_and_enforces_alpn_proxy_roles() -> Result<(), Error> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("hub");
    let socks = dir.path().join("socks");
    std::fs::create_dir_all(&socks)?;
    let video_sock = socks.join("video.sock");
    let browser_sock = socks.join("browser.sock");
    let video_listener = tokio::net::UnixListener::bind(&video_sock)?;
    let _browser_listener = tokio::net::UnixListener::bind(&browser_sock)?;

    let dev_key = SecretKey::generate();
    let dev_id = dev_key.public();
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let ticket_path = dir.path().join("endpoint.ticket");
    let config_path = dir.path().join("hub.json");
    let config = json!({
        "discovery": "minimal",
        "ticket_path": ticket_path,
        "alpn_proxies": [
            {
                "alpn": "babybear/video/1",
                "socket": video_sock,
                "allowed_roles": ["pod", "client"],
                "require_browser_allowed": false
            },
            {
                "alpn": "babybear/browser/1",
                "socket": browser_sock,
                "allowed_roles": ["client"],
                "require_browser_allowed": true
            }
        ],
        "peers": [
            {
                "device": dev_id.to_string(),
                "pre_enroll": true,
                "role": "pod",
                "node_id": "pod-cam",
                "browser_allowed": false,
                "grants": [
                    {"method": "device.register", "target": null, "generation": 1, "expires": now + 3600}
                ]
            }
        ]
    });
    std::fs::write(&config_path, serde_json::to_vec(&config)?)?;
    std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600))?;

    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let mut child = ChildGuard(
        std::process::Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
            .args([
                "serve",
                root.to_str().unwrap(),
                config_path.to_str().unwrap(),
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()?,
    );

    let stdout = child.0.stdout.take().unwrap();
    let mut read_task = tokio::task::spawn_blocking(move || {
        let mut reader = std::io::BufReader::new(stdout);
        let mut line = String::new();
        std::io::BufRead::read_line(&mut reader, &mut line)?;
        Ok::<String, std::io::Error>(line)
    });
    let line = match tokio::time::timeout(Duration::from_secs(10), &mut read_task).await {
        Ok(res) => res??,
        Err(elapsed) => {
            drop(child);
            let _ = read_task.await;
            return Err(elapsed.into());
        }
    };
    let boot: Value = serde_json::from_str(&line)?;
    let ticket_str = boot["ticket"].as_str().unwrap();
    assert_eq!(std::fs::read_to_string(&ticket_path)?, ticket_str);
    let parsed: iroh_tickets::endpoint::EndpointTicket = ticket_str.parse()?;

    let dev_ep = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .secret_key(dev_key)
        .bind()
        .await?;

    // Pod is allowed on babybear/video/1 and receives type=32 PEER preamble on video_sock.
    let video_conn = dev_ep
        .connect(parsed.endpoint_addr().clone(), b"babybear/video/1")
        .await?;
    let (mut q_send, mut q_recv) = video_conn.open_bi().await?;
    q_send.write_all(b"ping").await?;
    q_send.finish()?;

    let (mut u_stream, _) =
        tokio::time::timeout(Duration::from_secs(5), video_listener.accept()).await??;
    let frame_len = u_stream.read_u32().await? as usize;
    let mut frame = vec![0u8; frame_len];
    u_stream.read_exact(&mut frame).await?;
    assert_eq!(frame[0], 32);
    let preamble: Value = serde_json::from_slice(&frame[1..])?;
    assert_eq!(preamble["node"], "pod-cam");
    assert_eq!(preamble["role"], "pod");

    let mut ping_buf = [0u8; 4];
    u_stream.read_exact(&mut ping_buf).await?;
    assert_eq!(&ping_buf, b"ping");
    u_stream.write_all(b"pong").await?;
    u_stream.shutdown().await?;
    let pong_buf = q_recv.read_to_end(1024).await?;
    assert_eq!(pong_buf, b"pong");
    video_conn.close(0u32.into(), b"done");

    // Closing QUIC while an upstream Unix socket remains open/idle cancels proxy task promptly (EOF on upstream).
    let idle_conn = dev_ep
        .connect(parsed.endpoint_addr().clone(), b"babybear/video/1")
        .await?;
    let (mut idle_send, _idle_recv) = idle_conn.open_bi().await?;
    idle_send.write_all(b"h").await?;
    let (mut idle_unix, _) =
        tokio::time::timeout(Duration::from_secs(5), video_listener.accept()).await??;
    let idle_len = idle_unix.read_u32().await? as usize;
    let mut idle_frame = vec![0u8; idle_len];
    idle_unix.read_exact(&mut idle_frame).await?;
    let mut first = [0u8; 1];
    idle_unix.read_exact(&mut first).await?;
    idle_conn.close(0u32.into(), b"abrupt drop");
    let eof = tokio::time::timeout(Duration::from_secs(2), idle_unix.read(&mut first)).await??;
    assert_eq!(eof, 0);

    // Same pod peer is refused on babybear/browser/1.
    let browser_conn = dev_ep
        .connect(parsed.endpoint_addr().clone(), b"babybear/browser/1")
        .await?;
    let closed = tokio::time::timeout(Duration::from_secs(5), browser_conn.closed()).await?;
    let _ = closed;

    dev_ep.close().await;
    drop(child);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peer_policy_matches_uuid_case_insensitively_only_for_uuids() -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    let hub_ep = Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let dev_ep = Endpoint::builder(presets::Minimal)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let non_uuid_ep = Endpoint::builder(presets::Minimal)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let kernel = Kernel::open(root.path(), hub_ep.id(), Arc::new(move || Some(now + 1)))?;
    let lower_uuid = "04b64fe4-f0e7-4ad7-8a4e-da01f77b9cf2";
    let upper_uuid = "04B64FE4-F0E7-4AD7-8A4E-DA01F77B9CF2";
    kernel
        .set_peer_policy(
            dev_ep.id(),
            Some("pod".into()),
            Some(lower_uuid.into()),
            false,
        )
        .await?;
    kernel
        .set_peer_policy(
            non_uuid_ep.id(),
            Some("pod".into()),
            Some("Pod-A".into()),
            false,
        )
        .await?;
    let grant = vec![Grant {
        method: "device.register".into(),
        target: None,
        generation: 1,
        expires: now + 3600,
    }];
    assert!(kernel.pre_enroll(dev_ep.id(), grant.clone()).await?);
    assert!(kernel.pre_enroll(non_uuid_ep.id(), grant).await?);

    let service = Arc::new(Service::new(
        kernel.clone(),
        unsafe { libc::geteuid() },
        Provisioning {
            uid: unsafe { libc::geteuid() },
            actor: format!("hub:{}", hub_ep.id()),
            operations: vec!["device.list".into()],
            max_window_ms: 60_000,
            memory_sources: vec![],
            grants: vec![],
        },
    )?);
    let hub_addr = hub_ep.addr();
    let accept_task = tokio::spawn({
        let kernel = kernel.clone();
        let service = service.clone();
        let hub_ep = hub_ep.clone();
        let hub_id = hub_ep.id();
        async move {
            for _ in 0..2 {
                let incoming = hub_ep.accept().await.unwrap();
                let conn = incoming.await.unwrap();
                let session = Session::new(conn, hub_id, Role::Hub).unwrap();
                let token = kernel.transport_connected(session.peer()).await.unwrap();
                let s = service.clone();
                tokio::spawn(async move {
                    let _ = session.clone().serve(s.connection(session, token)).await;
                });
            }
        }
    });

    for (ep, nid, expect_ok) in [(&dev_ep, upper_uuid, true), (&non_uuid_ep, "pod-a", false)] {
        let conn = ep.connect(hub_addr.clone(), ALPN).await?;
        let sess = Session::new(conn, ep.id(), Role::Device)?;
        let _srv = tokio::spawn(sess.clone().serve(Arc::new(EchoCommandHandler)));
        let enroll = sess
            .request(json!({
                "method": "hub.enroll", "target": null, "correlation_id": "11".repeat(16),
                "timeout_ms": 2000, "params": {"offer": {"versions": ["2.0"]}, "invite": null}
            }))
            .await?;
        assert_eq!(enroll["type"], "reply");
        let reg = sess
            .request(json!({
                "method": "device.register", "target": null, "correlation_id": "12".repeat(16),
                "timeout_ms": 2000,
                "params": {"node_id": nid, "role": "pod", "name": "TestPod", "capabilities": [], "metadata": {}}
            }))
            .await?;
        if expect_ok {
            assert_eq!(reg["type"], "reply");
            assert_eq!(reg["result"]["node_id"], upper_uuid);
            let auth = kernel
                .authorize_alpn_proxy(ep.id(), &["pod".into()], false)
                .await?;
            assert_eq!(auth.node_id, upper_uuid);
        } else {
            assert_eq!(reg["type"], "error");
            assert_eq!(reg["error"]["code"], "permission_denied");
        }
    }

    accept_task.abort();
    dev_ep.close().await;
    non_uuid_ep.close().await;
    hub_ep.close().await;
    Ok(())
}

#[test]
fn private_rows_enforces_private_permissions_and_rejects_symlinks() -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    let rows_dir = root.path().join("rows");
    let mail_db = rows_dir.join("mail.sqlite");
    let rows = PrivateRows::open([("mail".to_owned(), mail_db.clone())])?;
    rows.put("mail", "k1", "{\"ok\":true}")?;
    drop(rows);

    assert_eq!(
        std::fs::metadata(&rows_dir)?.permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::metadata(&mail_db)?.permissions().mode() & 0o777,
        0o600
    );

    // Existing overly permissive file is tightened back to 0o600 on reopen.
    std::fs::set_permissions(&mail_db, std::fs::Permissions::from_mode(0o644))?;
    let _rows2 = PrivateRows::open([("mail".to_owned(), mail_db.clone())])?;
    assert_eq!(
        std::fs::metadata(&mail_db)?.permissions().mode() & 0o777,
        0o600
    );

    // Symlink target is rejected fail-closed.
    let link_target = rows_dir.join("real.sqlite");
    std::fs::write(&link_target, b"")?;
    let symlink_db = rows_dir.join("person.sqlite");
    std::os::unix::fs::symlink(&link_target, &symlink_db)?;
    assert!(matches!(
        PrivateRows::open([("person".to_owned(), symlink_db)]),
        Err(coglet_hub::Error::Invalid)
    ));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn alpn_proxy_terminates_on_live_policy_denial() -> Result<(), Error> {
    let conv_alpn = std::str::from_utf8(coglet_proto::conversation::ALPN)?.to_owned();
    assert!(
        coglet_hub::proxy::validate_proxies(&[coglet_hub::proxy::AlpnProxyConfig {
            alpn: conv_alpn,
            socket: PathBuf::from("/tmp/unused.sock"),
            allowed_roles: vec!["client".into()],
            require_browser_allowed: true,
            preamble_type: 32,
        }])
        .is_err()
    );

    let root = tempfile::tempdir()?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    let _lock = StateLock::acquire(root.path())?;
    let hub_ep = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .alpns(vec![ALPN.to_vec(), b"test/browser/1".to_vec()])
        .bind()
        .await?;
    let client_ep = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .bind()
        .await?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let kernel = Kernel::open(root.path(), hub_ep.id(), Arc::new(move || Some(now)))?;
    kernel
        .set_peer_policy(
            client_ep.id(),
            Some("client".into()),
            Some("cli-1".into()),
            true,
        )
        .await?;
    assert!(kernel.pre_enroll(client_ep.id(), vec![]).await?);

    let sock_path = root.path().join("upstream.sock");
    let listener = tokio::net::UnixListener::bind(&sock_path)?;
    let proxy_cfg = Arc::new(coglet_hub::proxy::AlpnProxyConfig {
        alpn: "test/browser/1".into(),
        socket: sock_path,
        allowed_roles: vec!["client".into()],
        require_browser_allowed: true,
        preamble_type: 32,
    });
    let hub_addr = hub_ep.addr();

    let accept_task = tokio::spawn({
        let hub_ep = hub_ep.clone();
        let kernel = kernel.clone();
        let proxy_cfg = proxy_cfg.clone();
        async move {
            let incoming = hub_ep.accept().await.unwrap();
            let conn = incoming.await.unwrap();
            coglet_hub::proxy::proxy_alpn_connection(conn, &kernel, &proxy_cfg).await;
        }
    });
    let (upstream_ready_tx, upstream_ready_rx) = tokio::sync::oneshot::channel();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let frame_len = stream.read_u32().await.unwrap();
        let mut frame = vec![0u8; frame_len as usize];
        stream.read_exact(&mut frame).await.unwrap();
        assert_eq!(frame[0], 32);
        let _ = upstream_ready_tx.send(());
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let conn = tokio::time::timeout(
        Duration::from_secs(3),
        client_ep.connect(hub_addr, b"test/browser/1"),
    )
    .await??;
    let (mut send, _recv) = conn.open_bi().await?;
    send.write_all(b"ping").await?;
    tokio::time::timeout(Duration::from_secs(2), upstream_ready_rx).await??;

    // Live peer.policy.set revoking browser_allowed closes the active stream promptly.
    kernel
        .set_peer_policy(
            client_ep.id(),
            Some("client".into()),
            Some("cli-1".into()),
            false,
        )
        .await?;
    tokio::time::timeout(Duration::from_millis(500), conn.closed()).await?;

    upstream_task.abort();
    tokio::time::timeout(Duration::from_secs(2), accept_task).await??;
    tokio::time::timeout(Duration::from_secs(2), client_ep.close()).await?;
    tokio::time::timeout(Duration::from_secs(2), hub_ep.close()).await?;
    Ok(())
}
