use super::*;
use coglet_hub::operator::{
    server,
    service::Provisioning,
    socket::{OperatorSocket, StateLock},
};
use std::os::unix::fs::MetadataExt;

/// Exercises OS credentials, framing, validation, policy and admission through
/// the actual operator socket. No `Service::run` task is needed for eviction.
pub(super) async fn operate(
    socket: &Path,
    id: &str,
    op: &str,
    params: Value,
) -> Result<Value, Error> {
    let mut stream = tokio::net::UnixStream::connect(socket).await?;
    let request = serde_json::to_vec(&json!({
        "version":"local-1","operation_id":id.repeat(16),
        "op":op,"timeout_ms":1000,"params":params
    }))?;
    stream.write_u32(request.len() as u32).await?;
    stream.write_all(&request).await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        let len = stream.read_u32().await?;
        let mut bytes = vec![0; len as usize];
        stream.read_exact(&mut bytes).await?;
        Ok::<Value, Error>(serde_json::from_slice(&bytes)?)
    })
    .await?
}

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
        "operations":["peer.revoke","peer.allow"],"max_window_ms":0,
        "grants":[{"peer":device.id().to_string(),"method":"hub.rpc","target":null,"max_expires_unix_s":now + 3600}]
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

    // Authority that the revocation retires and `peer.allow` must not restore.
    let db = rusqlite::Connection::open(root.path().join("kernel.db"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    let id = device.id().to_string();
    db.execute(
        "INSERT INTO proto_scopes VALUES(?1,'actor','','hub.rpc','','1','1')",
        [&id],
    )?;
    db.execute(
        "INSERT INTO proto_delegations VALUES('hub','coglet','delegation',?1,'1','{}',1)",
        [&id],
    )?;
    db.execute("INSERT INTO proto_invites VALUES('hash',?1,'[]',0)", [&id])?;

    let operator_sock = root.path().join("operator.sock");
    let response = operate(&operator_sock, "a2", "peer.revoke", json!({"peer":id})).await?;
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

    let allow = |expires: u64| {
        json!({"peer":id,"grants":[
            {"peer":id,"method":"hub.rpc","target":null,"generation":1,"expires_unix_s":expires}
        ]})
    };
    // A grant that Authority refuses leaves the whole revocation in place.
    let expired = operate(&operator_sock, "a4", "peer.allow", allow(1)).await?;
    assert_eq!(expired["receipt"]["state"], "failed", "{expired}");
    assert!(kernel.is_peer_revoked(device.id()));
    let fenced: i64 = db.query_row(
        "SELECT COUNT(*) FROM revoked_peers WHERE peer=?1",
        [&id],
        |r| r.get(0),
    )?;
    assert_eq!(fenced, 1);
    // It is a recovery, not a way around invites.
    let stranger = iroh::SecretKey::generate().public();
    assert!(kernel.allow_peer(stranger, vec![]).await.is_err());
    assert!(!kernel.is_peer_enrolled(stranger).await?);

    // The second request is a retry after a lost response.
    for operation in ["a5", "a6"] {
        let allowed = operate(&operator_sock, operation, "peer.allow", allow(now + 3600)).await?;
        assert_eq!(allowed["receipt"]["state"], "applied", "{allowed}");
        assert_eq!(allowed["result"], json!({"peer":id}));
    }
    let changed = operate(&operator_sock, "ab", "peer.allow", allow(now + 3599)).await?;
    assert_eq!(changed["receipt"]["state"], "failed", "{changed}");
    assert!(!kernel.is_peer_revoked(device.id()));
    assert!(kernel.is_peer_enrolled(device.id()).await?);
    let retired: (i64, i64, i64) = db.query_row(
        "SELECT (SELECT COUNT(*) FROM proto_scopes WHERE peer=?1),
                (SELECT COUNT(*) FROM proto_delegations WHERE device=?1 AND active<>0),
                (SELECT COUNT(*) FROM proto_invites WHERE peer=?1 AND used=0)",
        [&id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(retired, (0, 0, 0));

    let session = connect_and_enroll(&hub, &device).await?;
    assert_eq!(session.request(rpc("a7")).await?["type"], "reply");
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    // An enrolled peer is not a fresh recovery. Extra authority outside this
    // operator's ceiling makes both empty and narrower retries fail closed.
    kernel
        .pre_enroll(
            device.id(),
            vec![Grant {
                method: "device.register".into(),
                target: None,
                generation: 7,
                expires: now + 3600,
            }],
        )
        .await?;
    for (operation, params) in [
        ("a8", json!({"peer":id,"grants":[]})),
        ("a9", allow(now + 3600)),
    ] {
        let denied = operate(&operator_sock, operation, "peer.allow", params).await?;
        assert_eq!(denied["receipt"]["state"], "failed", "{denied}");
        assert!(!kernel.is_peer_revoked(device.id()));
        assert!(kernel.is_peer_enrolled(device.id()).await?);
        let retained: (i64, String) = db.query_row(
            "SELECT COUNT(*), MAX(CASE WHEN method='device.register' THEN generation END)
             FROM proto_grants WHERE peer=?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(retained, (2, "7".into()), "refusal changed authority");
    }
    assert_eq!(session.request(rpc("aa")).await?["type"], "reply");
    assert_eq!(calls.load(Ordering::SeqCst), 3);

    stop.send(()).unwrap();
    operator.await??;
    accept.abort();
    backend.abort();
    hub.close().await;
    device.close().await;
    Ok(())
}
