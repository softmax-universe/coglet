//! Included by the existing real native origin/iroh calibration regression.
//! Only isolated synthetic enrollment/Store fixtures; no installed host state.
use super::*;
use crate::memory_boundary::Witness;
use crate::peering::{
    AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin, RouteAdmissionInput,
};
use crate::work_router::{Ingested, WorkExecutor};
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
        "../../../../../spec/catalogs/intent.catalog.v1.json"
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

pub(super) struct Receiver {
    _dir: tempfile::TempDir,
    pub(super) store: Store,
    authority: Authority,
    pub(super) witness: Witness,
    link: WorkLink,
}
pub(super) fn receiver_route(origin: &WorkLink, route: &Value) -> Receiver {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kernel.db");
    let mut store = Store::open(&path).unwrap();
    let authority = Authority::open(&path).unwrap();
    let key = iroh::SecretKey::from_bytes(&[12; 32]);
    assert_eq!(format!("coglet:{}", key.public()), origin.executor);
    let hub: iroh::EndpointId = origin
        .remote_router
        .strip_prefix("hub:")
        .unwrap()
        .parse()
        .unwrap();
    let device = iroh::SecretKey::generate().public();
    let scope = Scope {
        actor: origin.remote_router.clone(),
        ticket: None,
    };
    let grant = Grant {
        method: "hub.inbox".into(),
        target: Some(origin.executor.clone()),
        generation: 5,
        expires: u64::MAX,
    };
    authority.open_window(Duration::from_secs(60)).unwrap();
    let invite = authority
        .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
        .unwrap();
    authority.enroll(hub, Some(&invite)).unwrap();
    authority.provision_scope(hub, &scope, &grant).unwrap();
    let statement = json!({"purpose":"delegation","coglet":origin.executor,"hub":hub.to_string(),
        "device":device.to_string(),"generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
    let signature = key.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
    authority
        .accept_delegation(
            hub,
            device,
            &origin.executor,
            &json!({"statement":statement,
        "signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())}),
            || Some(10),
        )
        .unwrap();
    let witness = Witness {
        hub,
        device,
        target: origin.executor.clone(),
        scope,
        grant,
        delegation_generation: 4,
    };
    let mut link = origin.clone();
    link.role = WorkRole::Executor;
    std::mem::swap(&mut link.local_router, &mut link.remote_router);
    std::mem::swap(&mut link.send_actor, &mut link.recv_actor);
    link.witness = WitnessPin::of(&witness);
    // Deliberately wrong static mapping: it must not authorize/extend execution.
    link.clock_offset = 0;
    store.work_router_pin_link(&link).unwrap();
    store
        .peering_pin_link(&PeerLinkPin {
            household: link.household.clone(),
            local_router: link.local_router.clone(),
            remote_router: link.remote_router.clone(),
            attending: origin.local_router.clone(),
        })
        .unwrap();
    store
        .peering_pin_origin_binding(&OriginBinding {
            sender: link.remote_router.clone(),
            origin: link.origin.clone(),
            actor: link.recv_actor.clone(),
            ticket: None,
        })
        .unwrap();
    let route_pin = PeerRoutePin {
        household: link.household.clone(),
        sender: link.remote_router.clone(),
        receiver: link.local_router.clone(),
        origin: link.origin.clone(),
        target: link.executor.clone(),
        capability: "intent.request".into(),
    };
    store.peering_pin_route(&route_pin).unwrap();
    for layer in AuthorityLayer::ALL {
        store
            .peering_set_layer_grant(layer, "intent.request", true)
            .unwrap();
    }
    let input = RouteAdmissionInput {
        mutual_enrollment: true,
        transport_peer_hub: link.remote_router.clone(),
        local_router_hub: link.local_router.clone(),
        authority_current: true,
        receiver_logical_now: Some(1),
        limits: PeeringLimits::default(),
    };
    assert_eq!(
        store.peering_admit_route(&input, route).unwrap()["method"],
        "peer.accepted"
    );
    assert_eq!(
        store.work_router_ingest_inbox(true).unwrap(),
        Ingested::Request(route["payload"]["request"].as_str().unwrap().into())
    );
    Receiver {
        _dir: dir,
        store,
        authority,
        witness,
        link,
    }
}

fn receiver(origin: &WorkLink, evidence: &WorkExecutionEvidence) -> Receiver {
    receiver_route(
        origin,
        &json!({"method":"peer.route","correlation_id":evidence.correlation(),"household":origin.household,
        "sender":origin.local_router,"receiver":origin.remote_router,"origin":origin.origin,"target":origin.executor,
        "actor":origin.send_actor,"capability":"intent.request","deadline":evidence.request_body()["deadline"],
        "payload":evidence.request_body()}),
    )
}

pub(super) fn qualify(
    mut r: Receiver,
    runtime: &Arc<Mutex<RuntimeService>>,
    wal: &std::path::Path,
    origin: &WorkLink,
    peer: &PeeringSession,
    other_peer: &PeeringSession,
    evidence: WorkExecutionEvidence,
) {
    let retained = r
        .store
        .work_executor_original(&r.witness, evidence.request())
        .unwrap();
    assert_eq!(retained["args"], *evidence.request_body());
    assert_eq!(retained["coglet"], evidence.origin());
    assert_eq!(retained["correlation_id"], evidence.correlation());
    assert_eq!(
        RuntimeService::work_request_binding_pin(&retained).unwrap(),
        evidence.binding_sha256()
    );
    let session = router(runtime, &origin.executor);
    let wrong_route = json!({"method":"peer.route","correlation_id":"0".repeat(32),"household":origin.household,
        "sender":origin.local_router,"receiver":origin.remote_router,"origin":origin.origin,"target":origin.executor,
        "actor":origin.send_actor,"capability":"intent.request","deadline":evidence.request_body()["deadline"],
        "payload":evidence.request_body()});
    let mut changed = receiver_route(origin, &wrong_route);
    let time = runtime
        .lock()
        .unwrap()
        .supervised_clock_mapping()
        .unwrap()
        .0;
    let event = json!({"source":source(),"kind":"intent.assign","seq":1,"logical_time":time,
        "correlation_id":evidence.correlation(),"payload":evidence.request_body()});
    let before_wal = std::fs::read(wal).unwrap();
    {
        let mut runtime = runtime.lock().unwrap();
        assert!(
            r.store
                .work_executor_admit(
                    &r.witness,
                    &mut runtime,
                    &session,
                    other_peer,
                    &event,
                    evidence.clone(),
                )
                .is_err()
        );
    }
    assert_eq!(std::fs::read(wal).unwrap(), before_wal);
    assert_eq!(
        r.store
            .work_router_state(WorkRole::Executor, evidence.request())
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    let executor = WorkExecutor::new(runtime.clone(), session, peer.clone()).unwrap();
    assert!(
        executor
            .admit(
                &mut changed.store,
                &changed.witness,
                &event,
                evidence.clone()
            )
            .is_err()
    );
    assert_eq!(
        changed
            .store
            .work_router_state(WorkRole::Executor, evidence.request())
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    assert_eq!(std::fs::read(wal).unwrap(), before_wal);
    for key in [
        "request", "owner", "executor", "turn", "call", "epoch", "deadline", "text",
    ] {
        let mut wrong = event.clone();
        wrong["payload"][key] = json!("changed");
        assert!(
            executor
                .admit(&mut r.store, &r.witness, &wrong, evidence.clone())
                .is_err(),
            "{key}"
        );
    }
    let mut wrong = event.clone();
    wrong["correlation_id"] = json!(evidence.request());
    assert!(
        executor
            .admit(&mut r.store, &r.witness, &wrong, evidence.clone())
            .is_err()
    );
    assert_eq!(
        r.store
            .work_router_state(WorkRole::Executor, evidence.request())
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    assert_eq!(std::fs::read(wal).unwrap(), before_wal);
    let mut revoked = receiver(origin, &evidence);
    revoked
        .store
        .work_router_revoke_link(&revoked.link)
        .unwrap();
    assert!(
        executor
            .admit(
                &mut revoked.store,
                &revoked.witness,
                &event,
                evidence.clone()
            )
            .is_err()
    );
    assert_eq!(
        revoked
            .store
            .work_router_state(WorkRole::Executor, evidence.request())
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    // Current policy, not the calibration-time snapshot.
    r.store
        .peering_set_layer_grant(AuthorityLayer::ReceivingPolicy, "intent.request", false)
        .unwrap();
    assert!(
        executor
            .admit(&mut r.store, &r.witness, &event, evidence.clone())
            .is_err()
    );
    r.store
        .peering_set_layer_grant(AuthorityLayer::ReceivingPolicy, "intent.request", true)
        .unwrap();
    assert_eq!(std::fs::read(wal).unwrap(), before_wal);
    executor
        .admit(&mut r.store, &r.witness, &event, evidence.clone())
        .unwrap();
    runtime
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
    // Never readopt even the exact event/evidence. A new seq cannot repair unknown.
    assert!(
        executor
            .admit(&mut r.store, &r.witness, &event, evidence.clone())
            .is_err()
    );
    let mut replacement = event.clone();
    replacement["seq"] = json!(2);
    let admitted_wal = std::fs::read(wal).unwrap();
    assert!(
        executor
            .admit(&mut r.store, &r.witness, &replacement, evidence.clone())
            .is_err()
    );
    // An independent current Witness revoke also fences a freshly claimed Store.
    let mut denied = receiver(origin, &evidence);
    denied.authority.revoke_peer(denied.witness.hub).unwrap();
    assert!(
        executor
            .admit(&mut denied.store, &denied.witness, &event, evidence.clone())
            .is_err()
    );
    // Simulate a receiver refusal after the durable burn using a valid Store and
    // a changed event seq for this already-admitted runtime. It remains assigned.
    let mut lost = receiver(origin, &evidence);
    assert!(
        executor
            .admit(
                &mut lost.store,
                &lost.witness,
                &replacement,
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
    assert!(
        executor
            .admit(&mut lost.store, &lost.witness, &event, evidence.clone())
            .is_err()
    );
    let Receiver {
        _dir,
        store,
        witness,
        ..
    } = lost;
    drop(store);
    let mut reopened = Store::open(_dir.path().join("kernel.db")).unwrap();
    assert!(
        executor
            .admit(&mut reopened, &witness, &event, evidence.clone())
            .is_err()
    );
    assert_eq!(std::fs::read(wal).unwrap(), admitted_wal);
    r.store.work_router_revoke_link(&r.link).unwrap();
    assert!(
        executor
            .admit(&mut r.store, &r.witness, &event, evidence)
            .is_err()
    );
}
