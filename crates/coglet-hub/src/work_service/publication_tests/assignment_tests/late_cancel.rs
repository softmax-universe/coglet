//! Actual local NONPRIVATE Adapter ownership, not private/provider qualification.
use super::*;
use std::io::Read;

fn cancel_tuple(request: &Value) -> Value {
    let mut value = request.clone();
    value.as_object_mut().unwrap().remove("text");
    value.as_object_mut().unwrap().remove("kind");
    value
}

fn retained(db: &rusqlite::Connection, role: &str) -> (String, Option<String>, String, String) {
    db.query_row(
        "SELECT state,body,terminal,terminal_digest FROM work_router_items WHERE role=?1",
        [role],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .unwrap()
}

fn queue_cancel(root: &Path, request: &Value) {
    let path = root.join("kernel.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    let link: WorkLink = serde_json::from_str(
        &db.query_row(
            "SELECT body FROM work_router_links WHERE role='executor'",
            [],
            |r| r.get::<_, String>(0),
        )
        .unwrap(),
    )
    .unwrap();
    let mut store = Store::open(&path).unwrap();
    store
        .peering_pin_route(&PeerRoutePin {
            household: link.household.clone(),
            sender: link.remote_router.clone(),
            receiver: link.local_router.clone(),
            origin: link.origin.clone(),
            target: link.executor.clone(),
            capability: "intent.cancel".into(),
        })
        .unwrap();
    for layer in AuthorityLayer::ALL {
        store
            .peering_set_layer_grant(layer, "intent.cancel", true)
            .unwrap();
    }
    let route = json!({"method":"peer.route","correlation_id":"96".repeat(16),"household":link.household,"sender":link.remote_router,"receiver":link.local_router,"origin":link.origin,"target":link.executor,"actor":link.recv_actor,"capability":"intent.cancel","deadline":5_000_000u64,"payload":cancel_tuple(request)});
    let input = RouteAdmissionInput {
        mutual_enrollment: true,
        transport_peer_hub: link.remote_router,
        local_router_hub: link.local_router,
        authority_current: true,
        receiver_logical_now: Some(1_000_000),
        limits: PeeringLimits::default(),
    };
    assert_eq!(
        store.peering_admit_route(&input, &route).unwrap()["method"],
        "peer.accepted"
    );
}

#[test]
fn executor_late_cancel_fences_terminal_connection_without_replacing_completion() {
    executor_cancel(false);
}

#[test]
fn executor_late_cancel_suppressed_update_preserves_original_inbox_for_retry() {
    executor_cancel(true);
}

fn executor_cancel(suppress: bool) {
    let (root, mut adapter, mut peer, witness, request) = ready_executor();
    // Provision/admit the genuine original cancel before registering transport;
    // setters correctly refuse provisioning while an owner is outstanding.
    queue_cancel(root.path(), &request);
    let path = root.path().join("kernel.db");
    assert!(adapter.deliver_one().unwrap());
    assert_eq!(
        peer.recv(Duration::from_secs(5)).unwrap().unwrap()["body"]["payload"],
        request
    );
    complete(&mut adapter, &request);
    assert_eq!(
        peer.recv(Duration::from_secs(5)).unwrap().unwrap()["body"]["accepted"],
        true
    );
    adapter.deliver_outcomes().unwrap();
    assert_eq!(
        peer.recv(Duration::from_secs(5)).unwrap().unwrap()["body"]["kind"],
        "action.outcome"
    );
    adapter.link.check_publications().unwrap();
    let extra = adapter.link.publications[0].clone();
    let db = rusqlite::Connection::open(&path).unwrap();
    let before = retained(&db, "executor");
    assert_eq!(before.0, "terminal");
    assert!(before.1.is_none());
    let mut store = Store::open(&path).unwrap();
    if suppress {
        db.execute_batch("CREATE TRIGGER suppress_cancel BEFORE UPDATE ON work_router_items WHEN NEW.cancel=1 AND OLD.cancel=0 BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        assert!(
            store.work_router_ingest_inbox(true).is_err(),
            "suppressed cancellation cannot acknowledge application"
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM peering_inbox", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert!(
            !store
                .work_router_cancel_flag(WorkRole::Executor, request["request"].as_str().unwrap())
                .unwrap()
        );
        adapter.link.check_publications().unwrap();
        db.execute_batch("DROP TRIGGER suppress_cancel").unwrap();
        drop(store);
        store = Store::open(&path).unwrap();
    }
    assert!(matches!(
        store.work_router_ingest_inbox(true).unwrap(),
        crate::work_router::Ingested::Cancel(_)
    ));
    assert!(
        store
            .work_router_cancel_flag(WorkRole::Executor, request["request"].as_str().unwrap())
            .unwrap(),
        "late cancellation must reach the retained actual owner"
    );
    assert_eq!(
        retained(&db, "executor"),
        before,
        "terminal receipt and scrubbed body are immutable"
    );
    assert!(
        adapter.link.check_publications().is_err(),
        "terminal is not transport retirement"
    );
    let operator = Operator::new(root.path(), &witness);
    let revoke = operator.request(&witness);
    assert_eq!(operator.call(&revoke)["receipt"]["state"], "queued");
    assert!(matches!(
        adapter.run(&AtomicBool::new(false)),
        Err(Error::Unavailable)
    ));
    // Nonblocking EOF observation is portable after Darwin peer shutdown too.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match peer.stream.read(&mut [0; 1]) {
            Ok(0) => break,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                std::thread::yield_now()
            }
            other => panic!("expected actual silent EOF, got {other:?}"),
        }
    }
    assert_eq!(active(&path), 1, "cancel/EOF is not last-owner persistence");
    assert_eq!(operator.call(&revoke)["receipt"]["state"], "queued");
    drop(extra);
    assert_eq!(active(&path), 0);
    assert_eq!(operator.call(&revoke)["receipt"]["state"], "applied");
    assert_eq!(retained(&db, "executor"), before);
}

