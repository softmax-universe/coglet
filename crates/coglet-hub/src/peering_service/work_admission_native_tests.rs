//! Native WAMR origin + encrypted Service calibration + durable ordinary ingress.
use super::*;
use crate::work_router::MsgKind;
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
pub(super) fn execute(
    r: super::super::correlation_receiver::Receiver,
    executor: &NativeSource,
    peer: &PeeringSession,
    evidence: WorkExecutionEvidence,
) {
    use coglet_runtime::NativeSchedule;
    let mut session = router(&executor.runtime, &evidence.deadline().mapping.executor);
    let event = json!({"source":source(),"kind":"intent.assign","seq":1,
        "logical_time":executor.runtime.lock().unwrap().supervised_now().unwrap(),
        "correlation_id":evidence.correlation(),"payload":evidence.request_body()});
    let witness = r.witness;
    let store = Arc::new(Mutex::new(r.store));
    store
        .lock()
        .unwrap()
        .work_executor_admit(
            &witness,
            &executor.runtime,
            &session,
            peer,
            &event,
            evidence.clone(),
        )
        .unwrap();
    // The negotiated router independently grants both assign and complete.
    let output_witness = Witness {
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
    executor
        .runtime
        .lock()
        .unwrap()
        .bind_entry_authority(authority)
        .unwrap();
    executor
        .runtime
        .lock()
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
    let now = executor.runtime.lock().unwrap().supervised_now().unwrap();
    session.pump_dispatch(now).unwrap();
    let runtime = executor.runtime.lock().unwrap();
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
    let completion = completion.clone();
    drop(runtime);
    let clock = || WorkClock {
        unix_s: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|v| v.as_secs()),
        logical_us: None,
    };
    assert!(
        store
            .lock()
            .unwrap()
            .work_router_complete(&output_witness, &completion["args"], &clock())
            .is_err()
    );
    assert_eq!(
        store
            .lock()
            .unwrap()
            .work_executor_complete_calibrated(
                &output_witness,
                &executor.runtime,
                evidence.request()
            )
            .unwrap(),
        "terminal"
    );
    {
        use crate::peering::{AuthorityLayer, OriginBinding, PeerRoutePin};
        let link = &r.link;
        let mut store = store.lock().unwrap();
        store
            .peering_pin_origin_binding(&OriginBinding {
                sender: link.local_router.clone(),
                origin: link.executor.clone(),
                actor: link.send_actor.clone(),
                ticket: None,
            })
            .unwrap();
        store
            .peering_pin_route(&PeerRoutePin {
                household: link.household.clone(),
                sender: link.local_router.clone(),
                receiver: link.remote_router.clone(),
                origin: link.executor.clone(),
                target: link.origin.clone(),
                capability: "intent.report".into(),
            })
            .unwrap();
        for layer in AuthorityLayer::ALL {
            store
                .peering_set_layer_grant(layer, "intent.report", true)
                .unwrap();
        }
    }
    let plan = store
        .lock()
        .unwrap()
        .work_router_begin_dispatch(
            WorkRole::Executor,
            evidence.request(),
            MsgKind::Report,
            true,
            Some(0),
            true,
            &clock(),
        )
        .unwrap()
        .unwrap();
    assert!(
        store
            .lock()
            .unwrap()
            .work_router_poll_dispatch(
                WorkRole::Executor,
                evidence.request(),
                &plan,
                Some(0),
                clock,
                || panic!("generic report poll")
            )
            .is_err()
    );
    let (mut sender, mut reader) = UnixStream::pair().unwrap();
    sender.set_nonblocking(true).unwrap();
    reader.set_nonblocking(true).unwrap();
    let bytes = coglet_runtime::cbor(&plan.route).unwrap();
    assert_eq!(
        store
            .lock()
            .unwrap()
            .work_router_poll_dispatch_calibrated(
                evidence.request(),
                &plan,
                Some(0),
                clock,
                || sender.write(&bytes[..3]),
                &executor.runtime,
                peer,
            )
            .unwrap()
            .unwrap(),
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
        store
            .lock()
            .unwrap()
            .work_router_poll_dispatch_calibrated(
                evidence.request(),
                &plan,
                Some(0),
                clock,
                || sender.write(&bytes[3..]),
                &executor.runtime,
                peer,
            )
            .unwrap()
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::WouldBlock
    );
    if evidence.deadline().mapping.origin_sample > evidence.deadline().mapping.executor_after {
        r.authority.revoke_peer(output_witness.hub).unwrap();
    } else {
        // Opposite-sign control: actual native time reaches the ORIGINAL cutoff
        // while the socket is blocked. No synthetic clock or renewed deadline.
        let until = Instant::now() + Duration::from_secs(6);
        while executor.runtime.lock().unwrap().supervised_now().unwrap()
            < evidence.deadline().local_deadline
        {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    assert!(
        store
            .lock()
            .unwrap()
            .work_router_poll_dispatch_calibrated(
                evidence.request(),
                &plan,
                Some(0),
                clock,
                || panic!("revoked physical write"),
                &executor.runtime,
                peer,
            )
            .is_err()
    );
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
    // A second valid Store reaches the durable burn, then the receiver's once-only
    // guard refuses. Assigned uncertainty persists over actual Store reopen.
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
        Some("assigned")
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
