/// Marker present: the journal is down after the DB commit. Recovery after a
/// restart rolls the exact prepared decision forward; the guest never reruns.
fn marker_present<E: SharedEngine>(engine: E, fx: Fx, runs: Option<Arc<AtomicUsize>>) {
    let mut db = fx.db();
    let mut service = fx.service();
    service.enqueue(fx.event(0)).unwrap();
    let mut down = |kind: Publication, _: &StepId| -> Result<(), String> {
        assert_eq!(kind, Publication::Committed);
        Err("journal unavailable".into())
    };
    let error = fx
        .step(&mut service, &mut db, &engine, Some(&mut down))
        .unwrap_err();
    assert!(error.starts_with("held:"), "{error}");
    assert!(service.has_unresolved_attempt());
    assert_eq!(service.records().len(), 0, "nothing published yet");
    assert_eq!(
        fx.count("objects"),
        1,
        "DB commit is the decision, not undone"
    );
    assert!(db.dispatch_fence().is_err());
    // A held decision cannot start another step.
    service.enqueue(fx.event(1)).unwrap();
    assert!(
        fx.step(&mut service, &mut db, &engine, None).is_err(),
        "unreconciled decision must block admission"
    );
    drop((service, db));

    let mut service = fx.service();
    let mut db = fx.db();
    assert!(service.has_unresolved_attempt(), "fence survives restart");
    assert_eq!(service.queued(), 2);
    let id = match service.recover_database(&mut db, None).unwrap() {
        Recovered::RolledForward(id) => id,
        other => panic!("{other:?}"),
    };
    assert_eq!(id.step, 0);
    assert!(!service.has_unresolved_attempt());
    assert_eq!(service.queued(), 1);
    let frames = fx.journal(&service);
    assert_eq!(frames.len(), 1);
    assert_native_payload(&frames[0]);
    let marker: String = fx
        .observer()
        .query_row("SELECT record_hash FROM _coglet_markers", [], |r| r.get(0))
        .unwrap();
    assert_eq!(marker, service.records()[0]["record_hash"]);
    assert_eq!(service.records()[0]["status"], "committed");
    db.dispatch_fence().unwrap();
    // Idempotent: a second recovery and a third open change nothing.
    assert_eq!(
        service.recover_database(&mut db, None).unwrap(),
        Recovered::Nothing
    );
    drop((service, db));
    let service = fx.service();
    assert_eq!(fx.journal(&service), frames);
    assert_eq!(service.queued(), 1, "the second event is still queued");
    assert_eq!(guest_runs(&runs).unwrap_or(1), 1, "no guest rerun");
}
#[test]
fn real_wamr_marker_present_recovers_forward_without_guest() {
    let (engine, fx, runs) = wamr();
    marker_present(engine, fx, runs);
}
#[test]
fn mock_marker_present_recovers_forward_without_guest() {
    let (engine, fx, runs) = mock();
    marker_present(engine, fx, runs);
}

const BLOCK_MARKER: &str = "CREATE TRIGGER block_marker BEFORE INSERT ON _coglet_markers
    BEGIN SELECT RAISE(ABORT,'marker store unavailable'); END";

