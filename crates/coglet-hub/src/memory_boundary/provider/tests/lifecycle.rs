//! Actual provider driver/Session/Store/socket lifecycle; remaining authority is
//! SYNTHETIC. No installed child, supervised clocks or private ingress claim.
use super::super::driver::{AdmissionError, Driver, Invocation, WorkerPanicked};
use super::*;
use tokio::sync::oneshot;

fn job<S: SecretStore>(
    f: &Fixture,
    port: u16,
    secrets: S,
) -> Invocation<Synthetic, S, fn() -> Option<u64>> {
    Invocation {
        store: Store::open(f.root.path().join("kernel.db")).unwrap(),
        session: f
            .service
            .pin_gateway_session(&f.w.device.to_string())
            .unwrap(),
        witness: Witness {
            hub: f.w.hub,
            device: f.w.device,
            target: f.w.target.clone(),
            scope: f.w.scope.clone(),
            grant: f.w.grant.clone(),
            delegation_generation: f.w.delegation_generation,
        },
        intent: f.intent.clone(),
        call: f.call(),
        config: Some(config(port)),
        secrets,
        authority: Synthetic::healthy(),
        clock: || Some(12),
        deadline: Instant::now() + Duration::from_secs(15),
    }
}
async fn signal(rx: oneshot::Receiver<()>) {
    tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .unwrap()
        .unwrap();
}
struct HeldSecret {
    started: Option<oneshot::Sender<()>>,
    release: std::sync::mpsc::Receiver<()>,
    dropping: Option<oneshot::Sender<()>>,
    retire: Option<std::sync::mpsc::Receiver<()>>,
    panic: bool,
}
impl SecretStore for HeldSecret {
    fn get(&mut self, _: &str) -> coglet_llm::Result<String> {
        let _ = self.started.take().unwrap().send(());
        self.release.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(!self.panic, "synthetic worker panic");
        Ok("synthetic-secret".into())
    }
}
impl Drop for HeldSecret {
    fn drop(&mut self) {
        if let Some(tx) = self.dropping.take() {
            let _ = tx.send(());
        }
        if let Some(rx) = self.retire.take() {
            // Cleanup also runs while unwinding an intentionally panicked worker
            // or failed test. Never double-panic because its controller retired.
            let _ = rx.recv_timeout(Duration::from_secs(10));
        }
    }
}
struct Retired(Option<oneshot::Sender<()>>);
impl Drop for Retired {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_driver_actual_provider_success_original_id_no_resend() {
    let f = Fixture::new().await;
    let (port, peer) = server(|| {}, body());
    let mut driver = Driver::new(1, ()).unwrap();
    let mut attempt = driver
        .submit(job(&f, port, |_: &str| Ok("synthetic-secret".into())))
        .unwrap();
    assert_eq!(
        attempt.completion().await.unwrap().unwrap(),
        Outcome::Retained
    );
    assert!(!peer.join().unwrap().is_empty());
    assert_eq!(f.exposure(), ("terminal".into(), 5, 0));
    // Waiter completion may precede JoinSet publication: reap by actual join,
    // not a sleep. A drain closes forever, so retry uses a new bounded service.
    driver.drain().await.unwrap();
    let mut retry_driver = Driver::new(1, ()).unwrap();
    let mut retry = retry_driver
        .submit(job(&f, port, |_: &str| -> coglet_llm::Result<String> {
            panic!("existing call secret")
        }))
        .unwrap();
    assert_eq!(
        retry.completion().await.unwrap().unwrap(),
        Outcome::Existing
    );
    retry_driver.drain().await.unwrap();
    assert_eq!(f.exposure(), ("terminal".into(), 5, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_driver_close_and_abandon_wait_for_all_resource_destructors() {
    let f = Fixture::new().await;
    let (started_tx, started) = oneshot::channel();
    let (release_tx, release) = std::sync::mpsc::channel();
    let (dropping_tx, dropping) = oneshot::channel();
    let (retire_tx, retire) = std::sync::mpsc::channel();
    let mut driver = Driver::new(1, ()).unwrap();
    let attempt = driver
        .submit(job(
            &f,
            1,
            HeldSecret {
                started: Some(started_tx),
                release,
                dropping: Some(dropping_tx),
                retire: Some(retire),
                panic: false,
            },
        ))
        .unwrap();
    signal(started).await;
    assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
    assert_eq!(driver.available(), 0);
    let refused = driver.submit(job(&f, 1, |_: &str| -> coglet_llm::Result<String> {
        panic!("saturated secret")
    }));
    assert!(matches!(refused, Err(AdmissionError::Full)));
    drop(attempt);
    assert!(
        tokio::time::timeout(Duration::from_millis(30), driver.drain())
            .await
            .is_err(),
        "cancellation is not retirement"
    );
    assert!(matches!(
        driver.submit(job(&f, 1, |_: &str| Ok("x".into()))),
        Err(AdmissionError::Closed)
    ));
    release_tx.send(()).unwrap();
    signal(dropping).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(30), driver.drain())
            .await
            .is_err(),
        "destructor still owns resources"
    );
    assert_eq!(
        driver.available(),
        0,
        "resource destructor still holds capacity"
    );
    retire_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), driver.drain())
        .await
        .unwrap()
        .unwrap();
    driver.drain().await.unwrap();
    assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
    assert_eq!(
        driver.available(),
        1,
        "capacity recovers only after retirement"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_driver_dropped_supervisor_keeps_actual_lease_until_retirement() {
    let f = Fixture::new().await;
    let (started_tx, started) = oneshot::channel();
    let (release_tx, release) = std::sync::mpsc::channel();
    let (dropping_tx, dropping) = oneshot::channel();
    let (retire_tx, retire) = std::sync::mpsc::channel();
    let (lease_tx, mut lease) = oneshot::channel();
    use crate::operator::socket::StateLock;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(f.root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    struct Lease {
        _lock: StateLock,
        _retired: Retired,
    }
    let mut driver = Driver::new(
        1,
        Lease {
            _lock: StateLock::acquire(f.root.path()).unwrap(),
            _retired: Retired(Some(lease_tx)),
        },
    )
    .unwrap();
    let attempt = driver
        .submit(job(
            &f,
            1,
            HeldSecret {
                started: Some(started_tx),
                release,
                dropping: Some(dropping_tx),
                retire: Some(retire),
                panic: false,
            },
        ))
        .unwrap();
    signal(started).await;
    drop(driver);
    drop(attempt);
    assert!(
        StateLock::acquire(f.root.path()).is_err(),
        "actual service lease stays locked"
    );
    assert!(
        matches!(lease.try_recv(), Err(oneshot::error::TryRecvError::Empty)),
        "supervisor drop released service lease"
    );
    release_tx.send(()).unwrap();
    signal(dropping).await;
    assert!(
        matches!(lease.try_recv(), Err(oneshot::error::TryRecvError::Empty)),
        "lease released before resource destructor"
    );
    retire_tx.send(()).unwrap();
    signal(lease).await;
    let _successor =
        StateLock::acquire(f.root.path()).expect("actual lease released after retirement");
    assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_driver_panic_drain_still_waits_for_other_real_owner() {
    let f = Fixture::new().await;
    let g = Fixture::new().await;
    let mut driver = Driver::new(2, ()).unwrap();
    let (first_tx, first) = oneshot::channel();
    let (release_first, release) = std::sync::mpsc::channel();
    let mut panicking = driver
        .submit(job(
            &f,
            1,
            HeldSecret {
                started: Some(first_tx),
                release,
                dropping: None,
                retire: None,
                panic: true,
            },
        ))
        .unwrap();
    let (second_tx, second) = oneshot::channel();
    let (release_second, release) = std::sync::mpsc::channel();
    let mut healthy = driver
        .submit(job(
            &g,
            1,
            HeldSecret {
                started: Some(second_tx),
                release,
                dropping: None,
                retire: None,
                panic: false,
            },
        ))
        .unwrap();
    signal(first).await;
    signal(second).await;
    release_first.send(()).unwrap();
    assert!(panicking.completion().await.is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(30), driver.drain())
            .await
            .is_err(),
        "panic must not short circuit sibling drain"
    );
    release_second.send(()).unwrap();
    assert!(matches!(
        healthy.completion().await.unwrap(),
        Err(RunError::Uncertain)
    ));
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), driver.drain())
            .await
            .unwrap(),
        Err(WorkerPanicked)
    );
    assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
    assert_eq!(g.exposure(), ("uncertain".into(), 0, 2000));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_driver_original_deadline_refuses_before_claim_or_secret() {
    let f = Fixture::new().await;
    let mut driver = Driver::new(1, ()).unwrap();
    let mut expired = job(&f, 1, |_: &str| -> coglet_llm::Result<String> {
        panic!("expired secret")
    });
    expired.deadline = Instant::now();
    let mut attempt = driver.submit(expired).unwrap();
    assert!(matches!(
        attempt.completion().await.unwrap(),
        Err(RunError::NotClaimed)
    ));
    driver.drain().await.unwrap();
    let n: i64 = f
        .store
        .db
        .query_row("SELECT COUNT(*) FROM requests", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_driver_cancel_after_committed_pending_read_retires_actual_socket() {
    let f = Fixture::new().await;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (request_tx, request) = oneshot::channel();
    let (closed_tx, closed) = oneshot::channel();
    let peer = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut part = [0; 4096];
        loop {
            let n = socket.read(&mut part).unwrap();
            assert_ne!(n, 0, "complete request must reach the real peer");
            bytes.extend_from_slice(&part[..n]);
            if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = std::str::from_utf8(&bytes[..i]).unwrap();
                let len: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("Content-Length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                if bytes.len() >= i + 4 + len {
                    break;
                }
            }
        }
        let _ = request_tx.send(());
        // Deliberately emit NO response. The owner's audited Read must really
        // return WouldBlock; cancellation must close the original owned socket.
        assert_eq!(
            socket.read(&mut part).unwrap(),
            0,
            "actual owner socket retired"
        );
        let _ = closed_tx.send(());
        bytes
    });
    let mut driver = Driver::new(1, ()).unwrap();
    let mut attempt = driver
        .submit(job(&f, port, |_: &str| Ok("synthetic-secret".into())))
        .unwrap();
    signal(request).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let count: i64 = f.store.db.query_row(
                "SELECT COUNT(*) FROM audit WHERE json_extract(record,'$.method')='memory.provider.poll' AND json_extract(record,'$.phase')='Read'",
                [], |r| r.get(0),
            ).unwrap();
            if count > 0 { break; }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }).await.unwrap();
    attempt.cancel();
    driver.drain().await.unwrap();
    assert!(matches!(
        attempt.completion().await.unwrap(),
        Err(RunError::Uncertain)
    ));
    signal(closed).await;
    assert!(!peer.join().unwrap().is_empty());
    assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
    let results: i64 = f
        .store
        .db
        .query_row(
            "SELECT COUNT(*) FROM requests WHERE reply IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(results, 0);
}

