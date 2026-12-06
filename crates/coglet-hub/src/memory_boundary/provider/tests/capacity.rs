use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_abandoned_caller_keeps_capacity_through_secret_and_cleanup() {
    let mut f = Fixture::new().await;
    let capacity = f.capacity.clone();
    let (started_tx, started) = tokio::sync::oneshot::channel();
    let (release_tx, release) = std::sync::mpsc::channel();
    let (done_tx, done) = tokio::sync::oneshot::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let handle = tokio::task::spawn_blocking(move || {
        let call = f.call();
        let mut auth = Synthetic::healthy();
        let mut started_tx = Some(started_tx);
        let mut secret = |_: &str| {
            started_tx.take().unwrap().send(()).unwrap();
            release.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok("credential-unique-canary-7df4".into())
        };
        let result = run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(1),
            &mut secret,
            &control(&worker_stop),
            &mut auth,
            &|| Some(12),
        );
        assert!(matches!(result, Err(RunError::Uncertain)));
        assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
        done_tx.send(()).unwrap();
    });
    tokio::time::timeout(Duration::from_secs(10), started)
        .await
        .unwrap()
        .unwrap();
    handle.abort(); // A running blocking task cannot be aborted by its caller.
    assert_eq!(capacity.slots.available_permits(), 0);
    assert!(capacity.slots.try_acquire().is_err());
    stop.store(true, Ordering::SeqCst);
    assert_eq!(
        capacity.slots.available_permits(),
        0,
        "cancellation is not resource retirement"
    );
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), done)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        capacity.slots.available_permits(),
        1,
        "run returned only after prepared/socket buffers retired"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_capacity_refusal_precedes_claim_secret_and_io() {
    assert!(Capacity::new(0).is_err());
    assert!(Capacity::new(129).is_err());
    let mut f = Fixture::new().await;
    let call = f.call();
    let stop = AtomicBool::new(false);
    let mut auth = Synthetic::healthy();
    let held = f.capacity.slots.try_acquire().unwrap();
    let mut forbidden =
        |_: &str| -> coglet_llm::Result<String> { panic!("capacity refused secret") };
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(1),
            &mut forbidden,
            &control(&stop),
            &mut auth,
            &|| Some(12)
        ),
        Err(RunError::NotClaimed)
    ));
    assert_eq!(
        f.store
            .db
            .query_row("SELECT count(*) FROM requests", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(held);
    assert_eq!(f.capacity.slots.available_permits(), 1);
}
