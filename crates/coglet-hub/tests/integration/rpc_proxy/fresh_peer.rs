use super::{peer_revoke::operate, *};
use coglet_hub::operator::{
    server,
    service::{DynamicGrant, Provisioning},
    socket::{OperatorSocket, StateLock},
};
use sha2::{Digest, Sha256};
use std::os::unix::fs::MetadataExt;

/// A peer that no configuration names gets `hub.rpc` through an operator invite,
/// within the bounded dynamic-enrollment list.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_invite_onboards_a_fresh_hub_rpc_peer() -> Result<(), Error> {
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
    let uid = std::fs::metadata(root.path())?.uid();
    let provisioning: Provisioning = serde_json::from_value(json!({
        "uid":uid,"actor":format!("coglet:{}", "11".repeat(32)),
        "operations":["enrollment.window","enrollment.invite","grant.provision",
            "grant.revoke","peer.revoke","peer.allow"],
        "max_window_ms":60000,"grants":[]
    }))?;
    let bound: Vec<DynamicGrant> = serde_json::from_value(json!([
        {"method":"device.register","target":null},
        {"method":"hub.rpc","target":null}
    ]))?;
    let service = Arc::new(
        Service::new(kernel.clone(), uid, provisioning)?
            .with_dynamic_enrollment(true)
            .with_dynamic_enrollment_grants(bound)?,
    );
    let lock = StateLock::acquire(root.path())?;
    let socket = OperatorSocket::bind_locked(&lock).await?;
    let (stop, rx) = tokio::sync::oneshot::channel();
    let operator = tokio::spawn(server::serve(socket, service.clone(), 8, async {
        let _ = rx.await;
    }));
    let accept = spawn_hub_accept_loop(hub.clone(), kernel.clone(), service.clone());
    let sock = root.path().join("operator.sock");

    let id = device.id().to_string();
    let grant = |method: &str, generation: u64| {
        json!({"peer":id,"method":method,"target":null,
            "generation":generation,"expires_unix_s":now + 3600})
    };
    let secret = "5a".repeat(32);
    let invite = |window: &str, secret: &str, grants: Value| {
        json!({"window_id":window.repeat(16),"expected_device":id,
            "secret_sha256":hex::encode(Sha256::digest(secret.as_bytes())),
            "ttl_ms":30000,"grants":grants})
    };
    let window = json!({"duration_ms":60000});
    let opened = operate(&sock, "b1", "enrollment.window", window).await?;
    assert_eq!(opened["receipt"]["state"], "applied", "{opened}");

    // Outside the bounded list: refused before admission.
    let wide = invite("b1", &secret, json!([grant("hub.events", 1)]));
    let denied = operate(&sock, "b2", "enrollment.invite", wide).await?;
    assert_eq!(denied["error"]["code"], "permission_denied", "{denied}");
    // Neither operation enrolls a fresh peer.
    let early = operate(&sock, "b3", "grant.provision", grant("hub.rpc", 1)).await?;
    assert_eq!(early["receipt"]["state"], "failed", "{early}");
    let allow = json!({"peer":id,"grants":[grant("hub.rpc", 1)]});
    let early = operate(&sock, "b4", "peer.allow", allow).await?;
    assert_eq!(early["receipt"]["state"], "failed", "{early}");
    assert!(!kernel.is_peer_enrolled(device.id()).await?);

    let both = json!([grant("device.register", 1), grant("hub.rpc", 1)]);
    let invited = operate(
        &sock,
        "b5",
        "enrollment.invite",
        invite("b1", &secret, both),
    )
    .await?;
    assert_eq!(invited["receipt"]["state"], "applied", "{invited}");

    let address = EndpointAddr::new(hub.id()).with_ip_addr(*hub.bound_sockets().first().unwrap());
    let connect = || async {
        let connection = device.connect(address.clone(), ALPN).await?;
        Ok::<_, Error>(Session::new(connection, device.id(), Role::Device)?)
    };
    let enroll = |invite: Value| {
        json!({"method":"hub.enroll","target":null,"correlation_id":"01".repeat(16),
            "timeout_ms":2000,"params":{"offer":{"versions":["2.0"]},"invite":invite}})
    };
    let session = connect().await?;
    let enrolled = session.request(enroll(json!(secret))).await?;
    assert_eq!(enrolled["type"], "reply", "{enrolled}");
    let rpc = |id: &str| {
        json!({"method":"hub.rpc","target":null,"correlation_id":id.repeat(16),
            "timeout_ms":1000,"params":{"op":"demo.echo","args":{}}})
    };
    assert_eq!(session.request(rpc("c1")).await?["type"], "reply");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let revoke = json!({"peer":id,"method":"hub.rpc","target":null,"generation":2});
    let revoked = operate(&sock, "b6", "grant.revoke", revoke).await?;
    assert_eq!(revoked["receipt"]["state"], "applied", "{revoked}");
    assert_eq!(session.request(rpc("c2")).await?["type"], "error");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let restored = operate(&sock, "b7", "grant.provision", grant("hub.rpc", 3)).await?;
    assert_eq!(restored["receipt"]["state"], "applied", "{restored}");
    assert_eq!(session.request(rpc("c3")).await?["type"], "reply");
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    let gone = operate(&sock, "b8", "peer.revoke", json!({"peer":id})).await?;
    assert_eq!(gone["receipt"]["state"], "applied", "{gone}");
    let again = "6b".repeat(32);
    let params = invite("b1", &again, json!([grant("hub.rpc", 4)]));
    let refused = operate(&sock, "b9", "enrollment.invite", params).await?;
    assert_eq!(refused["receipt"]["state"], "failed", "{refused}");
    let session = connect().await?;
    for offered in [json!(again), Value::Null] {
        if let Ok(reply) = session.request(enroll(offered)).await {
            assert_eq!(reply["type"], "error", "{reply}");
        }
    }
    if let Ok(reply) = session.request(rpc("c4")).await {
        assert_eq!(reply["type"], "error", "{reply}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(!kernel.is_peer_enrolled(device.id()).await?);

    stop.send(()).unwrap();
    operator.await??;
    accept.abort();
    backend.abort();
    hub.close().await;
    device.close().await;
    Ok(())
}
