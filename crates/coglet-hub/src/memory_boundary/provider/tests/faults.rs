use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_independent_revoke_during_real_response_wait() {
    let mut f = Fixture::new().await;
    let call = f.call();
    let stop = AtomicBool::new(false);
    let mut auth = Synthetic::healthy();
    let path = f.root.path().join("kernel.db");
    let hub = f.w.hub;
    let (port, task) = server(
        move || {
            Authority::open(path).unwrap().revoke_peer(hub).unwrap();
        },
        body(),
    );
    let mut secret = |_: &str| Ok("credential-unique-canary-7df4".into());
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(port),
            &mut secret,
            &control(&stop),
            &mut auth,
            &|| Some(12)
        ),
        Err(RunError::Uncertain)
    ));
    assert!(!task.join().unwrap().is_empty());
    assert_eq!(auth.retain_count.get(), 0);
    assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_real_retention_commit_failure_preserves_uncertain() {
    let mut f = Fixture::new().await;
    let call = f.call();
    let stop = AtomicBool::new(false);
    let mut auth = Synthetic::healthy();
    f.store.db.execute_batch("PRAGMA foreign_keys=ON;
        CREATE TABLE injected_parent(id INTEGER PRIMARY KEY);
        CREATE TABLE injected_child(parent INTEGER REFERENCES injected_parent(id) DEFERRABLE INITIALLY DEFERRED);
        CREATE TRIGGER injected_commit AFTER INSERT ON audit WHEN json_extract(NEW.record,'$.method')='memory.provider.retain'
        BEGIN INSERT INTO injected_child VALUES(7); END;").unwrap();
    let (port, task) = server(|| {}, body());
    let mut secret = |_: &str| Ok("credential-unique-canary-7df4".into());
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(port),
            &mut secret,
            &control(&stop),
            &mut auth,
            &|| Some(12)
        ),
        Err(RunError::Uncertain)
    ));
    assert!(!task.join().unwrap().is_empty());
    assert_eq!(
        auth.retain_count.get(),
        2,
        "settlement ran, actual outer COMMIT failed"
    );
    assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
    assert_eq!(
        f.store
            .db
            .query_row("SELECT count(*) FROM injected_child", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(f.store.db.query_row("SELECT count(*) FROM audit WHERE json_extract(record,'$.method')='memory.provider.retain'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_write_phase_and_foreign_session_refuse_actual_bytes() {
    let mut f = Fixture::new().await;
    let call = f.call();
    let stop = AtomicBool::new(false);
    let mut auth = Synthetic {
        deny: Some(Phase::Write),
        ..Synthetic::healthy()
    };
    let (port, task) = server(|| {}, body());
    let mut secret = |_: &str| Ok("credential-unique-canary-7df4".into());
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(port),
            &mut secret,
            &control(&stop),
            &mut auth,
            &|| Some(12)
        ),
        Err(RunError::Uncertain)
    ));
    assert!(
        task.join().unwrap().is_empty(),
        "connection exists, but no request byte crossed Write refusal"
    );
    assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
    let foreign = Fixture::new().await;
    let mut forbidden = |_: &str| -> coglet_llm::Result<String> {
        panic!("foreign Session must refuse before secret")
    };
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &foreign.pin,
            &f.w,
            &f.intent,
            &call,
            config(port),
            &mut forbidden,
            &control(&stop),
            &mut Synthetic::healthy(),
            &|| Some(13)
        ),
        Err(RunError::NotClaimed)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_actual_callback_holds_writer_and_commits_pending_highwater() {
    let mut f = Fixture::new().await;
    let call = f.call();
    let stop = AtomicBool::new(false);
    let mut auth = Synthetic::healthy();
    let mut failed_secret = |_: &str| Err("synthetic unavailable".into());
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(1),
            &mut failed_secret,
            &control(&stop),
            &mut auth,
            &|| Some(12)
        ),
        Err(RunError::Uncertain)
    ));
    let path = f.root.path().join("kernel.db");
    let pins = binding(&config(1), &auth).unwrap();
    let clock = || Some(13);
    let mut owner = Owner {
        store: &mut f.store,
        session: &f.pin,
        witness: &f.w,
        intent: &f.intent,
        call: &call,
        binding: &pins,
        authority: &mut auth,
        clock: &clock,
    };
    let pending = owner
        .with_writer(Phase::Read, &control(&stop), |_| {
            let independent = Connection::open(&path).unwrap();
            independent.busy_timeout(Duration::ZERO).unwrap();
            let error = independent.execute_batch("BEGIN IMMEDIATE").unwrap_err();
            assert_eq!(
                error.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseBusy)
            );
            Ok(std::task::Poll::<()>::Pending)
        })
        .unwrap();
    assert!(pending.is_pending());
    let independent = Connection::open(path).unwrap();
    assert_eq!(
        independent
            .query_row("SELECT high FROM scoped_memory_clock", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "13"
    );
    independent
        .execute_batch("BEGIN IMMEDIATE;ROLLBACK")
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_corrupt_reservation_refuses_before_connect() {
    let mut f = Fixture::new().await;
    let call = f.call();
    let stop = AtomicBool::new(false);
    let mut auth = Synthetic::healthy();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let path = f.root.path().join("kernel.db");
    let mut secret = |_: &str| {
        Connection::open(&path)
            .unwrap()
            .execute("UPDATE accounts SET reserved=0", [])
            .unwrap();
        Ok("credential-unique-canary-7df4".into())
    };
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(port),
            &mut secret,
            &control(&stop),
            &mut auth,
            &|| Some(12)
        ),
        Err(RunError::Uncertain)
    ));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(
        f.store
            .db
            .query_row("SELECT state FROM requests", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "uncertain"
    );
}