#[test]
fn sole_store_driver_queued_owner_reserves_capacity_and_preserves_original_deadline() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let f = Fixture::new().await;
        let (started_tx, started) = oneshot::channel();
        let (release_tx, release) = std::sync::mpsc::channel();
        let blocker = tokio::task::spawn_blocking(move || {
            let _ = started_tx.send(());
            release.recv_timeout(Duration::from_secs(10)).unwrap();
        });
        signal(started).await;
        let mut driver = Driver::new(1, ()).unwrap();
        let mut queued = job(&f, 1, |_: &str| -> coglet_llm::Result<String> {
            panic!("queued deadline secret")
        });
        queued.deadline = Instant::now() + Duration::from_millis(50);
        let deadline = queued.deadline;
        let mut attempt = driver.submit(queued).unwrap();
        assert_eq!(
            driver.available(),
            0,
            "slot reserved BEFORE blocking scheduling"
        );
        assert!(matches!(
            driver.submit(job(&f, 1, |_: &str| Ok("x".into()))),
            Err(AdmissionError::Full)
        ));
        let count: i64 = f
            .store
            .db
            .query_row("SELECT COUNT(*) FROM requests", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "queued owner has not claimed");
        tokio::time::sleep_until(deadline.into()).await;
        release_tx.send(()).unwrap();
        blocker.await.unwrap();
        assert!(matches!(
            attempt.completion().await.unwrap(),
            Err(RunError::NotClaimed)
        ));
        driver.drain().await.unwrap();
        let count: i64 = f
            .store
            .db
            .query_row("SELECT COUNT(*) FROM requests", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "queueing must not renew the original deadline");
    });
}

