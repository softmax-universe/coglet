#![cfg(unix)]
use coglet_hub::{
    Kernel,
    operator::{
        PeerIdentity, Request,
        server::{self, Handler, Reply},
        service::{Provisioning, Service},
        socket::{OperatorSocket, StateLock},
    },
};
use serde_json::{Value, json};
use std::{
    os::unix::fs::{MetadataExt, PermissionsExt},
    sync::Arc,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
fn request(id: u8, op: &str, params: Value) -> Value {
    json!({"version":"local-1","operation_id":format!("{id:02x}").repeat(16),"op":op,"timeout_ms":1000,"params":params})
}
async fn call(path: &std::path::Path, r: &Value) -> Option<Value> {
    let mut s = tokio::net::UnixStream::connect(path).await.unwrap();
    let b = serde_json::to_vec(r).unwrap();
    s.write_u32(b.len() as u32).await.unwrap();
    s.write_all(&b).await.unwrap();
    let n = s.read_u32().await.ok()?;
    let mut b = vec![0; n as usize];
    s.read_exact(&mut b).await.ok()?;
    Some(serde_json::from_slice(&b).unwrap())
}
#[tokio::test]
async fn memory_operator_socket_exact_ceiling_receipt_retry_and_actor_spoof() {
    exercise_socket(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires passwordless sudo; explicit real wrong-UID memory socket proof"]
async fn memory_operator_socket_wrong_uid_process() {
    exercise_socket(true).await;
}
#[test]
#[ignore = "subprocess helper only"]
fn memory_operator_root_child() {
    use std::io::{Read, Write};
    // SAFETY: geteuid has no arguments and no mutable memory.
    assert_eq!(unsafe { libc::geteuid() }, 0);
    let mut s =
        std::os::unix::net::UnixStream::connect(std::env::var_os("COGLET_MEMORY_SOCKET").unwrap())
            .unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    let b = std::env::var("COGLET_MEMORY_REQUEST").unwrap().into_bytes();
    let _ = s.write_all(&(b.len() as u32).to_be_bytes());
    let _ = s.write_all(&b);
    let mut b = [0];
    match s.read(&mut b) {
        Ok(0) => {}
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
            ) => {}
        other => panic!("root peer was not refused: {other:?}"),
    }
}
async fn exercise_socket(privileged: bool) {
    // The operator socket must fit SUN_LEN, and sandbox TMPDIRs can exceed it.
    let root = tempfile::tempdir_in(std::fs::canonicalize("/tmp").unwrap()).unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let uid = std::fs::metadata(root.path()).unwrap().uid();
    let target = format!("coglet:{}", iroh::SecretKey::generate().public());
    let actor = format!("hub:{}", iroh::SecretKey::generate().public());
    let source = json!({"source":"synthetic","target":target,"owner":"owner","scope":"household","generation":u64::MAX-4});
    let params = json!({"source":source,"actor":actor,"purpose":{"kind":"query"},"generation":u64::MAX-3,"expires_unix_s":100});
    let config = json!({"uid":uid,"actor":actor,"operations":["memory.source.bind","memory.grant.provision","memory.grant.revoke"],"max_window_ms":0,"grants":[],"memory_sources":[{"source":source,"operations":["memory.source.bind","memory.grant.provision","memory.grant.revoke"],"grants":[{"actor":actor,"purpose":{"kind":"query"},"max_expires_unix_s":100}]}]});
    let p: Provisioning = serde_json::from_value(config.clone()).unwrap();
    let kernel = Kernel::open(
        root.path(),
        iroh::SecretKey::generate().public(),
        Arc::new(|| Some(10)),
    )
    .unwrap();
    let service = Arc::new(Service::new(kernel.clone(), uid, p).unwrap());
    let lock = StateLock::acquire(root.path()).unwrap();
    let socket = OperatorSocket::bind_locked(&lock).await.unwrap();
    let (stop, rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(server::serve(socket, service.clone(), 8, async {
        let _ = rx.await;
    }));
    let path = root.path().join("operator.sock");
    let bind = request(1, "memory.source.bind", source.clone());
    if privileged {
        assert_ne!(uid, 0);
        let output = std::process::Command::new("sudo")
            .args(["-n", "env"])
            .arg(format!("COGLET_MEMORY_SOCKET={}", path.display()))
            .arg(format!(
                "COGLET_MEMORY_REQUEST={}",
                serde_json::to_string(&bind).unwrap()
            ))
            .arg(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "memory_operator::memory_operator_root_child",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "root child failed: {:?} {:?}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            kernel.audit().await.unwrap().is_empty(),
            "non-owner must not reach admission"
        );
    }
    let applied = call(&path, &bind).await.unwrap();
    assert_eq!(applied["receipt"]["state"], "applied", "{applied}");
    assert_eq!(call(&path, &bind).await.unwrap(), applied);
    let grant = request(2, "memory.grant.provision", params.clone());
    assert_eq!(
        call(&path, &grant).await.unwrap()["receipt"]["state"],
        "applied"
    );
    let db = rusqlite::Connection::open(root.path().join("kernel.db")).unwrap();
    let body: String = db
        .query_row("SELECT body FROM scoped_memory_grants", [], |r| r.get(0))
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), params);
    let mut spoof = bind.clone();
    spoof["actor"] = json!(actor);
    assert!(call(&path, &spoof).await.is_none());
    let mut over = params.clone();
    over["expires_unix_s"] = json!(101);
    let rejected = call(&path, &request(3, "memory.grant.provision", over))
        .await
        .unwrap();
    assert_eq!(rejected["error"]["code"], "permission_denied");
    assert!(rejected["receipt"].is_null());
    let mut absent = source.clone();
    absent["source"] = json!("unconfigured");
    assert_eq!(
        call(&path, &request(4, "memory.source.bind", absent))
            .await
            .unwrap()["error"]["code"],
        "permission_denied"
    );
    let parsed = Request::parse(&serde_json::to_vec(&bind).unwrap()).unwrap();
    let wrong = service
        .admit(
            PeerIdentity {
                uid: uid + 1,
                gid: None,
                pid: None,
            },
            parsed,
        )
        .await
        .unwrap();
    assert!(
        matches!(wrong, Reply::Rejected(_)),
        "asserted actor/target cannot authenticate wrong UID"
    );
    let mut no_ceiling = config.clone();
    no_ceiling["memory_sources"] = json!([]);
    let empty = Service::new(
        kernel.clone(),
        uid,
        serde_json::from_value(no_ceiling).unwrap(),
    )
    .unwrap();
    let denied = empty
        .admit(
            PeerIdentity {
                uid,
                gid: None,
                pid: None,
            },
            Request::parse(&serde_json::to_vec(&bind).unwrap()).unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(denied, Reply::Rejected(_)));
    let mut revoke = params.clone();
    revoke["generation"] = json!(u64::MAX - 2);
    revoke["expires_unix_s"] = json!(0);
    let revoke = request(5, "memory.grant.revoke", revoke);
    assert_eq!(
        call(&path, &revoke).await.unwrap()["receipt"]["state"],
        "applied"
    );
    assert_eq!(
        call(&path, &grant).await.unwrap()["receipt"]["state"],
        "applied",
        "old receipt is custody, not restored authority"
    );
    let body: String = db
        .query_row("SELECT body FROM scoped_memory_grants", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["expires_unix_s"],
        0
    );
    db.execute_batch("CREATE TRIGGER memory_effect_audit_failure BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='operator.configuration' BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    let mut replacement = params.clone();
    replacement["generation"] = json!(u64::MAX - 1);
    replacement["expires_unix_s"] = json!(90);
    let retry = request(6, "memory.grant.provision", replacement);
    assert_eq!(
        call(&path, &retry).await.unwrap()["receipt"]["state"],
        "queued",
        "storage failure preserves admitted retryable custody"
    );
    let body: String = db
        .query_row("SELECT body FROM scoped_memory_grants", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["expires_unix_s"],
        0,
        "effect must roll back with audit"
    );
    db.execute_batch("DROP TRIGGER memory_effect_audit_failure")
        .unwrap();
    assert_eq!(
        call(&path, &retry).await.unwrap()["receipt"]["state"],
        "applied"
    );
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
}
