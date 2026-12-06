//! Production local socket/receipt integration, not installed private qualification.
#![cfg(unix)]
#[path = "operator_publication_drain/recovery.rs"]
mod recovery;
#[path = "operator_publication_drain/wire.rs"]
mod wire;
use coglet_hub::{
    Kernel,
    operator::{
        server,
        service::{Provisioning, Service},
        socket::{OperatorSocket, StateLock},
    },
};
use coglet_proto::{
    authority::{Authority, AuthorityError},
    transport::{OperationHandler, ReplyPublication, RequestContext},
};
use iroh::SecretKey;
use serde_json::{Value, json};
use std::{
    os::unix::fs::{MetadataExt, PermissionsExt},
    sync::Arc,
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Fixture {
    dir: tempfile::TempDir,
    _lock: StateLock,
    kernel: Kernel,
    authority: Authority,
    device: iroh::EndpointId,
    hub: iroh::EndpointId,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}
impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let lock = StateLock::acquire(dir.path()).unwrap();
        let uid = std::fs::metadata(dir.path()).unwrap().uid();
        let hub = SecretKey::generate().public();
        let device = SecretKey::generate().public();
        let kernel = Kernel::open(dir.path(), hub, Arc::new(|| Some(10))).unwrap();
        kernel.open_window(Duration::from_secs(60)).await.unwrap();
        let secret = kernel
            .invite(device, Duration::from_secs(60), vec![])
            .await
            .unwrap();
        let enrolled = kernel.handle(RequestContext { invocation: Arc::new(()), peer: device, local: hub,
            deadline: tokio::time::Instant::now() + Duration::from_secs(5) }, json!({
            "method":"hub.enroll", "target":null, "timeout_ms":1000, "correlation_id":"11".repeat(16),
            "params":{"offer":{"versions":["2.0"]},"invite":secret}})).await;
        assert_eq!(enrolled["type"], "reply", "{enrolled}");
        let authority = Authority::open(dir.path().join("kernel.db")).unwrap();
        let provisioning: Provisioning = serde_json::from_value(json!({"uid":uid,
            "actor":format!("coglet:{}", "11".repeat(32)),
            "operations":["grant.provision","grant.revoke"], "max_window_ms":0,
            "grants":[{"peer":device.to_string(),"method":"hub.status","target":null,"max_expires_unix_s":1000}]})).unwrap();
        let service = Arc::new(Service::new(kernel.clone(), uid, provisioning).unwrap());
        let socket = OperatorSocket::bind_locked(&lock).await.unwrap();
        let (stop, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(server::serve(socket, service, 8, async {
            let _ = rx.await;
        }));
        let fixture = Self {
            dir,
            _lock: lock,
            kernel,
            authority,
            device,
            hub,
            stop: Some(stop),
            task,
        };
        assert_eq!(
            fixture.call(&fixture.request(1, false)).await["receipt"]["state"],
            "applied"
        );
        fixture
    }
    fn request(&self, id: u8, revoke: bool) -> Value {
        let mut p = json!({"peer":self.device.to_string(),"method":"hub.status","target":null,"generation":if revoke {2} else {1}});
        if !revoke {
            p["expires_unix_s"] = json!(100);
        }
        json!({"version":"local-1", "operation_id":format!("{id:02x}").repeat(16),
            "op":if revoke {"grant.revoke"} else {"grant.provision"}, "timeout_ms":1000, "params":p})
    }
    async fn call(&self, request: &Value) -> Value {
        let mut stream = tokio::net::UnixStream::connect(self.dir.path().join("operator.sock"))
            .await
            .unwrap();
        let bytes = serde_json::to_vec(request).unwrap();
        stream.write_u32(bytes.len() as u32).await.unwrap();
        stream.write_all(&bytes).await.unwrap();
        let len = tokio::time::timeout(Duration::from_secs(5), stream.read_u32())
            .await
            .unwrap()
            .unwrap();
        let mut bytes = vec![0; len as usize];
        stream.read_exact(&mut bytes).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
    fn register(&self) -> Arc<dyn ReplyPublication> {
        // Synthetic policy intentionally isolates local lifetime ordering. This
        // callback is not actual provider authority/private qualification.
        self.authority
            .register_publication(&"ab".repeat(32), &"cd".repeat(32), |_| Ok(()))
            .unwrap()
    }
    fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.dir.path().join("kernel.db")).unwrap()
    }
    async fn restart(&mut self, actor: &str) {
        self.stop.take().unwrap().send(()).unwrap();
        (&mut self.task).await.unwrap().unwrap();
        self.kernel = Kernel::open(self.dir.path(), self.hub, Arc::new(|| Some(10))).unwrap();
        let uid = std::fs::metadata(self.dir.path()).unwrap().uid();
        let provisioning: Provisioning = serde_json::from_value(json!({"uid":uid,
            "actor":actor, "operations":["grant.provision","grant.revoke"], "max_window_ms":0,
            "grants":[{"peer":self.device.to_string(),"method":"hub.status","target":null,"max_expires_unix_s":1000}]})).unwrap();
        let service = Arc::new(Service::new(self.kernel.clone(), uid, provisioning).unwrap());
        let socket = OperatorSocket::bind_locked(&self._lock).await.unwrap();
        let (stop, rx) = tokio::sync::oneshot::channel();
        self.stop = Some(stop);
        self.task = tokio::spawn(server::serve(socket, service, 8, async {
            let _ = rx.await;
        }));
    }
    async fn applied(&self, request: &Value) -> Value {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let response = self.call(request).await;
                if response["receipt"]["state"] != "queued" {
                    break response;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap()
    }
    async fn close(mut self) {
        self.stop.take().unwrap().send(()).unwrap();
        self.task.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn local_configuration_stages_denial_before_queued_and_waits_for_last_owner() {
    let f = Fixture::new().await;
    let publication = f.register();
    let extra = publication.clone();
    let revoke = f.request(2, true);
    let queued = f.call(&revoke).await;
    assert_eq!(queued["receipt"]["state"], "queued", "{queued}");
    assert!(
        publication
            .with_poll(&mut || panic!("queued revoke must durably deny writes"))
            .is_err()
    );
    assert!(
        f.authority
            .register_publication(&"aa".repeat(32), &"bb".repeat(32), |_| Ok(()))
            .is_err()
    );
    f.authority
        .authorize(f.device, "hub.status", None, Some(10), 1)
        .unwrap();
    assert_eq!(f.call(&revoke).await, queued);
    drop(publication);
    assert_eq!(
        f.call(&revoke).await,
        queued,
        "extra actual owner still outstanding"
    );
    drop(extra);
    let applied = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let response = f.call(&revoke).await;
            if response["receipt"]["state"] != "queued" {
                break response;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(applied["receipt"]["state"], "applied", "{applied}");
    assert_eq!(
        f.authority
            .authorize(f.device, "hub.status", None, Some(10), 1),
        Err(AuthorityError::PermissionDenied)
    );
    let count = f.kernel.audit().await.unwrap().len();
    assert_eq!(f.call(&revoke).await, applied);
    assert_eq!(f.kernel.audit().await.unwrap().len(), count);
    assert!(f.register().with_poll(&mut || Ok(())).is_ok());
    f.close().await;
}

#[tokio::test]
async fn admission_audit_failure_does_not_leave_unowned_denial_or_consume_original_id() {
    let f = Fixture::new().await;
    let publication = f.register();
    f.db().execute_batch("CREATE TRIGGER injected_admit BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='operator.admit' BEGIN SELECT RAISE(ABORT,'admit audit'); END").unwrap();
    let revoke = f.request(3, true);
    assert!(f.call(&revoke).await["receipt"].is_null());
    assert!(publication.with_poll(&mut || Ok(())).is_ok());
    f.db().execute_batch("DROP TRIGGER injected_admit").unwrap();
    assert_eq!(f.call(&revoke).await["receipt"]["state"], "queued");
    assert!(publication.with_poll(&mut || Ok(())).is_err());
    drop(publication);
    f.close().await;
}

#[tokio::test]
async fn final_audit_failure_rolls_back_effect_receipt_and_drain_completion() {
    let f = Fixture::new().await;
    let publication = f.register();
    let revoke = f.request(4, true);
    assert_eq!(f.call(&revoke).await["receipt"]["state"], "queued");
    f.db().execute_batch("CREATE TRIGGER injected_finish BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='operator.finish' BEGIN SELECT RAISE(ABORT,'finish audit'); END").unwrap();
    drop(publication);
    // A barrier through the exact DB writer observes actual last-drop retirement.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let active: bool = f
                .db()
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM proto_publications WHERE active=1)",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            if !active {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(f.call(&revoke).await["receipt"]["state"], "queued");
    f.authority
        .authorize(f.device, "hub.status", None, Some(10), 1)
        .unwrap();
    assert!(
        f.authority
            .register_publication(&"aa".repeat(32), &"bb".repeat(32), |_| Ok(()))
            .is_err()
    );
    let reopened = Authority::open(f.dir.path().join("kernel.db")).unwrap();
    assert!(
        reopened
            .register_publication(&"aa".repeat(32), &"bb".repeat(32), |_| Ok(()))
            .is_err()
    );
    f.db()
        .execute_batch("DROP TRIGGER injected_finish")
        .unwrap();
    assert_eq!(f.call(&revoke).await["receipt"]["state"], "applied");
    f.close().await;
}