#[test]
fn origin_late_cancel_fences_report_connection_and_keeps_original_terminal() {
    origin_cancel(false);
}

#[test]
fn origin_late_cancel_fences_originally_cancelled_report_connection() {
    origin_cancel(true);
}

#[test]
fn origin_initial_cancellation_report_remains_deliverable_and_owned() {
    let (root, mut adapter, mut peer, _, _) = ready_origin_terminal(|adapter, request| {
        let now = adapter.clocks.now();
        adapter
            .store
            .work_router_cancel(&adapter.witness, &cancel_tuple(request), &now.work)
            .unwrap();
    });
    assert!(adapter.deliver_one().unwrap());
    let frame = peer.recv(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(frame["body"]["payload"]["status"], "cancelled");
    adapter.link.check_publications().unwrap();
    assert_eq!(active(&root.path().join("kernel.db")), 1);
    drop(adapter);
    assert_eq!(peer.stream.read(&mut [0; 1]).unwrap(), 0);
    assert_eq!(active(&root.path().join("kernel.db")), 0);
}

pub(in crate::work_service::publication_tests) fn admit_cancelled_report(
    adapter: &mut Adapter,
    request: &Value,
) {
    let link: WorkLink = serde_json::from_str(
        &adapter
            .store
            .db
            .query_row(
                "SELECT body FROM work_router_links WHERE role='origin'",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap(),
    )
    .unwrap();
    let store = &mut adapter.store;
    store
        .peering_pin_link(&PeerLinkPin {
            household: link.household.clone(),
            local_router: link.local_router.clone(),
            remote_router: link.remote_router.clone(),
            attending: link.local_router.clone(),
        })
        .unwrap();
    store
        .peering_pin_route(&PeerRoutePin {
            household: link.household.clone(),
            sender: link.remote_router.clone(),
            receiver: link.local_router.clone(),
            origin: link.executor.clone(),
            target: link.origin.clone(),
            capability: "intent.report".into(),
        })
        .unwrap();
    store
        .peering_pin_origin_binding(&OriginBinding {
            sender: link.remote_router.clone(),
            origin: link.executor.clone(),
            actor: link.recv_actor.clone(),
            ticket: None,
        })
        .unwrap();
    for layer in AuthorityLayer::ALL {
        store
            .peering_set_layer_grant(layer, "intent.report", true)
            .unwrap();
    }
    let mut report = cancel_tuple(request);
    report["status"] = json!("cancelled");
    report["summary"] = json!("original executor cancelled");
    report["error"] = json!({"code":"cancelled","message":"executor cancelled","retryable":false});
    let route = json!({"method":"peer.route","correlation_id":request["request"],"household":link.household,"sender":link.remote_router,"receiver":link.local_router,"origin":link.executor,"target":link.origin,"actor":link.recv_actor,"capability":"intent.report","deadline":5_000_000u64,"payload":report});
    let input = RouteAdmissionInput {
        mutual_enrollment: true,
        transport_peer_hub: link.remote_router,
        local_router_hub: link.local_router,
        authority_current: true,
        receiver_logical_now: Some(1_000_000),
        limits: PeeringLimits::default(),
    };
    assert_eq!(
        store.peering_admit_route(&input, &route).unwrap()["method"],
        "peer.accepted"
    );
    assert!(matches!(
        store.work_router_ingest_inbox(true).unwrap(),
        crate::work_router::Ingested::Report { terminal: true, .. }
    ));
    assert!(
        !store
            .work_router_cancel_flag(WorkRole::Origin, request["request"].as_str().unwrap())
            .unwrap()
    );
}

/// Cancellation after Link's entry check must still fence the ACTUAL syscall,
/// even when the original cancelled report payload does not change at all.
#[test]
fn origin_originally_cancelled_report_late_cancel_after_entry_emits_no_byte() {
    let mut cancel = None;
    let (root, mut adapter, mut peer, witness, _) = ready_origin_terminal(|adapter, request| {
        admit_cancelled_report(adapter, request);
        cancel = Some(cancel_tuple(request));
    });
    let path = root.path().join("kernel.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    let before = retained(&db, "origin");
    let cancel = cancel.unwrap();
    let callback_path = path.clone();
    let callback_cancel = cancel.clone();
    let callback_clocks = adapter.clocks;
    let (observed_tx, observed_rx) = mpsc::sync_channel(1);
    adapter.link.before_report_write = Some(Box::new(move |offset| {
        assert_eq!(offset, 0, "original cancellation precedes the first byte");
        assert_eq!(active(&callback_path), 1, "actual report owner registered");
        let mut store = Store::open(&callback_path).unwrap();
        store
            .work_router_cancel(&witness, &callback_cancel, &callback_clocks.now().work)
            .unwrap();
        observed_tx.send(()).unwrap();
    }));
    assert!(matches!(adapter.deliver_one(), Err(Error::Unavailable)));
    observed_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut bytes = Vec::new();
    peer.stream.read_to_end(&mut bytes).unwrap();
    assert!(
        bytes.is_empty(),
        "no cancelled report byte may escape the poll fence"
    );
    let after = retained(&db, "origin");
    // The installed materialization path legitimately advances terminal ->
    // reported BEFORE entering Link. Cancellation must preserve that state
    // and the exact terminal evidence; refusing a syscall does not undo it.
    assert_eq!(before.0, "terminal");
    assert_eq!(after.0, "reported");
    assert_eq!((after.1, after.2, after.3), (before.1, before.2, before.3));
    assert!(
        Store::open(&path)
            .unwrap()
            .work_router_cancel_flag(WorkRole::Origin, cancel["request"].as_str().unwrap(),)
            .unwrap()
    );
    assert_eq!(
        active(&path),
        1,
        "actual shutdown is not last-owner retirement"
    );
    drop(adapter);
    assert_eq!(active(&path), 0);
}

fn origin_cancel(remote_cancelled: bool) {
    let (root, mut adapter, mut peer, witness, _) = if remote_cancelled {
        ready_origin_terminal(admit_cancelled_report)
    } else {
        ready_origin()
    };
    assert!(adapter.deliver_one().unwrap());
    let frame = peer.recv(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(frame["body"]["kind"], "intent.report");
    let mut cancel = frame["body"]["payload"].clone();
    // A terminal report has status/error fields; cancellation is only its tuple.
    cancel.as_object_mut().unwrap().retain(|k, _| {
        [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
        ]
        .contains(&k.as_str())
    });
    let path = root.path().join("kernel.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    let before = retained(&db, "origin");
    let mut store = Store::open(&path).unwrap();
    let mut foreign = cancel.clone();
    foreign["turn"] = json!("97".repeat(16));
    assert!(matches!(
        store.work_router_cancel(&witness, &foreign, &adapter.clocks.now().work),
        Err(Error::Denied)
    ));
    adapter.link.check_publications().unwrap();
    db.execute_batch("CREATE TRIGGER fail_cancel_audit BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='work_router.cancel' BEGIN SELECT RAISE(ABORT,'cancel audit'); END;").unwrap();
    assert!(
        matches!(
            store.work_router_cancel(&witness, &cancel, &adapter.clocks.now().work),
            Err(Error::Storage(_))
        ),
        "audit failure must roll back the late fence"
    );
    assert!(
        !store
            .work_router_cancel_flag(WorkRole::Origin, cancel["request"].as_str().unwrap())
            .unwrap()
    );
    adapter.link.check_publications().unwrap();
    db.execute_batch("DROP TRIGGER fail_cancel_audit").unwrap();
    assert_eq!(
        store
            .work_router_cancel(&witness, &cancel, &adapter.clocks.now().work)
            .unwrap(),
        before.0
    );
    assert!(
        adapter.link.check_publications().is_err(),
        "late cancellation fences already-sent report owner"
    );
    assert_eq!(retained(&db, "origin"), before);
    assert_eq!(
        store
            .work_router_cancel(&witness, &cancel, &adapter.clocks.now().work)
            .unwrap(),
        before.0
    );
    drop(adapter);
    assert_eq!(peer.stream.read(&mut [0; 1]).unwrap(), 0);
    assert_eq!(active(&path), 0);
    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert!(
        reopened
            .work_router_cancel_flag(WorkRole::Origin, cancel["request"].as_str().unwrap())
            .unwrap()
    );
    assert_eq!(retained(&db, "origin"), before);
}
