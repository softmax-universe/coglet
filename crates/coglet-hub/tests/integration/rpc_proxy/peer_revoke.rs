use super::*;
use coglet_hub::operator::{
    server,
    service::Provisioning,
    socket::{OperatorSocket, StateLock},
};
use std::os::unix::fs::MetadataExt;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_peer_revoke_evicts_authenticated_rpc_session() -> Result<(), Error> {
    let root = tempfile::tempdir()?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    let calls = Arc::new(AtomicUsize::new(0));
    let backend = spawn_rpc_server(&root.path().join("rpc.sock"), calls.clone(), |_| {
        Box::pin(async { json!({"ok":true,"result":{"echo":true}}) })
    })
    .await?;
    let hub = Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let device = Endpoint::builder(presets::Minimal)
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let kernel = Kernel::open(root.path(), hub.id(), Arc::new(move || Some(now + 1)))?
        .with_rpc_proxy(RpcProxyConfig {
            socket: root.path().join("rpc.sock"),
            timeout_ms: 1000,
            max_bytes: 65536,
            allowed_roles: vec![],
        })?;
    kernel
        .pre_enroll(
            device.id(),
            vec![Grant {
                method: "hub.rpc".into(),
                target: None,
                generation: 1,
                expires: now + 3600,
            }],
        )
        .await?;
    let uid = std::fs::metadata(root.path())?.uid();
    let provisioning: Provisioning = serde_json::from_value(json!({
        "uid":uid,"actor":format!("coglet:{}", "11".repeat(32)),
        "operations":["peer.revoke"],"max_window_ms":0,"grants":[]
    }))?;
    let service = Arc::new(Service::new(kernel.clone(), uid, provisioning)?);
    let lock = StateLock::acquire(root.path())?;
    let socket = OperatorSocket::bind_locked(&lock).await?;
    let (stop, rx) = tokio::sync::oneshot::channel();
    let operator = tokio::spawn(server::serve(socket, service.clone(), 8, async {
        let _ = rx.await;
    }));
    let accept = spawn_hub_accept_loop(hub.clone(), kernel.clone(), service.clone());
    let session = connect_and_enroll(&hub, &device).await?;
    let rpc = |id: &str| {
        json!({
            "method":"hub.rpc","target":null,"correlation_id":id.repeat(16),
            "timeout_ms":1000,"params":{"op":"demo.echo","args":{}}
        })
    };
    assert_eq!(session.request(rpc("a1")).await?["type"], "reply");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(service.gateway_session(&device.id().to_string()).is_some());

    // Exercise OS credentials, framing, validation, policy and admission through
    // the actual operator socket. No Service::run task is needed for eviction.
    let mut stream = tokio::net::UnixStream::connect(root.path().join("operator.sock")).await?;
    let request = serde_json::to_vec(&json!({
        "version":"local-1","operation_id":"a2".repeat(16),
        "op":"peer.revoke","timeout_ms":1000,"params":{"peer":device.id().to_string()}
    }))?;
    stream.write_u32(request.len() as u32).await?;
    stream.write_all(&request).await?;
    let response = tokio::time::timeout(Duration::from_secs(5), async {
        let len = stream.read_u32().await?;
        let mut bytes = vec![0; len as usize];
        stream.read_exact(&mut bytes).await?;
        Ok::<Value, Error>(serde_json::from_slice(&bytes)?)
    })
    .await??;
    assert_eq!(response["receipt"]["state"], "applied", "{response}");
    assert_eq!(response["result"], json!({"peer":device.id().to_string()}));
    assert!(kernel.is_peer_revoked(device.id()));
    assert!(service.gateway_session(&device.id().to_string()).is_none());
    let denied = tokio::time::timeout(Duration::from_secs(5), session.request(rpc("a3"))).await?;
    if let Ok(reply) = denied {
        assert_eq!(reply["type"], "error", "{reply}");
        assert!(matches!(
            reply["error"]["code"].as_str(),
            Some("permission_denied" | "unauthenticated")
        ));
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "revoked RPC reached backend"
    );
    assert!(!kernel.is_peer_enrolled(device.id()).await?);

    stop.send(()).unwrap();
    operator.await??;
    accept.abort();
    backend.abort();
    hub.close().await;
    device.close().await;
    Ok(())
}
