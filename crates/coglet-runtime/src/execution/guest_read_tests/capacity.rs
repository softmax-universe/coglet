fn capacity_fixture() -> (
    tempfile::TempDir,
    Arc<Mutex<RuntimeService>>,
    SurfaceSession,
    Vec<u8>,
) {
    let dir = tempfile::tempdir().unwrap();
    let (mut setup, _, catalog) = fixture(false);
    setup["manifest"]["budgets"]["max_events"] = json!(512);
    setup["inputs"]["budgets"]["max_events"] = json!(512);
    let service = configured_service(
        RuntimeService::open_with_catalog(&dir.path().join("wal"), &setup, 512, catalog).unwrap(),
        &setup,
    );
    let mut session = session(&service, 1);
    session.pump_dispatch(0).unwrap();
    session.pop().unwrap();
    let raw = cbor(&json!({"type":"read_reply","body":{
        "correlation_id":"b".repeat(32),"ok":true,"value":{},"snapshot":9}}))
    .unwrap();
    (dir, service, session, raw)
}

#[test]
fn guest_read_reply_at_capacity_waits_for_a_step() {
    let (_dir, service, mut session, raw) = capacity_fixture();
    {
        let mut locked = service.lock().unwrap();
        crate::execution::inbox_admission_tests::fill(&mut locked.state, 0);
        let filled = locked.state.clone();
        locked.commit_dispatch(filled).unwrap();
    }
    let snapshot = || serde_json::to_value(&service.lock().unwrap().state).unwrap();
    let before = snapshot();
    assert_eq!(session.send(&raw, 0), 1);
    assert!(!session.is_closed());
    assert!(snapshot() == before, "refusal advanced state");

    session.pump_dispatch(0).unwrap();
    assert!(service.lock().unwrap().state.staged_boundary.is_none());
    assert_eq!(session.send(&raw, 0), 0);
    let messages = inbox(&service.lock().unwrap());
    assert!(messages.len() > 1, "the filled rows were consumed, not lost");
    let reply = &messages.last().unwrap()["event"];
    assert_eq!(reply["kind"], guest_read::REPLY);
    assert_eq!(reply["payload"]["ok"], true);
}

#[test]
fn guest_read_reply_refused_with_nothing_to_drain_stays_fatal() {
    let (_dir, service, mut session, raw) = capacity_fixture();
    // Two unfinished actions reserve more than the budget even for an empty
    // inbox, so no step would make room and a retry could never succeed.
    {
        let mut locked = service.lock().unwrap();
        assert!(locked.state.staged_boundary.is_none());
        for id in ["7", "8"] {
            locked
                .state
                .runtime
                .pending_actions
                .insert(id.repeat(32), json!({}));
        }
    }
    assert_eq!(session.send(&raw, 0), -2);
    assert!(session.is_closed());
}
