//! Monitor-worker custody component tests, not ADR-0038 acceptance substitutes.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropped_monitor_worker_refusal_is_sticky_after_recovery() {
    static LIMIT: Semaphore = Semaphore::const_new(1);
    dropped_monitor_verdict(false, &LIMIT).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropped_monitor_worker_panic_is_sticky_after_recovery() {
    static LIMIT: Semaphore = Semaphore::const_new(1);
    dropped_monitor_verdict(true, &LIMIT).await;
}

async fn dropped_monitor_verdict(panics: bool, limit: &'static Semaphore) {
    let checked = Arc::new(std::sync::Mutex::new(tokio::time::Instant::now()));
    let flight = Arc::new(AtomicBool::new(true));
    let refused = watch::channel(false).0;
    let mut observed = refused.subscribe();
    let (entered, ready) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let (c, f, r) = (checked.clone(), flight.clone(), refused.clone());
    let monitor = tokio::spawn(async move {
        revalidate_bounded(
            limit,
            tokio::time::Instant::now() + Duration::from_secs(5),
            InFlight(f),
            c,
            r,
            move || {
                entered.send(()).unwrap();
                held.recv_timeout(Duration::from_secs(3)).unwrap();
                assert!(!panics, "injected detached worker panic");
                false // A transient durable refusal observed by this worker.
            },
        )
        .await
    });
    ready.await.unwrap();
    monitor.abort();
    assert!(monitor.await.unwrap_err().is_cancelled());
    assert!(
        flight.load(Ordering::SeqCst),
        "detached worker retains its slot"
    );
    assert_eq!(limit.available_permits(), 0);
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(2), observed.changed())
        .await
        .unwrap()
        .unwrap();
    assert!(*observed.borrow(), "verdict survives losing its awaiter");
    // A replacement check and restored authority must never clear a refusal.
    revalidate_bounded(
        limit,
        tokio::time::Instant::now() + Duration::from_secs(2),
        InFlight(Arc::new(AtomicBool::new(true))),
        checked,
        refused.clone(),
        || true,
    )
    .await
    .unwrap();
    assert!(*refused.borrow(), "later recovery never clears refusal");
    assert!(!flight.load(Ordering::SeqCst));
    assert_eq!(limit.available_permits(), 1);
}

#[tokio::test]
async fn saturated_revalidation_permits_fail_closed_at_freshness_deadline() {
    static LIMIT: Semaphore = Semaphore::const_new(0);
    let checked = Arc::new(std::sync::Mutex::new(tokio::time::Instant::now()));
    let flight = Arc::new(AtomicBool::new(true));
    let refused = watch::channel(false).0;
    let result = revalidate_bounded(
        &LIMIT,
        tokio::time::Instant::now() + Duration::from_millis(30),
        InFlight(flight.clone()),
        checked.clone(),
        refused.clone(),
        || panic!("no worker may enter without capacity"),
    )
    .await;
    assert!(result.is_err());
    assert!(*refused.borrow());
    assert!(
        !flight.load(Ordering::SeqCst),
        "unstarted worker does not leak slot"
    );
    // Positive control: saturation elsewhere cannot stop an independent limiter.
    static FREE: Semaphore = Semaphore::const_new(1);
    let allowed = watch::channel(false).0;
    revalidate_bounded(
        &FREE,
        tokio::time::Instant::now() + Duration::from_secs(2),
        InFlight(Arc::new(AtomicBool::new(true))),
        checked,
        allowed.clone(),
        || true,
    )
    .await
    .unwrap();
    assert!(!*allowed.borrow());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stalled_revalidation_worker_times_out_without_releasing_its_bounds() {
    static LIMIT: Semaphore = Semaphore::const_new(1);
    let checked = Arc::new(std::sync::Mutex::new(tokio::time::Instant::now()));
    let flight = Arc::new(AtomicBool::new(true));
    let refused = watch::channel(false).0;
    let (entered, ready) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let (c, f, r) = (checked, flight.clone(), refused.clone());
    let monitor = tokio::spawn(async move {
        revalidate_bounded(
            &LIMIT,
            tokio::time::Instant::now() + Duration::from_millis(200),
            InFlight(f),
            c,
            r,
            move || {
                entered.send(()).unwrap();
                held.recv_timeout(Duration::from_secs(3)).unwrap();
                true
            },
        )
        .await
    });
    ready.await.unwrap();
    assert!(monitor.await.unwrap().is_err());
    assert!(*refused.borrow());
    assert!(flight.load(Ordering::SeqCst));
    assert_eq!(
        LIMIT.available_permits(),
        0,
        "timeout cannot release worker custody"
    );
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while flight.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(LIMIT.available_permits(), 1);
    assert!(
        *refused.borrow(),
        "late success never clears timed-out refusal"
    );
}