#[test]
fn sole_store_driver_queued_supervisor_drop_destroys_resources_before_actual_lease() {
    use crate::operator::socket::StateLock;
    use std::os::unix::fs::PermissionsExt;
    struct NotCalled(Arc<AtomicBool>);
    impl SecretStore for NotCalled {
        fn get(&mut self, _: &str) -> coglet_llm::Result<String> {
            panic!("aborted queued owner ran");
        }
    }
    impl Drop for NotCalled {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    struct CheckRetired {
        resource: Arc<AtomicBool>,
        observed: Option<oneshot::Sender<bool>>,
    }
    impl Drop for CheckRetired {
        fn drop(&mut self) {
            // JoinSet drop aborts this queued task; Tokio can catch a destructor
            // panic without anyone observing its JoinError. Report the value at
            // THIS boundary instead, and assert it on the owning test thread.
            if let Some(observed) = self.observed.take() {
                let _ = observed.send(self.resource.load(Ordering::Acquire));
            }
        }
    }
    struct Lease {
        _lock: StateLock,
        _check: CheckRetired,
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let f = Fixture::new().await;
        std::fs::set_permissions(f.root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let (started_tx, started) = oneshot::channel();
        let (release_tx, release) = std::sync::mpsc::channel();
        let blocker = tokio::task::spawn_blocking(move || {
            let _ = started_tx.send(());
            release.recv_timeout(Duration::from_secs(10)).unwrap();
        });
        signal(started).await;
        let resource = Arc::new(AtomicBool::new(false));
        let (lease_tx, lease) = oneshot::channel();
        let mut driver = Driver::new(
            1,
            Lease {
                _lock: StateLock::acquire(f.root.path()).unwrap(),
                _check: CheckRetired {
                    resource: resource.clone(),
                    observed: Some(lease_tx),
                },
            },
        )
        .unwrap();
        let attempt = driver
            .submit(job(&f, 1, NotCalled(resource.clone())))
            .unwrap();
        assert_eq!(driver.available(), 0);
        drop(driver);
        drop(attempt);
        release_tx.send(()).unwrap();
        blocker.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(5), lease)
                .await
                .expect("queued lease destructor must run")
                .expect("queued lease destructor must report its observation"),
            "lease retired before invocation resources"
        );
        assert!(resource.load(Ordering::Acquire));
        let _successor = StateLock::acquire(f.root.path())
            .expect("queued abort releases actual lease only after resources");
        let count: i64 = f
            .store
            .db
            .query_row("SELECT COUNT(*) FROM requests", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    });
}
