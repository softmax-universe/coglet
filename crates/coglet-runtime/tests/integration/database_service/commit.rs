/// The enqueue call's payload is exact native CBOR, not a JSON approximation.
fn assert_native_payload(frame: &[u8]) {
    let record = coglet_types::decode("database::db-step-record", frame).unwrap();
    let calls = field(&record, "calls").as_array().unwrap();
    let call = calls
        .iter()
        .find(|c| {
            field(c, "op").as_text() == Some("db")
                && field(field(c, "argument"), "operation").as_text() == Some("enqueue")
        })
        .unwrap();
    let payload = field(field(call, "argument"), "payload");
    assert_eq!(field(payload, "blob").as_text(), Some("deadbeef"));
    assert_eq!(
        field(payload, "big").as_integer().map(u128::try_from),
        Some(Ok(u64::MAX as u128))
    );
    // Calls remain invocation ordered, ordinary and DB calls interleaved.
    let ops: Vec<_> = calls
        .iter()
        .map(|c| field(c, "op").as_text().unwrap())
        .collect();
    assert_eq!(ops, ["db", "db", "emit", "db"]);
}

fn commit_and_reopen<E: SharedEngine>(engine: E, fx: Fx, runs: Option<Arc<AtomicUsize>>) {
    let (mut db, service, result) = first_step(&fx, &engine);
    assert_eq!(result["journal"]["version"], "1.1");
    assert_eq!(result["journal"]["status"], "committed");
    assert_eq!(service.queued(), 0);
    db.dispatch_fence().unwrap();
    assert_eq!((fx.count("objects"), fx.count("outbox")), (1, 1));
    // Exact bytes: the result's raw record, the WAL export and the marker agree.
    let frames = fx.journal(&service);
    assert_eq!(frames.len(), 1);
    assert_eq!(hex::encode(&frames[0]), result["record_raw"]);
    assert_native_payload(&frames[0]);
    let marker: String = fx
        .observer()
        .query_row("SELECT record_hash FROM _coglet_markers", [], |r| r.get(0))
        .unwrap();
    assert_eq!(marker, result["journal"]["record_hash"]);
    // The outbox row holds the same native payload bytes.
    let stored: String = fx
        .observer()
        .query_row("SELECT payload_cbor_hex FROM outbox", [], |r| r.get(0))
        .unwrap();
    assert!(stored.contains("1bffffffffffffffff"), "{stored}");
    // WAL projection is a derived view; the uint64 survives it exactly.
    assert!(
        service.records()[0]
            .to_string()
            .contains("18446744073709551615")
    );
    drop((service, db));

    // Restart: full validation of WAL state against the exact bytes.
    let mut service = fx.service();
    let mut db = fx.db();
    assert!(!service.has_unresolved_attempt());
    assert_eq!(service.queued(), 0);
    assert_eq!(fx.journal(&service), frames);
    assert_eq!(service.records()[0], result["journal"]);
    assert_eq!(
        service.recover_database(&mut db, None).unwrap(),
        Recovered::Nothing
    );
    assert!(
        fx.step(&mut service, &mut db, &engine, None)
            .unwrap()
            .is_none()
    );
    if runs.is_some() {
        // Continue the chain across the restart with a read-only DB step.
        service.enqueue(fx.event(1)).unwrap();
        let second = fx
            .step(&mut service, &mut db, &engine, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            second["journal"]["previous"],
            result["journal"]["record_hash"]
        );
        assert_eq!(
            second["journal"]["db_before"],
            second["journal"]["db_after"]
        );
        assert_eq!(fx.journal(&service).len(), 2);
        assert_eq!(guest_runs(&runs), Some(2));
    }
    // The ordinary effect is part of the prepared full state.
    assert_eq!(service.records()[0]["actions"].as_array().unwrap().len(), 1);
}

#[test]
fn real_wamr_service_commits_exact_native_record_and_reopens() {
    let (engine, fx, runs) = wamr();
    commit_and_reopen(engine, fx, runs);
}
#[test]
fn mock_service_commits_exact_native_record_and_reopens() {
    let (engine, fx, runs) = mock();
    commit_and_reopen(engine, fx, runs);
}
