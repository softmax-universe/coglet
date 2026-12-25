use super::*;
use crate::Kernel;
use coglet_proto::transport::{ALPN, Role};
use iroh::{Endpoint, endpoint::presets};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

struct Fixture {
    _root: tempfile::TempDir,
    hub: Endpoint,
    device: Endpoint,
    kernel: Kernel,
    service: Arc<Service>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    // A remote Connection handle must outlive the operation under test. Keeping
    // only the endpoint does not retain an otherwise abandoned QUIC connection.
    remotes: Vec<Session>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}
impl Fixture {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let make = || async {
            Endpoint::builder(presets::Minimal)
                .clear_ip_transports()
                .bind_addr("127.0.0.1:0")
                .unwrap()
                .alpns(vec![ALPN.to_vec()])
                .bind()
                .await
                .unwrap()
        };
        let hub = make().await;
        let device = make().await;
        let kernel = Kernel::open(root.path(), hub.id(), Arc::new(|| Some(10))).unwrap();
        kernel.open_window(Duration::from_secs(60)).await.unwrap();
        let invite = kernel
            .invite(device.id(), Duration::from_secs(60), vec![])
            .await
            .unwrap();
        let service = Arc::new(Service::unprovisioned(kernel.clone()));
        let mut f = Self {
            _root: root,
            hub,
            device,
            kernel,
            service,
            tasks: vec![],
            remotes: vec![],
        };
        let (local, _) = f.connect(Some(invite)).await;
        f.service.attach_token(local, 1).unwrap();
        f
    }
    async fn connect(&mut self, invite: Option<String>) -> (Session, Session) {
        self.connect_via(invite, false).await
    }
    async fn connect_via(
        &mut self,
        invite: Option<String>,
        service_handler: bool,
    ) -> (Session, Session) {
        let (outgoing, incoming) =
            tokio::join!(self.device.connect(self.hub.addr(), ALPN), async {
                self.hub.accept().await.unwrap().await.unwrap()
            });
        let remote = Session::new(outgoing.unwrap(), self.device.id(), Role::Device).unwrap();
        let local = Session::new(incoming, self.hub.id(), Role::Hub).unwrap();
        let handler: Arc<dyn coglet_proto::transport::OperationHandler> = if service_handler {
            let token = self
                .kernel
                .transport_connected(self.device.id())
                .await
                .unwrap();
            self.service.connection(local.clone(), token)
        } else {
            Arc::new(self.kernel.clone())
        };
        let serving = local.clone();
        self.tasks.push(tokio::spawn(async move {
            let _ = serving.serve(handler).await;
        }));
        let reply = remote
            .request(json!({"method":"hub.enroll","target":null,
            "correlation_id":"11".repeat(16),"timeout_ms":5000,
            "params":{"invite":invite,"offer":{"versions":["2.0"]}}}))
            .await
            .unwrap();
        assert_eq!(reply["type"], "reply");
        assert_eq!(
            local.channel_binding().unwrap(),
            remote.channel_binding().unwrap()
        );
        self.remotes.push(remote.clone());
        (local, remote)
    }
    fn pin(&self) -> CurrentSession {
        self.service
            .pin_gateway_session(&self.device.id().to_string())
            .unwrap()
    }
}
fn control(cancelled: &AtomicBool) -> Control<'_> {
    Control {
        deadline: Instant::now() + Duration::from_secs(5),
        cancelled,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn current_session_reconnect_stale_detach_and_service_restart() {
    let mut f = Fixture::new().await;
    let stop = AtomicBool::new(false);
    let c = control(&stop);
    let old = f.pin();
    assert_eq!(old.try_with_current(&c, || Ok(7)).unwrap(), 7);
    let (next, _) = f.connect(None).await;
    assert_ne!(
        old.binding,
        next.channel_binding().unwrap(),
        "actual reconnect has new TLS binding"
    );
    f.service.attach_token(next.clone(), 2).unwrap();
    let mut called = false;
    assert_eq!(
        old.try_with_current(&c, || {
            called = true;
            Ok(())
        }),
        Err(PoolError::Denied)
    );
    assert!(!called);
    let current = f.pin();
    f.service.detach(f.device.id(), 1); // Late retirement must preserve successor.
    assert!(current.try_with_current(&c, || Ok(())).is_ok());
    // Old token cannot replace the successor, even with an enrolled Session.
    f.service.attach_token(next.clone(), 1).unwrap();
    assert!(current.try_with_current(&c, || Ok(())).is_ok());
    f.service.detach(f.device.id(), 2);
    assert_eq!(
        current.try_with_current(&c, || Ok(())),
        Err(PoolError::Denied)
    );
    // Reattaching the exact same TLS connection and token cannot resurrect a
    // retired pin. A new pin is required even for that conservative reattach.
    f.service.attach_token(next, 2).unwrap();
    assert_eq!(
        current.try_with_current(&c, || Ok(())),
        Err(PoolError::Denied)
    );
    let reattached = f.pin();
    assert!(reattached.try_with_current(&c, || Ok(())).is_ok());
    // Dropping the actual owning Service invalidates pins even when another
    // registry Arc survives (as in an outstanding observation worker).
    let retained_registry = f.service.sessions.clone();
    let restarted = Arc::new(Service::unprovisioned(f.kernel.clone()));
    drop(std::mem::replace(&mut f.service, restarted));
    assert_eq!(
        reattached.try_with_current(&c, || Ok(())),
        Err(PoolError::Denied)
    );
    assert!(!retained_registry.lock().unwrap().is_empty());
    assert!(
        f.service
            .pin_gateway_session(&f.device.id().to_string())
            .is_err()
    );
    assert_eq!(old.try_with_current(&c, || Ok(())), Err(PoolError::Denied));
    f.device.close().await;
    f.hub.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn current_session_replacement_serializes_actual_sqlite_callback() {
    let f = Fixture::new().await;
    let old = f.pin();
    // A second QUIC connection can retire the first at the transport layer
    // before this registry-race oracle runs. Use its still-live enrolled Session
    // with a new service token here; the separate reconnect test covers fresh TLS.
    let next = f
        .service
        .gateway_session(&f.device.id().to_string())
        .unwrap()
        .1;
    assert!(next.channel_binding().is_ok());
    let service = f.service.clone();
    let path = f._root.path().join("callback.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE effects(id INTEGER PRIMARY KEY)")
        .unwrap();
    let stop = AtomicBool::new(false);
    let c = control(&stop);
    let (blocked_tx, blocked_rx) = std::sync::mpsc::sync_channel(1);
    let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
    let mut replacement = None;
    old.try_with_current(&c, || {
        let service = service.clone();
        replacement = Some(std::thread::spawn(move || {
            assert!(
                matches!(service.sessions.try_lock(), Err(TryLockError::WouldBlock)),
                "the actual Service registry remains held during effect callback"
            );
            blocked_tx.send(()).unwrap();
            service.attach_token(next, 2).unwrap();
            done_tx.send(()).unwrap();
        }));
        blocked_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(done_rx.try_recv().is_err());
        db.execute("INSERT INTO effects VALUES(1)", []).unwrap();
        Ok(())
    })
    .unwrap();
    replacement.unwrap().join().unwrap();
    done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let db = rusqlite::Connection::open(path).unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM effects", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        old.try_with_current(&c, || {
            db.execute("INSERT INTO effects VALUES(2)", []).unwrap();
            Ok(())
        }),
        Err(PoolError::Denied)
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM effects", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    f.device.close().await;
    f.hub.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn current_session_production_connection_enrollment_and_live_close() {
    let mut f = Fixture::new().await;
    let old = f.pin();
    let stop = AtomicBool::new(false);
    let c = control(&stop);
    let (local, remote) = f.connect_via(None, true).await;
    assert_eq!(old.try_with_current(&c, || Ok(())), Err(PoolError::Denied));
    let pin = f.pin();
    assert!(pin.try_with_current(&c, || Ok(())).is_ok());
    // Wrong transport role must not mint a current Hub-role pin, even though
    // enrollment and channel binding are genuine on both endpoints.
    let isolated = Arc::new(Service::unprovisioned(f.kernel.clone()));
    isolated.attach(remote).unwrap();
    assert!(
        isolated
            .pin_gateway_session(&f.hub.id().to_string())
            .is_err()
    );
    f.device.close().await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while local.channel_binding().is_ok() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("actual QUIC connection closes");
    assert_eq!(
        pin.try_with_current(&c, || panic!("closed callback")),
        Err::<(), _>(PoolError::Denied)
    );
    assert!(
        f.service
            .pin_gateway_session(&f.device.id().to_string())
            .is_err()
    );
    f.hub.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn current_session_last_remote_handle_drop_closes_even_with_endpoint_alive() {
    let mut f = Fixture::new().await;
    let pin = f.pin();
    let snapshot = f
        .service
        .gateway_session(&f.device.id().to_string())
        .unwrap()
        .1;
    let stop = AtomicBool::new(false);
    let c = control(&stop);
    assert!(pin.try_with_current(&c, || Ok(())).is_ok());
    f.remotes.clear();
    tokio::time::timeout(Duration::from_secs(5), async {
        while snapshot.channel_binding().is_ok() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("last remote handle drop closes connection without endpoint shutdown");
    assert_eq!(
        pin.try_with_current(&control(&stop), || panic!("abandoned peer callback")),
        Err::<(), _>(PoolError::Denied)
    );
    f.device.close().await;
    f.hub.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn current_session_contention_control_and_post_callback_uncertainty() {
    let f = Fixture::new().await;
    let pin = f.pin();
    let stop = AtomicBool::new(false);
    let c = control(&stop);
    let sessions = f.service.sessions.lock().unwrap();
    assert_eq!(
        pin.try_with_current(&c, || panic!("contended callback")),
        Err::<(), _>(PoolError::Denied)
    );
    assert!(
        f.service
            .pin_gateway_session(&f.device.id().to_string())
            .is_err()
    );
    drop(sessions);
    stop.store(true, Ordering::Release);
    assert_eq!(
        pin.try_with_current(&c, || panic!("cancelled callback")),
        Err::<(), _>(PoolError::Cancelled)
    );
    stop.store(false, Ordering::Release);
    let expired = Control {
        deadline: Instant::now(),
        cancelled: &stop,
    };
    assert_eq!(
        pin.try_with_current(&expired, || panic!("expired callback")),
        Err::<(), _>(PoolError::Deadline)
    );
    let effect = AtomicBool::new(false);
    assert_eq!(
        pin.try_with_current(&c, || {
            effect.store(true, Ordering::Release);
            stop.store(true, Ordering::Release);
            Ok(())
        }),
        Err(PoolError::Cancelled)
    );
    assert!(
        effect.load(Ordering::Acquire),
        "post-effect refusal is uncertain, not effect-free"
    );
    stop.store(false, Ordering::Release);
    assert!(pin.try_with_current(&c, || Ok(())).is_ok());
    // A retained live Session snapshot cannot survive actual Service detach.
    let snapshot = f
        .service
        .gateway_session(&f.device.id().to_string())
        .unwrap()
        .1;
    f.service.detach(f.device.id(), 1);
    assert_eq!(
        pin.try_with_current(&c, || panic!("detached callback")),
        Err::<(), _>(PoolError::Denied)
    );
    assert!(snapshot.channel_binding().is_ok());
    let isolated = Arc::new(Service::unprovisioned(f.kernel.clone()));
    isolated.attach(snapshot).unwrap();
    let poisoned = isolated
        .pin_gateway_session(&f.device.id().to_string())
        .unwrap();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = poisoned.try_with_current::<()>(&c, || panic!("injected callback panic"));
    }));
    assert!(panic.is_err());
    assert_eq!(
        poisoned.try_with_current(&c, || panic!("poison callback")),
        Err::<(), _>(PoolError::Denied)
    );
    assert!(
        isolated
            .pin_gateway_session(&f.device.id().to_string())
            .is_err()
    );
    f.device.close().await;
    f.hub.close().await;
}
