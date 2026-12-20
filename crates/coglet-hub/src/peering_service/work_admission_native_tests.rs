//! Native WAMR origin + encrypted Service calibration + durable ordinary ingress.
use super::*;
use coglet_runtime::{SurfaceBinding, SurfaceSession, WorkExecutionEvidence};
#[cfg(feature = "installed-work-host")]
pub(super) async fn installed_worker(
    mut r: super::super::correlation_receiver::Receiver,
    executor: &NativeSource,
    peer: &PeeringSession,
    origin_store: &Arc<Mutex<Store>>,
    origin_witness: &Witness,
    origin_runtime: &RuntimeRef,
) {
    use crate::work_router::WorkRole;
    let request: String = r
        .store
        .db
        .query_row(
            "SELECT request FROM work_router_items WHERE role='executor'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    allow_route(&mut r.store, &r.link, true, "intent.report");
    r.store.peering_pin_origin_binding(&fixture(json!({"sender":r.link.local_router,"origin":r.link.executor,"actor":r.link.send_actor,"ticket":null}))).unwrap();
    let w = r.witness;
    let provider_witness = Witness {
        target: w.target.clone(),
        scope: w.scope.clone(),
        grant: w.grant.clone(),
        ..w
    };
    let store = Arc::new(Mutex::new(r.store));
    {
        let mut runtime = executor.runtime.lock().unwrap();
        runtime
            .bind_entry_authority(Arc::new(crate::runtime_entry::StoreEntryAuthority::new(
                store.clone(),
                provider_witness,
                Arc::new(|| wall_clock().unix_s),
            )))
            .unwrap();
        let mut config: coglet_runtime::NativeSchedule = schedule(&executor.setup);
        config.runtime_bytes = 16 * 1024 * 1024;
        config.stack_bytes = 65_536;
        runtime.enable_native(config).unwrap();
    }
    let worker =
        crate::installed_work::Executor::new(executor.runtime.clone(), w, source()).unwrap();
    let operation = worker.run(store.clone(), peer.clone());
    let completed = async {
        let until = Instant::now() + Duration::from_secs(4);
        loop {
            let accepted = store.lock().unwrap().db.query_row("SELECT EXISTS(SELECT 1 FROM work_router_msgs WHERE role='executor' AND request=?1 AND kind='report' AND state='accepted')", [&request], |r| r.get::<_, bool>(0)).unwrap();
            if accepted {
                break;
            }
            assert!(Instant::now() < until, "installed worker did not report");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        result = operation => panic!("installed worker ended before report: {result:?}"),
        () = completed => {},
    }
    {
        let mut origin = origin_store.lock().unwrap();
        assert_eq!(
            origin
                .work_router_state(WorkRole::Origin, &request)
                .unwrap()
                .as_deref(),
            Some("terminal")
        );
        let report = origin
            .work_router_take_report(
                origin_witness,
                &request,
                true,
                &WorkClock {
                    unix_s: wall_clock().unix_s,
                    logical_us: Some(origin_runtime.lock().unwrap().supervised_now().unwrap()),
                },
            )
            .unwrap();
        assert_eq!(report["status"], "succeeded");
        let runtime = executor.runtime.lock().unwrap();
        let record = runtime.records().last().unwrap();
        assert_eq!(record["status"], "committed");
        assert!(record["usage"]["compute"].as_u64().unwrap() > 0);
        assert_eq!(record["actions"][0]["args"], report);
        assert_eq!(
            runtime
                .records()
                .iter()
                .filter(|r| r["events"]
                    .as_array()
                    .is_some_and(|es| es.iter().any(|e| e["payload"]["request"] == request)))
                .count(),
            1
        );
    }
    assert!(worker.run(store.clone(), peer.clone()).await.is_err());
}
pub(super) fn source() -> String {
    format!("surface:{}", "cd".repeat(32))
}
pub(super) fn configure(setup: &mut Value, coglet: &str) {
    setup["manifest"]["subscriptions"] = json!(["intent.assign"]);
    setup["initial_files"]["/code/fast-loop/work.json"] =
        json!(hex::encode(serde_json::to_vec(&json!({
        "owner":format!("coglet:{}", "0b".repeat(32)),"executor":coglet,"router_source":source()
    })).unwrap()));
}
pub(super) fn configure_guest(setup: &mut Value, coglet: &str) {
    setup["manifest"]["required_capabilities"] = json!(["intent.assign", "intent.complete"]);
    setup["inputs"]["grants"] = json!(["intent.assign", "intent.complete"]);
    setup["manifest"]["budgets"]["compute"] = json!(100_000_000);
    setup["manifest"]["budgets"]["memory_pages"] = json!(1024);
    setup["manifest"]["budgets"]["host_bytes"] = json!(8_000_000);
    setup["inputs"]["budgets"] = setup["manifest"]["budgets"].clone();
    setup["initial_files"]["/code/fast-loop/work.json"] =
        json!(hex::encode(serde_json::to_vec(&json!({
        "catalog_sha256":"7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
        "owner":format!("coglet:{}", "0b".repeat(32)),"executor":coglet,"router_source":source(),
        "llm_sender":format!("hub:{}", "ab".repeat(32)),"route":"subscription"
    })).unwrap()));
}
use super::work_fixture::{fixture, schedule};
type RuntimeRef = Arc<Mutex<RuntimeService>>;
type OriginReturn<'a> = (&'a Arc<Mutex<Store>>, &'a Witness, &'a RuntimeRef);
fn wall_clock() -> WorkClock {
    WorkClock {
        unix_s: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|v| v.as_secs()),
        logical_us: None,
    }
}
fn allow_route(s: &mut Store, l: &WorkLink, returning: bool, capability: &str) {
    use crate::peering::AuthorityLayer;
    let (send, recv, origin, target) = if returning {
        (&l.local_router, &l.remote_router, &l.executor, &l.origin)
    } else {
        (&l.remote_router, &l.local_router, &l.origin, &l.executor)
    };
    applied! { s.peering_pin_route(&fixture(json!({"household":l.household,
    "sender":send,"receiver":recv,"origin":origin,"target":target,
    "capability":capability}))); };
    for layer in AuthorityLayer::ALL {
        s.peering_set_layer_grant(layer, capability, true).unwrap();
    }
}
pub(super) async fn execute(
    r: super::super::correlation_receiver::Receiver,
    executor: &NativeSource,
    peer: &PeeringSession,
    evidence: WorkExecutionEvidence,
    deliver: Option<OriginReturn<'_>>,
) {
    use crate::work_router::{MsgKind::Report, WorkRole::Executor};
    let id = evidence.request();
    let deadline = evidence.deadline().local_deadline;
    let body = evidence.request_body();
    let origin_ahead =
        evidence.deadline().mapping.origin_sample > evidence.deadline().mapping.executor_after;
    let offset = Some(if origin_ahead { i64::MIN } else { i64::MAX });
    let rt = &executor.runtime;
    let mut session = router(rt, &evidence.deadline().mapping.executor);
    let event = json!({"source":source(),"kind":"intent.assign","seq":1,
        "logical_time":rt.lock().unwrap().supervised_now().unwrap(),
        "correlation_id":evidence.correlation(),"payload":body});
    let w = r.witness;
    let store = Arc::new(Mutex::new(r.store));
    let wal = || std::fs::read(&executor.path).unwrap();
    let before = wal();
    for missing in [json!(null), event.clone()] {
        let mut s = store.lock().unwrap();
        let mut called = false;
        refused! { s.with_runtime_work_authority(&w.target, &w, &missing, deadline, &|| Some(100),
        &mut |_| { called = true; Ok(()) }); };
        assert!(!called);
        assert!(s.db.is_autocommit());
    }
    {
        let mut s = store.lock().unwrap();
        s.db.execute_batch("CREATE TRIGGER suppress_work_custody BEFORE INSERT ON work_execution_custody BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        let tx = s.db.transaction().unwrap();
        for report in [false, true] {
            assert! { crate::work_router::work_admission::report_receiver(&tx, id, Some((rt, peer)), report, wall_clock().unix_s).unwrap().is_none() };
        }
        tx.rollback().unwrap();
        assert! { matches!(s.work_executor_admit(&w, rt, &session, peer, &event, evidence.clone()), Err(Error::Unavailable)) };
        equal! { s.work_router_state(Executor, id).unwrap().as_deref() => Some("claimed"); };
        applied! { s.db.execute_batch("DROP TRIGGER suppress_work_custody"); };
    }
    // A known pre-entry busy refusal cannot burn custody or touch either WAL.
    {
        let _busy = rt.lock().unwrap();
        let mut s = store.lock().unwrap();
        assert!(
            !s.work_executor_try_admit(&w, rt, &session, peer, &event, evidence.clone())
                .unwrap()
        );
        equal! { s.work_router_state(Executor, id).unwrap().as_deref() => Some("claimed"); };
        let retained: i64 =
            s.db.query_row(
                "SELECT COUNT(*) FROM work_execution_custody WHERE request=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(retained, 0);
    }
    equal! { wal() => before; };
    applied! { store.lock().unwrap().work_executor_admit(&w, rt, &session, peer, &event, evidence.clone()); };
    let admitted = wal();
    let clock = WorkClock {
        unix_s: Some(100),
        logical_us: Some(rt.lock().unwrap().supervised_now().unwrap()),
    };
    {
        let mut s = store.lock().unwrap();
        refused! { s.work_router_assign(id, true, &clock); };
        let tx = s.db.transaction().unwrap();
        assert! { crate::work_router::work_admission::report_receiver(&tx, id, Some((rt, peer)), false, wall_clock().unix_s).unwrap().is_none() };
        tx.rollback().unwrap();
        refused! { s.work_router_assign_for(&w, id, true, &clock); };
        let mut reopened = Store::open(r._dir.path().join("kernel.db")).unwrap();
        refused! { reopened .work_router_assign_for(&w, id, true, &clock); };
    }
    equal! { wal() => admitted; };
    {
        let mut runtime = rt.lock().unwrap();
        applied! {
            runtime.bind_entry_authority(Arc::new(crate::runtime_entry::StoreEntryAuthority::new(
                store.clone(), Witness { target:w.target.clone(), scope:w.scope.clone(), grant:w.grant.clone(), ..w },
                Arc::new(|| wall_clock().unix_s))));
            runtime.enable_native(schedule(&executor.setup));
        };
    }
    let now = rt.lock().unwrap().supervised_now().unwrap();
    session.pump_dispatch(now).unwrap();
    let completion = {
        let runtime = rt.lock().unwrap();
        let record = runtime.records().last().unwrap();
        equal! { record["status"] => "committed"; };
        assert!(record["usage"]["compute"].as_u64().unwrap() > 0);
        let actions = record["actions"].as_array().unwrap();
        assert_eq!(actions.len(), 1, "{record}");
        let completion = &actions[0];
        equal! { completion["capability"] => "intent.complete"; };
        equal! { completion["deadline"] => deadline; };
        equal! { completion["correlation_id"] => evidence.correlation(); };
        for k in [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
        ] {
            equal! { completion["args"][k] => body[k]; };
        }
        equal! { completion["args"]["status"] => "succeeded"; };
        let memory = &record["output_files"]["/data/memory-state.json"];
        let remembered = String::from_utf8(hex::decode(memory.as_str().unwrap()).unwrap()).unwrap();
        assert!(remembered.contains("synthetic relay test"));
        completion.clone()
    };
    // Coordinator contention before completion cannot publish or mutate either
    // retained store; the unchanged original may progress after the guard drops.
    {
        let before = wal();
        let _busy = rt.lock().unwrap();
        let mut s = store.lock().unwrap();
        assert!(
            s.work_executor_try_complete_calibrated(&w, rt, id)
                .unwrap()
                .is_none()
        );
        equal! { s.work_router_state(Executor, id).unwrap().as_deref() => Some("assigned"); };
        assert!(s.db.is_autocommit());
        equal! { wal() => before; };
    }
    {
        let mut s = store.lock().unwrap();
        refused! { s.work_router_complete(&w, &completion["args"], &wall_clock()); };
        equal! { s.work_executor_complete_calibrated(&w, rt, id).unwrap() => "terminal"; };
        applied! { s.peering_pin_origin_binding(&fixture(json!({
            "sender":r.link.local_router,"origin":r.link.executor,
            "actor":r.link.send_actor,"ticket":null
        }))); };
        allow_route(&mut s, &r.link, true, "intent.report");
    }
    // A caller snapshot must be used verbatim, including unavailable/rollback
    // clocks. Advance only in this rolled-back transaction, without wall sleeps.
    {
        use crate::work_router::work_admission::report_receiver;
        let mut s = store.lock().unwrap();
        let tx = s.db.transaction().unwrap();
        let high: String = tx
            .query_row("SELECT high FROM scoped_memory_clock WHERE id=1", [], |r| {
                r.get(0)
            })
            .unwrap();
        let sampled = high.parse::<u64>().unwrap() + 1;
        assert!(matches!(
            report_receiver(&tx, id, Some((rt, peer)), true, None),
            Err(Error::Denied)
        ));
        drop(report_receiver(&tx, id, Some((rt, peer)), true, Some(sampled)).unwrap());
        let after: String = tx
            .query_row("SELECT high FROM scoped_memory_clock WHERE id=1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(after, sampled.to_string());
        assert!(matches!(
            report_receiver(&tx, id, Some((rt, peer)), true, Some(sampled - 1)),
            Err(Error::Denied)
        ));
        tx.rollback().unwrap();
    }
    let committed = wal();
    let now = rt.lock().unwrap().supervised_now().unwrap();
    session.pump_dispatch(now).unwrap();
    equal! { wal() => committed; };
    if let Some((origin_store, origin_witness, origin_runtime)) = deliver {
        use crate::work_router::drive::{LiveDriver, LiveLimits};
        let driver = LiveDriver::new(Arc::new(wall_clock), offset, LiveLimits::default())
            .unwrap()
            .for_calibrated_receiver(rt.clone());
        equal! { driver.dispatch(&store, peer, Executor, id, Report).await.unwrap().as_deref() => Some("accepted"); };
        let mut origin = origin_store.lock().unwrap();
        equal! { origin.work_router_ingest_inbox(true).unwrap() => crate::work_router::Ingested::Nothing; };
        equal! { origin .work_router_state(crate::work_router::WorkRole::Origin, id) .unwrap() .as_deref() => Some("terminal"); };
        equal! { origin.work_router_take_report(origin_witness, id, true, &WorkClock {
            unix_s: wall_clock().unix_s, logical_us: Some(origin_runtime.lock().unwrap().supervised_now().unwrap())
        }).unwrap() => completion["args"]; };
        equal! { driver.available() => LiveLimits::default().max_in_flight; };
        return;
    }
    let plan = {
        let mut s = store.lock().unwrap();
        refused! { s.work_router_begin_dispatch(Executor, id, Report, true, offset, true, &wall_clock()); };
        let receiver = Some((rt, peer));
        let clock = wall_clock();
        let (plan, _) = s
            .begin_dispatch_impl(Executor, id, Report, true, offset, true, &clock, receiver)
            .unwrap()
            .unwrap();
        refused! { s.work_router_poll_dispatch(Executor, id, &plan, offset, wall_clock, || panic!( "generic report poll" )); };
        let correlation = plan.route["correlation_id"].as_str().unwrap();
        let retained = |s: &Store| -> (String, Vec<u8>) {
            s.db.query_row(
                "SELECT request_json,cbor_bytes FROM peering_outbound WHERE correlation_id=?1",
                [correlation],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        let before = retained(&s);
        equal! { plan.route["deadline"] => body["deadline"]; };
        refused! { s.peering_prepare_outbound_route(true, plan.route.clone(), offset); };
        equal! { retained(&s) => before; };
        let tx =
            s.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .unwrap();
        let mut old: Value = serde_json::from_str(&before.0).unwrap();
        old["deadline"] = json!(old["deadline"].as_u64().unwrap() + 1);
        let old_json = serde_json::to_string(&old).unwrap();
        let old_cbor = coglet_runtime::cbor(&old).unwrap();
        applied! { tx.execute("UPDATE peering_outbound SET request_json=?1,cbor_bytes=?2 WHERE correlation_id=?3",
        rusqlite::params![old_json, old_cbor, correlation]); };
        assert! { matches!(crate::peering::prepare_outbound_in(&tx, true, plan.route.clone(), offset, true), Err(Error::Denied)) };
        equal! { tx.query_row("SELECT request_json FROM peering_outbound WHERE correlation_id=?1",
        [correlation], |r| r.get::<_, String>(0)).unwrap() => old_json; };
        tx.rollback().unwrap();
        equal! { retained(&s) => before; };
        plan
    };
    let (mut sender, mut reader) = UnixStream::pair().unwrap();
    sender.set_nonblocking(true).unwrap();
    reader.set_nonblocking(true).unwrap();
    let bytes = coglet_runtime::cbor(&plan.route).unwrap();
    let guarded = |write: &mut dyn FnMut() -> std::io::Result<usize>| {
        let mut s = store.lock().unwrap();
        let receiver = Some((rt, peer));
        s.work_router_poll_dispatch_inner(Executor, id, &plan, offset, wall_clock, write, receiver)
    };
    equal! { guarded(&mut || sender.write(&bytes[..3])).unwrap().unwrap() => 3; };
    let mut got = [0; 3];
    reader.read_exact(&mut got).unwrap();
    equal! { got => bytes[..3]; };
    // Genuine socket backpressure, not a fabricated Pending counter.
    let filler = [0; 4096];
    let mut queued = 0;
    loop {
        match sender.write(&filler) {
            Ok(n) => {
                queued += n;
                assert!(queued <= 1024 * 1024);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            other => panic!("{other:?}"),
        }
    }
    equal! { guarded(&mut || sender.write(&bytes[3..])).unwrap().unwrap_err().kind() => std::io::ErrorKind::WouldBlock; };
    if origin_ahead {
        // Authenticated cancel after terminal + partial/Pending is not a new result.
        use crate::peering::RouteAdmissionInput;
        let mut s = store.lock().unwrap();
        allow_route(&mut s, &r.link, false, "intent.cancel");
        let tuple = [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
        ]
        .into_iter()
        .map(|k| (k.to_owned(), body[k].clone()))
        .collect::<serde_json::Map<_, _>>();
        let cancel = json!({"method":"peer.route","correlation_id":"9".repeat(32),"household":r.link.household,
            "sender":r.link.remote_router,"receiver":r.link.local_router,"origin":r.link.origin,"target":r.link.executor,
            "actor":r.link.recv_actor,"capability":"intent.cancel","deadline":body["deadline"],"payload":tuple});
        let input = RouteAdmissionInput {
            mutual_enrollment: true,
            transport_peer_hub: r.link.remote_router.clone(),
            local_router_hub: r.link.local_router.clone(),
            authority_current: true,
            receiver_logical_now: Some(1),
            limits: PeeringLimits::default(),
        };
        equal! { s.peering_admit_route(&input, &cancel).unwrap()["method"] => "peer.accepted"; };
        equal! { s.work_router_ingest_inbox(true).unwrap() => crate::work_router::Ingested::Cancel(id.into()); };
        assert!(s.work_router_cancel_flag(Executor, id).unwrap());
        rt.lock().unwrap().check_calibrated_work(id).unwrap();
    } else {
        // Opposite sign: original native cutoff during backpressure, no renewal.
        let until = Instant::now() + Duration::from_secs(6);
        while rt.lock().unwrap().supervised_now().unwrap() < deadline {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    refused! { guarded(&mut || panic!("cancelled/expired physical write")); };
    let now = rt.lock().unwrap().supervised_now().unwrap();
    session.pump_dispatch(now).unwrap();
    equal! { wal() => committed; };
}
fn send(session: &mut SurfaceSession, runtime: &Arc<Mutex<RuntimeService>>, message: Value) {
    let now = runtime
        .lock()
        .unwrap()
        .supervised_clock_mapping()
        .unwrap()
        .0;
    assert_eq!(
        session.send(&coglet_runtime::cbor(&message).unwrap(), now),
        0,
        "{message}"
    );
    while session.pop().is_some() {}
}
fn router(runtime: &Arc<Mutex<RuntimeService>>, target: &str) -> SurfaceSession {
    let mut session = SurfaceSession::with_service(
        SurfaceBinding::new(source(), vec![target.into()]).unwrap(),
        runtime.clone(),
    )
    .unwrap();
    let now = runtime
        .lock()
        .unwrap()
        .supervised_clock_mapping()
        .unwrap()
        .0;
    send(
        &mut session,
        runtime,
        json!({"type":"hello","body":{"surface":source(),
        "offer":{"versions":["0.2","0.1"]},"clock":now,"correlation_id":"a".repeat(32)}}),
    );
    let cat: Value = serde_json::from_slice(include_bytes!(
        "../../../../spec/catalogs/intent.catalog.v1.json"
    ))
    .unwrap();
    let mut entries = Vec::new();
    for (name, resources) in cat["entries"].as_object().unwrap() {
        let mut entry = json!({"name":name,"events":[],"reads":[],"actions":[],"exclusive":resources,"schemas":{}});
        for (op, spec) in cat["operations"].as_object().unwrap() {
            if spec["entry"] != *name {
                continue;
            }
            let dir = if spec["direction"] == "event" {
                "events"
            } else {
                "actions"
            };
            entry[dir].as_array_mut().unwrap().push(json!(op));
            entry["schemas"][op] = spec["input"].clone();
        }
        entries.push(entry);
    }
    send(
        &mut session,
        runtime,
        json!({"type":"capabilities","body":{"revision":1,"clock":now,
        "entries":entries,"correlation_id":"b".repeat(32)}}),
    );
    send(
        &mut session,
        runtime,
        json!({"type":"grants","body":{"epoch":1,"entries":[{
        "coglet":target,"operations":["intent.assign","intent.complete"],"resources":[],"expires":now+30_000_000}],
        "correlation_id":"c".repeat(32)}}),
    );
    session
}

pub(super) fn qualify(
    mut r: super::super::correlation_receiver::Receiver,
    executor: &NativeSource,
    origin: &WorkLink,
    peer: &PeeringSession,
    evidence: WorkExecutionEvidence,
) {
    use crate::peering::AuthorityLayer;
    use crate::work_router::WorkRole;
    let session = router(&executor.runtime, &origin.executor);
    let time = executor.runtime.lock().unwrap().supervised_now().unwrap();
    let event = json!({"source":source(),"kind":"intent.assign","seq":1,"logical_time":time,
        "correlation_id":evidence.correlation(),"payload":evidence.request_body()});
    let before = std::fs::read(&executor.path).unwrap();
    for key in [
        "request", "owner", "executor", "turn", "call", "epoch", "deadline", "kind", "text",
    ] {
        let mut wrong = event.clone();
        wrong["payload"][key] = json!("changed");
        assert!(
            r.store
                .work_executor_admit(
                    &r.witness,
                    &executor.runtime,
                    &session,
                    peer,
                    &wrong,
                    evidence.clone()
                )
                .is_err(),
            "{key}"
        );
    }
    let mut wrong = event.clone();
    wrong["correlation_id"] = json!(evidence.request());
    assert!(
        r.store
            .work_executor_admit(
                &r.witness,
                &executor.runtime,
                &session,
                peer,
                &wrong,
                evidence.clone()
            )
            .is_err()
    );
    r.store
        .peering_set_layer_grant(AuthorityLayer::ReceivingPolicy, "intent.request", false)
        .unwrap();
    assert!(
        r.store
            .work_executor_admit(
                &r.witness,
                &executor.runtime,
                &session,
                peer,
                &event,
                evidence.clone()
            )
            .is_err()
    );
    r.store
        .peering_set_layer_grant(AuthorityLayer::ReceivingPolicy, "intent.request", true)
        .unwrap();
    assert_eq!(
        r.store
            .work_router_state(WorkRole::Executor, evidence.request())
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    assert_eq!(std::fs::read(&executor.path).unwrap(), before);
    r.store
        .work_executor_admit(
            &r.witness,
            &executor.runtime,
            &session,
            peer,
            &event,
            evidence.clone(),
        )
        .unwrap();
    executor
        .runtime
        .lock()
        .unwrap()
        .check_calibrated_work(evidence.request())
        .unwrap();
    assert_eq!(
        r.store
            .work_router_state(WorkRole::Executor, evidence.request())
            .unwrap()
            .as_deref(),
        Some("assigned")
    );
    assert!(
        r.store
            .work_executor_original(&r.witness, evidence.request())
            .is_err()
    );
    let admitted = std::fs::read(&executor.path).unwrap();
    assert!(admitted.starts_with(&before));

    for seq in [1, 2] {
        let mut retry = event.clone();
        retry["seq"] = json!(seq);
        assert!(
            r.store
                .work_executor_admit(
                    &r.witness,
                    &executor.runtime,
                    &session,
                    peer,
                    &retry,
                    evidence.clone()
                )
                .is_err()
        );
    }
    // Admission does not silently enable any native guest/scheduler execution.
    let mut runtime = executor.runtime.lock().unwrap();
    let mut engine = coglet_runtime::MockEngine::new(json!([]));
    assert!(
        runtime
            .run_next(&executor.setup["inputs"], &mut engine)
            .unwrap_err()
            .contains("calibrated Work requires joined native execution")
    );
    drop(runtime);
    assert_eq!(std::fs::read(&executor.path).unwrap(), admitted);
    // A second valid Store must not burn assignment while the original
    // receiver still has an unconsumed request. Reopen cannot clear that queue.
    let mut lost = super::super::correlation_receiver::receiver_route(
        origin,
        &json!({
        "method":"peer.route","correlation_id":evidence.correlation(),"household":origin.household,
        "sender":origin.local_router,"receiver":origin.remote_router,"origin":origin.origin,"target":origin.executor,
        "actor":origin.send_actor,"capability":"intent.request","deadline":evidence.request_body()["deadline"],"payload":evidence.request_body()}),
    );

    assert!(
        lost.store
            .work_executor_admit(
                &lost.witness,
                &executor.runtime,
                &session,
                peer,
                &event,
                evidence.clone()
            )
            .is_err()
    );
    assert_eq!(
        lost.store
            .work_router_state(WorkRole::Executor, evidence.request())
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    let path = lost._dir.path().join("kernel.db");
    drop(lost.store);
    let mut reopened = Store::open(path).unwrap();
    assert!(
        reopened
            .work_executor_admit(
                &lost.witness,
                &executor.runtime,
                &session,
                peer,
                &event,
                evidence.clone()
            )
            .is_err()
    );
    r.authority.revoke_peer(r.witness.hub).unwrap();
    assert!(
        r.store
            .work_executor_admit(
                &r.witness,
                &executor.runtime,
                &session,
                peer,
                &event,
                evidence
            )
            .is_err()
    );
    assert_eq!(std::fs::read(&executor.path).unwrap(), admitted);
}

pub(super) async fn execute_ask(
    r: super::super::correlation_receiver::Receiver,
    executor: &NativeSource,
    peer: &PeeringSession,
    evidence: WorkExecutionEvidence,
    mode: &str,
) {
    use crate::work_router::work_admission::ask::{self, AskPolicy};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicUsize::new(0));
    let done = stop.clone();
    let observed = calls.clone();
    let address = listener.local_addr().unwrap();
    let status = if mode == "uncertain" { 503 } else { 200 };
    let server = std::thread::spawn(move || {
        while !done.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    observed.fetch_add(1, Ordering::AcqRel);
                    stream
                        .set_read_timeout(Some(Duration::from_millis(500)))
                        .unwrap();
                    let mut buf = [0; 16384];
                    let _ = stream.read(&mut buf);
                    let body = r#"{"choices":[{"message":{"content":"synthetic answer"}}],"usage":{"prompt_tokens":1,"completion_tokens":2}}"#;
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(1))
                }
                Err(_) => break,
            }
        }
    });
    let policy = AskPolicy {
        route: "subscription".into(),
        sender: format!("hub:{}", "ab".repeat(32)),
        provider: "injected-loopback".into(),
        endpoint: format!("http://{address}/v1/chat/completions"),
        model: "fixture".into(),
        secret_name: "injected".into(),
        max_output_tokens: 16,
        max_prompt_bytes: 4096,
        input_micro_per_token: 1,
        output_micro_per_token: 1,
        timeout_ms: 1000,
        budget: 10000,
    };
    let id = evidence.request().to_owned();
    let mut session = router(&executor.runtime, &evidence.deadline().mapping.executor);
    let event = json!({"source":source(),"kind":"intent.assign","seq":1,
        "logical_time":executor.runtime.lock().unwrap().supervised_now().unwrap(),"correlation_id":evidence.correlation(),"payload":evidence.request_body()});
    let w = r.witness;
    let authority_witness = Witness {
        target: w.target.clone(),
        scope: w.scope.clone(),
        grant: w.grant.clone(),
        ..w
    };
    let store = Arc::new(Mutex::new(r.store));
    store
        .lock()
        .unwrap()
        .work_ask_provision(&w.target, &policy)
        .unwrap();
    store
        .lock()
        .unwrap()
        .work_executor_admit(&w, &executor.runtime, &session, peer, &event, evidence)
        .unwrap();
    {
        let mut runtime = executor.runtime.lock().unwrap();
        runtime
            .bind_entry_authority(Arc::new(
                crate::runtime_entry::StoreEntryAuthority::new(
                    store.clone(),
                    authority_witness,
                    Arc::new(|| wall_clock().unix_s),
                )
                .with_ask_policy(Arc::new(policy.clone())),
            ))
            .unwrap();
        runtime.enable_native(schedule(&executor.setup)).unwrap();
    }
    let now = executor.runtime.lock().unwrap().supervised_now().unwrap();
    session.pump_dispatch(now).unwrap();
    let pending = executor
        .runtime
        .lock()
        .unwrap()
        .calibrated_work_llm(&id)
        .unwrap();
    let cancellation = Arc::new(AtomicBool::new(false));
    let shared = store.clone();
    let runtime = executor.runtime.clone();
    let peer = peer.clone();
    let request = id.clone();
    let selected = mode.to_owned();
    let outcome = tokio::task::spawn_blocking(move || {
        let selected_mode = selected.clone();
        let hook_store = shared.clone(); let hook_id = request.clone();
        ask::PHASE_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(move |phase| {
            if format!("expired-{phase:?}") == selected {
                std::thread::sleep(Duration::from_millis(1050));
            }
            if format!("{phase:?}") == selected {
                hook_store.lock().unwrap().db.execute("UPDATE work_router_items SET cancel=1 WHERE role='executor' AND request=?",[&hook_id]).unwrap();
            }
        })));
        let result = ask::run(&shared,&runtime,&w,&peer,&request,&policy,&mut |_: &str| Ok("synthetic-secret".into()),&cancellation);
        ask::PHASE_HOOK.with(|h| *h.borrow_mut() = None);
        if selected_mode == "uncertain" {
            assert!(ask::run(&shared,&runtime,&w,&peer,&request,&policy,&mut |_: &str| Ok("synthetic-secret".into()),&cancellation).is_err());
        }
        let s = shared.lock().unwrap();
        let (state,reserved,spent):(String,i64,i64) = s.db.query_row("SELECT requests.state,accounts.reserved,accounts.spent FROM requests JOIN accounts USING(coglet)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        if result.is_err() { assert_eq!(state,"uncertain"); assert!(reserved>0); assert_eq!(spent,0); }
        else { assert_eq!(state,"terminal"); assert_eq!(reserved,0); assert_eq!(spent,3); }
        result
    }).await.unwrap();
    stop.store(true, Ordering::Release);
    server.join().unwrap();
    if mode == "ask-ok" {
        outcome.unwrap();
        let now = executor.runtime.lock().unwrap().supervised_now().unwrap();
        session.pump_dispatch(now).unwrap();
        let rt = executor.runtime.lock().unwrap();
        assert_eq!(
            rt.calibrated_work_completion(&id).unwrap()["args"]["summary"],
            "synthetic answer"
        );
        assert_eq!(calls.load(Ordering::Acquire), 1);
    } else {
        assert!(outcome.is_err(), "{mode}");
        assert_eq!(
            executor
                .runtime
                .lock()
                .unwrap()
                .calibrated_work_llm(&id)
                .unwrap(),
            pending
        );
        assert!(
            executor
                .runtime
                .lock()
                .unwrap()
                .calibrated_work_completion(&id)
                .is_err()
        );
    }
    // Ledger and immutable Work linkage survive reopen without creating a new claim.
    let s = Store::open(r._dir.path().join("kernel.db")).unwrap();
    assert_eq!(
        s.db.query_row("SELECT COUNT(*) FROM work_ask_binding", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(calls.load(Ordering::Acquire) <= 1);
}
