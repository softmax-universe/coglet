//! Native WAMR origin + encrypted Service calibration + durable ordinary ingress.
use super::*;
use coglet_runtime::{SurfaceBinding, SurfaceSession, WorkExecutionEvidence};
fn source() -> String {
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
type OriginReturn<'a> = (
    &'a Arc<Mutex<Store>>,
    &'a Witness,
    &'a Arc<Mutex<RuntimeService>>,
);
pub(super) async fn execute(
    r: super::super::correlation_receiver::Receiver,
    executor: &NativeSource,
    peer: &PeeringSession,
    evidence: WorkExecutionEvidence,
    deliver: Option<OriginReturn<'_>>,
) {
    use crate::work_router::{MsgKind::Report, WorkRole::Executor};
    use coglet_runtime::NativeSchedule;
    let id = evidence.request();
    // Extreme configured offsets cannot remap an already receiver-domain report.
    let offset = Some(
        if evidence.deadline().mapping.origin_sample > evidence.deadline().mapping.executor_after {
            i64::MIN
        } else {
            i64::MAX
        },
    );
    let rt = &executor.runtime;
    let mut session = router(rt, &evidence.deadline().mapping.executor);
    let event = json!({"source":source(),"kind":"intent.assign","seq":1,
        "logical_time":rt.lock().unwrap().supervised_now().unwrap(),
        "correlation_id":evidence.correlation(),"payload":evidence.request_body()});
    let witness = r.witness;
    let store = Arc::new(Mutex::new(r.store));
    let before = std::fs::read(&executor.path).unwrap();
    for missing in [json!(null), event.clone()] {
        let mut s = store.lock().unwrap();
        let mut called = false;
        assert!(
            s.with_runtime_work_authority(
                &witness.target,
                &witness,
                &missing,
                evidence.deadline().local_deadline,
                &|| Some(100),
                &mut |_| {
                    called = true;
                    Ok(())
                }
            )
            .is_err()
        );
        assert!(!called);
        assert!(s.db.is_autocommit());
    }
    {
        let mut s = store.lock().unwrap();
        s.db.execute_batch("CREATE TRIGGER suppress_work_custody BEFORE INSERT ON work_execution_custody BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        assert!(matches!(
            s.work_executor_admit(&witness, rt, &session, peer, &event, evidence.clone()),
            Err(Error::Unavailable)
        ));
        assert_eq!(
            s.work_router_state(Executor, id).unwrap().as_deref(),
            Some("claimed")
        );
        s.db.execute_batch("DROP TRIGGER suppress_work_custody")
            .unwrap();
    }
    assert_eq!(std::fs::read(&executor.path).unwrap(), before);
    store
        .lock()
        .unwrap()
        .work_executor_admit(&witness, rt, &session, peer, &event, evidence.clone())
        .unwrap();
    let admitted = std::fs::read(&executor.path).unwrap();
    let clock = WorkClock {
        unix_s: Some(100),
        logical_us: Some(rt.lock().unwrap().supervised_now().unwrap()),
    };
    {
        let mut s = store.lock().unwrap();
        assert!(s.work_router_assign(id, true, &clock).is_err());
        assert!(
            s.work_router_assign_for(&witness, id, true, &clock)
                .is_err()
        );
        let mut reopened = Store::open(r._dir.path().join("kernel.db")).unwrap();
        assert!(
            reopened
                .work_router_assign_for(&witness, id, true, &clock)
                .is_err()
        );
    }
    assert_eq!(std::fs::read(&executor.path).unwrap(), admitted);
    // The negotiated router independently grants both assign and complete.
    let w = Witness {
        hub: witness.hub,
        device: witness.device,
        target: witness.target.clone(),
        scope: witness.scope.clone(),
        grant: witness.grant.clone(),
        delegation_generation: witness.delegation_generation,
    };
    let authority = Arc::new(crate::runtime_entry::StoreEntryAuthority::new(
        store.clone(),
        witness,
        Arc::new(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|v| v.as_secs())
        }),
    ));
    rt.lock().unwrap().bind_entry_authority(authority).unwrap();
    rt.lock()
        .unwrap()
        .enable_native(NativeSchedule {
            trace_id: executor.setup["inputs"]["trace_id"]
                .as_str()
                .unwrap()
                .into(),
            seed: 7,
            runtime_bytes: 128 * 1024 * 1024,
            stack_bytes: 256 * 1024,
        })
        .unwrap();
    let now = rt.lock().unwrap().supervised_now().unwrap();
    session.pump_dispatch(now).unwrap();
    let completion = {
        let runtime = rt.lock().unwrap();
        let record = runtime.records().last().unwrap();
        assert_eq!(record["status"], "committed", "{record}");
        assert!(record["usage"]["compute"].as_u64().unwrap() > 0);
        let actions = record["actions"].as_array().unwrap();
        assert_eq!(actions.len(), 1, "{record}");
        let completion = &actions[0];
        assert_eq!(completion["capability"], "intent.complete");
        assert_eq!(completion["deadline"], evidence.deadline().local_deadline);
        assert_eq!(completion["correlation_id"], evidence.correlation());
        for k in [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
        ] {
            assert_eq!(completion["args"][k], evidence.request_body()[k], "{k}");
        }
        assert_eq!(completion["args"]["status"], "succeeded");
        let remembered = hex::decode(
            record["output_files"]["/data/memory-state.json"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert!(
            String::from_utf8(remembered)
                .unwrap()
                .contains("synthetic relay test")
        );
        completion.clone()
    };
    let clock = || WorkClock {
        unix_s: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|v| v.as_secs()),
        logical_us: None,
    };
    {
        let mut s = store.lock().unwrap();
        assert!(
            s.work_router_complete(&w, &completion["args"], &clock())
                .is_err()
        );
        assert_eq!(
            s.work_executor_complete_calibrated(&w, rt, id).unwrap(),
            "terminal"
        );
    }
    {
        use crate::peering::{AuthorityLayer, OriginBinding, PeerRoutePin};
        let link = &r.link;
        let mut s = store.lock().unwrap();
        s.peering_pin_origin_binding(&OriginBinding {
            sender: link.local_router.clone(),
            origin: link.executor.clone(),
            actor: link.send_actor.clone(),
            ticket: None,
        })
        .unwrap();
        s.peering_pin_route(&PeerRoutePin {
            household: link.household.clone(),
            sender: link.local_router.clone(),
            receiver: link.remote_router.clone(),
            origin: link.executor.clone(),
            target: link.origin.clone(),
            capability: "intent.report".into(),
        })
        .unwrap();
        for layer in AuthorityLayer::ALL {
            s.peering_set_layer_grant(layer, "intent.report", true)
                .unwrap();
        }
    }
    if let Some((origin_store, origin_witness, origin_runtime)) = deliver {
        use crate::work_router::drive::{LiveDriver, LiveLimits};
        let driver = LiveDriver::new(Arc::new(clock), offset, LiveLimits::default())
            .unwrap()
            .for_calibrated_receiver(rt.clone());
        assert_eq!(
            driver
                .dispatch(&store, peer, Executor, id, Report)
                .await
                .unwrap()
                .as_deref(),
            Some("accepted")
        );
        let mut origin = origin_store.lock().unwrap();
        assert_eq!(
            origin.work_router_ingest_inbox(true).unwrap(),
            crate::work_router::Ingested::Nothing
        );
        assert_eq!(
            origin
                .work_router_state(crate::work_router::WorkRole::Origin, id)
                .unwrap()
                .as_deref(),
            Some("terminal")
        );
        let report = origin
            .work_router_take_report(
                origin_witness,
                id,
                true,
                &WorkClock {
                    unix_s: clock().unix_s,
                    logical_us: Some(origin_runtime.lock().unwrap().supervised_now().unwrap()),
                },
            )
            .unwrap();
        assert_eq!(report, completion["args"]);
        assert_eq!(driver.available(), LiveLimits::default().max_in_flight);
        return;
    }
    let plan = {
        let mut s = store.lock().unwrap();
        assert!(
            s.work_router_begin_dispatch(Executor, id, Report, true, offset, true, &clock())
                .is_err()
        );
        let (plan, _) = s
            .begin_dispatch_impl(
                Executor,
                id,
                Report,
                true,
                offset,
                true,
                &clock(),
                Some((rt, peer)),
            )
            .unwrap()
            .unwrap();
        assert!(
            s.work_router_poll_dispatch(Executor, id, &plan, offset, clock, || panic!(
                "generic report poll"
            ))
            .is_err()
        );
        let retained = |s: &Store| -> (String, Vec<u8>) {
            s.db.query_row(
                "SELECT request_json,cbor_bytes FROM peering_outbound WHERE correlation_id=?1",
                [plan.route["correlation_id"].as_str().unwrap()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        let before = retained(&s);
        assert_eq!(plan.route["deadline"], evidence.request_body()["deadline"]);
        assert!(
            s.peering_prepare_outbound_route(true, plan.route.clone(), offset)
                .is_err()
        );
        assert_eq!(retained(&s), before);
        // Model an old twice-offset retained row inside a rolled-back fixture transaction.
        let tx =
            s.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .unwrap();
        let mut old: Value = serde_json::from_str(&before.0).unwrap();
        old["deadline"] = json!(old["deadline"].as_u64().unwrap() + 1);
        let old_json = serde_json::to_string(&old).unwrap();
        let old_cbor = coglet_runtime::cbor(&old).unwrap();
        tx.execute(
            "UPDATE peering_outbound SET request_json=?1,cbor_bytes=?2 WHERE correlation_id=?3",
            rusqlite::params![
                old_json,
                old_cbor,
                plan.route["correlation_id"].as_str().unwrap()
            ],
        )
        .unwrap();
        assert!(matches!(
            crate::peering::prepare_outbound_in(&tx, true, plan.route.clone(), offset, true),
            Err(Error::Denied)
        ));
        assert_eq!(
            tx.query_row(
                "SELECT request_json FROM peering_outbound WHERE correlation_id=?1",
                [plan.route["correlation_id"].as_str().unwrap()],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            old_json
        );
        tx.rollback().unwrap();
        assert_eq!(retained(&s), before);
        plan
    };
    let (mut sender, mut reader) = UnixStream::pair().unwrap();
    sender.set_nonblocking(true).unwrap();
    reader.set_nonblocking(true).unwrap();
    let bytes = coglet_runtime::cbor(&plan.route).unwrap();
    let guarded = |write: &mut dyn FnMut() -> std::io::Result<usize>| {
        store
            .lock()
            .unwrap()
            .work_router_poll_dispatch_calibrated(id, &plan, offset, clock, write, rt, peer)
    };
    assert_eq!(
        guarded(&mut || sender.write(&bytes[..3])).unwrap().unwrap(),
        3
    );
    let mut got = [0; 3];
    reader.read_exact(&mut got).unwrap();
    assert_eq!(got, bytes[..3]);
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
    assert_eq!(
        guarded(&mut || sender.write(&bytes[3..]))
            .unwrap()
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::WouldBlock
    );
    if evidence.deadline().mapping.origin_sample > evidence.deadline().mapping.executor_after {
        // Authenticated Store-ingress fixture after terminal retention AND a
        // physical partial write/Pending. The cancellation is not a new result.
        use crate::peering::{AuthorityLayer, PeerRoutePin, RouteAdmissionInput};
        let mut s = store.lock().unwrap();
        s.peering_pin_route(&PeerRoutePin {
            household: r.link.household.clone(),
            sender: r.link.remote_router.clone(),
            receiver: r.link.local_router.clone(),
            origin: r.link.origin.clone(),
            target: r.link.executor.clone(),
            capability: "intent.cancel".into(),
        })
        .unwrap();
        for layer in AuthorityLayer::ALL {
            s.peering_set_layer_grant(layer, "intent.cancel", true)
                .unwrap();
        }
        let tuple = [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
        ]
        .into_iter()
        .map(|k| (k.to_owned(), evidence.request_body()[k].clone()))
        .collect::<serde_json::Map<_, _>>();
        let cancel = json!({"method":"peer.route","correlation_id":"9".repeat(32),"household":r.link.household,
            "sender":r.link.remote_router,"receiver":r.link.local_router,"origin":r.link.origin,"target":r.link.executor,
            "actor":r.link.recv_actor,"capability":"intent.cancel","deadline":evidence.request_body()["deadline"],"payload":tuple});
        let input = RouteAdmissionInput {
            mutual_enrollment: true,
            transport_peer_hub: r.link.remote_router.clone(),
            local_router_hub: r.link.local_router.clone(),
            authority_current: true,
            receiver_logical_now: Some(1),
            limits: PeeringLimits::default(),
        };
        assert_eq!(
            s.peering_admit_route(&input, &cancel).unwrap()["method"],
            "peer.accepted"
        );
        assert_eq!(
            s.work_router_ingest_inbox(true).unwrap(),
            crate::work_router::Ingested::Cancel(id.into())
        );
        assert!(s.work_router_cancel_flag(Executor, id).unwrap());
        rt.lock().unwrap().check_calibrated_work(id).unwrap();
    } else {
        // Opposite-sign control: actual native time reaches the ORIGINAL cutoff
        // while the socket is backpressured. No synthetic clock or renewal.
        let until = Instant::now() + Duration::from_secs(6);
        while rt.lock().unwrap().supervised_now().unwrap() < evidence.deadline().local_deadline {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    assert!(guarded(&mut || panic!("cancelled/expired physical write")).is_err());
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
