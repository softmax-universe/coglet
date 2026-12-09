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
        "coglet":target,"operations":["intent.assign"],"resources":[],"expires":now+30_000_000}],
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
            .contains("execution joins not installed")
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