/// Marker absent: the DB commit failed after prepare. Recovery publishes the
/// host-decided abort for the SAME attempt; the guest is not rerun and the
/// retained wakes are consumed with all guest effects discarded.
fn marker_absent<E: SharedEngine>(engine: E, fx: Fx, runs: Option<Arc<AtomicUsize>>) {
    let mut db = fx.db();
    let mut service = fx.service();
    service.enqueue(fx.event(0)).unwrap();
    fx.observer().execute_batch(BLOCK_MARKER).unwrap();
    let error = fx.step(&mut service, &mut db, &engine, None).unwrap_err();
    assert!(error.starts_with("held:"), "{error}");
    assert!(service.has_unresolved_attempt());
    assert_eq!(service.queued(), 1, "input is retained while held");
    assert_eq!(fx.count("objects"), 0, "unit rolled back with no marker");
    drop((service, db));
    fx.observer()
        .execute_batch("DROP TRIGGER block_marker")
        .unwrap();

    let mut service = fx.service();
    let mut db = fx.db();
    assert!(matches!(
        service.recover_database(&mut db, None).unwrap(),
        Recovered::Aborted(id) if id.step == 0
    ));
    assert!(!service.has_unresolved_attempt());
    assert_eq!(service.queued(), 0, "attempt wakes consumed");
    assert_eq!(service.failed_attempts(), 1);
    assert_eq!((fx.count("objects"), fx.count("outbox")), (0, 0));
    let frames = fx.journal(&service);
    assert_eq!(frames.len(), 1);
    let record = coglet_types::decode("database::db-step-record", &frames[0]).unwrap();
    assert_eq!(field(&record, "status").as_text(), Some("aborted"));
    assert_eq!(
        field(field(&record, "failure"), "kind").as_text(),
        Some("db_recovery_abort")
    );
    assert_eq!(field(&record, "db_before"), field(&record, "db_after"));
    assert_eq!(field(&record, "input_hash"), field(&record, "output_hash"));
    assert_eq!(
        field(&record, "input_files"),
        field(&record, "output_files")
    );
    assert!(field(&record, "actions").as_array().unwrap().is_empty());
    assert_native_payload(&frames[0]); // provisional calls retained verbatim
    db.dispatch_fence().unwrap();
    assert_eq!(
        service.recover_database(&mut db, None).unwrap(),
        Recovered::Nothing
    );
    drop((service, db));
    let mut service = fx.service();
    let mut db = fx.db();
    assert_eq!(fx.journal(&service), frames);
    assert_eq!(service.queued(), 0);
    if runs.is_some() {
        // The chain continues from the abort record; the dispatch effect of
        // the discarded attempt never existed.
        service.enqueue(fx.event(1)).unwrap();
        let next = fx
            .step(&mut service, &mut db, &engine, None)
            .unwrap()
            .unwrap();
        assert_eq!(next["journal"]["step"], 1);
        assert_eq!(
            next["journal"]["previous"],
            service.records()[0]["record_hash"]
        );
        assert_eq!(guest_runs(&runs), Some(2), "one run per admitted event");
    }
}
#[test]
fn real_wamr_marker_absent_aborts_same_attempt_without_guest() {
    let (engine, fx, runs) = wamr();
    marker_absent(engine, fx, runs);
}
#[test]
fn mock_marker_absent_aborts_same_attempt_without_guest() {
    let (engine, fx, runs) = mock();
    marker_absent(engine, fx, runs);
}

/// An unavailable DB (or journal) during recovery holds: the attempt is neither
/// completed nor lost, and nothing is inferred from the failure.
fn database_unavailable<E: SharedEngine>(engine: E, fx: Fx) {
    let mut db = fx.db();
    let mut service = fx.service();
    service.enqueue(fx.event(0)).unwrap();
    fx.observer().execute_batch(BLOCK_MARKER).unwrap();
    assert!(
        fx.step(&mut service, &mut db, &engine, None)
            .unwrap_err()
            .starts_with("held:")
    );
    drop((service, db));
    let observer = fx.observer();
    observer.execute_batch("DROP TRIGGER block_marker").unwrap();

    let mut service = fx.service();
    let mut db = fx.db();
    observer
        .execute_batch("ALTER TABLE _coglet_markers RENAME TO _hidden")
        .unwrap();
    let error = service.recover_database(&mut db, None).unwrap_err();
    assert!(error.starts_with("held:"), "{error}");
    assert!(!db.halted());
    assert!(service.has_unresolved_attempt(), "not completed");
    assert_eq!(service.queued(), 1, "not lost");
    assert_eq!(service.records().len(), 0, "no inferred abort");
    // A held owner admits nothing.
    assert!(fx.step(&mut service, &mut db, &engine, None).is_err());
    // A journal outage during recovery is equally held and non-destructive.
    observer
        .execute_batch("ALTER TABLE _hidden RENAME TO _coglet_markers")
        .unwrap();
    let mut down =
        |_: Publication, _: &StepId| -> Result<(), String> { Err("journal down".into()) };
    let error = service
        .recover_database(&mut db, Some(&mut down))
        .unwrap_err();
    assert!(error.starts_with("held:"), "{error}");
    assert_eq!((service.queued(), service.records().len()), (1, 0));
    assert!(matches!(
        service.recover_database(&mut db, None).unwrap(),
        Recovered::Aborted(_)
    ));
    assert_eq!((service.queued(), service.records().len()), (0, 1));
}
#[test]
fn real_wamr_database_unavailable_holds_and_loses_nothing() {
    let (engine, fx, _) = wamr();
    database_unavailable(engine, fx);
}
#[test]
fn mock_database_unavailable_holds_and_loses_nothing() {
    let (engine, fx, _) = mock();
    database_unavailable(engine, fx);
}
