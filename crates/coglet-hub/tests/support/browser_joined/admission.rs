//! Original origin admission, local/peered routing and replacement controls.
use super::*;
use setup::Fixture;

pub(super) struct Admission {
    pub(super) a: Store,
    pub(super) b: Store,
    pub(super) path_a: std::path::PathBuf,
    pub(super) path_b: std::path::PathBuf,
    pub(super) wa: Witness,
    pub(super) wb: Witness,
    pub(super) la: WorkLink,
    pub(super) lb: WorkLink,
    pub(super) request: Value,
    pub(super) route: Value,
    pub(super) input: RouteAdmissionInput,
    pub(super) origin_surface: String,
}

pub(super) async fn admit(
    fixture: &mut Fixture,
    shared: &Arc<Mutex<RuntimeService>>,
    fault: Option<&Value>,
) -> Option<Admission> {
    let env = &fixture.env;
    let seed = fixture.seed;
    let local = fixture.local;
    let face_mode = fixture.face_mode.as_str();
    let owner_key = &fixture.owner_key;
    let owner = &fixture.owner;
    let pin = &fixture.pin;
    let registration = &fixture.registration;
    let face_origin = &mut fixture.face_origin;
    let path_b = env.root.join("authority.sqlite");
    let mut b = Store::open(&path_b).unwrap();
    // Existing signed hub.start delegation and provisioned scope, not a role hash.
    let wb = Witness {
        hub: env.hub.id(),
        device: env.endpoint.id(),
        target: env.coglet.clone(),
        scope: Scope {
            actor: env.actor.clone(),
            ticket: Some(TICKET.into()),
        },
        grant: Grant {
            method: "hub.start".into(),
            target: Some(env.coglet.clone()),
            generation: GRANT_GEN,
            expires: T0 + 100_000,
        },
        delegation_generation: DELEGATION_GEN,
    };
    let hub_a = if local {
        env.hub.id()
    } else {
        key(seed, 7).public()
    };
    let path_a = if local {
        path_b.clone()
    } else {
        env.root.join("origin.sqlite")
    };
    let wa = witness(
        &path_a,
        owner_key,
        hub_a,
        if local {
            env.endpoint.id()
        } else {
            key(seed, 8).public()
        },
        "hub.inbox",
        DELEGATION_GEN,
    );
    let mut a = Store::open(&path_a).unwrap();
    let la = WorkLink {
        role: WorkRole::Origin,
        household: "7".repeat(32),
        local_router: format!("hub:{hub_a}"),
        remote_router: env.actor.clone(),
        origin: owner.clone(),
        owner: owner.clone(),
        executor: env.coglet.clone(),
        send_actor: "a1".repeat(32),
        send_ticket: None,
        recv_actor: "b2".repeat(32),
        recv_ticket: None,
        private: None,
        clock_offset: 0,
        witness: WitnessPin::of(&wa),
    };
    let lb = WorkLink {
        role: WorkRole::Executor,
        local_router: la.remote_router.clone(),
        remote_router: la.local_router.clone(),
        send_actor: la.recv_actor.clone(),
        recv_actor: la.send_actor.clone(),
        witness: WitnessPin::of(&wb),
        ..la.clone()
    };
    let (la, lb) = if local {
        local_controls::pin_storage(&mut a, &path_a, &la.household, &wa, &wb, registration);
        let (o, e) = a
            .work_browser_pin_local_pair(&la.household, &wa, &wb, registration, &clock(110))
            .unwrap();
        assert!(
            a.work_router_pin_link(&o).is_err(),
            "ordinary remote link pinning still refuses self routes"
        );
        assert_eq!(a.peering_inbox_len().unwrap(), 0);
        (o, e)
    } else {
        peer(&mut a, &la);
        peer(&mut b, &lb);
        (la, lb)
    };
    if !local && face_mode != "missing-consumer" {
        a.work_browser_pin_registration(&la, &wa, registration, &clock(110))
            .unwrap();
    }
    // Receiver pin is deliberately withheld until the negative route control.
    let request = json!({"request":"1".repeat(32),"owner":owner,"executor":env.coglet,"turn":"2".repeat(32),"call":"3".repeat(32),"epoch":1,"deadline":30_000_000,"kind":"do","app":"browser","text":"open https://example.com/"});
    let mut request = face_origin
        .as_ref()
        .map_or(request, |f| f.request_action["args"].clone());
    // Expire work while the separately granted adapter link is still live.
    if fault.is_some_and(|c| c["phase"] == "late_keep") {
        request["deadline"] = json!(1000);
    }
    let id = request["request"].as_str().unwrap();
    let correlation = face_origin
        .as_ref()
        .map_or(id, |f| f.request_action["correlation_id"].as_str().unwrap());
    if face_mode == "missing-consumer" {
        assert!(
            a.work_router_admit_request(&wa, &request, &clock(110))
                .is_err()
        );
        assert!(
            shared
                .lock()
                .unwrap()
                .browser_assignment_receipt(id)
                .is_err()
        );
        // Test WorkRouter adapter maps absent installed registration honestly;
        // it does not manufacture an intent.complete or executor success.
        face_origin
            .as_mut()
            .unwrap()
            .check_admission_failure("unavailable");
        return None;
    }
    // Use the ordinary retained adapter action, preserving the actual compiled
    // Face correlation when present. The no-Face branch is explicitly a trusted
    // adapter fixture, not an assertion of provider/runtime ingress provenance.
    let origin_surface = face_origin
        .as_ref()
        .map(|f| f.router.surface().to_owned())
        .unwrap_or_else(|| format!("surface:{}", key(seed, 9).public()));
    a.work_adapter_pin_epoch(&coglet_hub::work_router::AdapterEpoch {
        surface: origin_surface.clone(),
        role: WorkRole::Origin,
        coglet: owner.clone(),
        grant_epoch: 1,
        expires_us: 60_000_000,
        witness: WitnessPin::of(&wa),
    })
    .unwrap();
    let request_action = face_origin.as_ref().map(|f| f.request_action.clone()).unwrap_or_else(||
        json!({"id":id,"coglet":owner,"capability":"intent.request","args":request,"deadline":request["deadline"],"correlation_id":correlation}));
    let admitted = a
        .work_adapter_act(
            &origin_surface,
            &wa,
            &json!({"grant_epoch":1,"action":request_action}),
            &coglet_hub::work_router::AdapterNow {
                adapter_us: Some(110),
                work: clock(110),
            },
        )
        .unwrap();
    assert!(admitted.accepted, "{admitted:?}");
    let route = json!({"method":"peer.route","correlation_id":id,"household":la.household,"sender":la.local_router,"receiver":la.remote_router,"origin":la.origin,"target":la.executor,"actor":la.send_actor,"capability":"intent.request","deadline":request["deadline"],"payload":request});
    let input = RouteAdmissionInput {
        mutual_enrollment: true,
        transport_peer_hub: la.local_router.clone(),
        local_router_hub: la.remote_router.clone(),
        authority_current: true,
        receiver_logical_now: Some(110),
        limits: PeeringLimits::default(),
    };
    if local {
        local_controls::request_storage(&mut a, &path_a, &wa, id);
        let receipt = a.work_browser_local_admit(&wa, id, &clock(110)).unwrap();
        assert_eq!(receipt.state, "claimed");
        assert_eq!(
            b.work_router_state(WorkRole::Executor, id)
                .unwrap()
                .as_deref(),
            Some("claimed")
        );
        let historical = b.work_browser_local_admit(&wa, id, &clock(110)).unwrap();
        assert_eq!(historical, receipt);
        assert!(
            a.work_router_begin_dispatch(
                WorkRole::Origin,
                id,
                coglet_hub::work_router::MsgKind::Request,
                true,
                Some(0),
                true,
                &clock(110)
            )
            .is_err()
        );
        assert_eq!(a.peering_inbox_len().unwrap(), 0);
    } else {
        // Authenticated ingress fixture: real route admission and inbox claim, but
        // no claim that this direct local call exercises a remote transport.
        assert!(
            coglet_hub::peering::validate_capability_payload("intent.request", &request).is_err(),
            "public legacy validator must not upgrade from payload kind"
        );
        assert!(
            b.peering_admit_route(&input, &route).is_err(),
            "receiver needs its own authenticated installation pin"
        );
        assert_eq!(b.peering_inbox_len().unwrap(), 0);
        let prepared = a
            .peering_prepare_outbound_route(true, route.clone(), Some(0))
            .unwrap();
        assert_eq!(prepared.request, route);
        a.work_router_begin_dispatch(
            WorkRole::Origin,
            id,
            coglet_hub::work_router::MsgKind::Request,
            true,
            Some(0),
            true,
            &clock(110),
        )
        .unwrap()
        .unwrap();
        b.work_browser_pin_registration(&lb, &wb, registration, &clock(110))
            .unwrap();
        let original_pin = a.work_browser_request_pin(&wa, id, &clock(110)).unwrap();
        b.work_browser_pin_origin_request(&lb, &wb, &original_pin, &clock(110))
            .unwrap();
        assert_eq!(
            b.peering_admit_route(
                &RouteAdmissionInput {
                    mutual_enrollment: true,
                    transport_peer_hub: la.local_router.clone(),
                    local_router_hub: la.remote_router.clone(),
                    authority_current: true,
                    receiver_logical_now: Some(110),
                    limits: PeeringLimits::default()
                },
                &route
            )
            .unwrap()["method"],
            "peer.accepted"
        );
        assert_eq!(
            b.work_router_ingest_inbox(true).unwrap(),
            Ingested::Request(id.into())
        );
    }
    if local && fault.is_some_and(|c| c["local_control"] == "binding_replace") {
        let mut next = pin.clone();
        next.generation += 1;
        let next_registration = env
            .handler
            .as_ref()
            .unwrap()
            .authenticate_browser_registration(&next)
            .await
            .unwrap();
        let (next_o, next_e) = a
            .work_browser_pin_local_pair(&la.household, &wa, &wb, &next_registration, &clock(111))
            .unwrap();
        assert_eq!(next_o, la);
        assert_eq!(next_e, lb);
        assert!(a.work_router_cancel_flag(WorkRole::Origin, id).unwrap());
        assert!(b.work_router_cancel_flag(WorkRole::Executor, id).unwrap());
        assert!(
            a.work_browser_request_pin(&wa, id, &clock(112)).is_err(),
            "old generation cannot retarget"
        );
        let db = rusqlite::Connection::open(&path_a).unwrap();
        let heads: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM work_browser_heads WHERE generation='2' AND active=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(heads, 2, "both replacement heads commit together");
        assert!(
            shared
                .lock()
                .unwrap()
                .browser_assignment_receipt(id)
                .is_err()
        );
        return None;
    }
    Some(Admission {
        a,
        b,
        path_a,
        path_b,
        wa,
        wb,
        la,
        lb,
        request,
        route,
        input,
        origin_surface,
    })
}

/// These negative controls run only after the synchronous runtime guard retires.
pub(super) async fn check_unbound_and_replaced(fixture: &Fixture, admission: Admission) {
    let Fixture { env, pin, .. } = fixture;
    let Admission {
        mut a,
        mut b,
        wa,
        wb,
        lb,
        request,
        route,
        input,
        ..
    } = admission;
    let mut missing = request.clone();
    missing["request"] = json!("4".repeat(32));
    a.work_router_admit_request(&wa, &missing, &clock(220))
        .unwrap();
    let mut missing_route = route.clone();
    missing_route["correlation_id"] = missing["request"].clone();
    missing_route["payload"] = missing.clone();
    assert_eq!(
        b.peering_admit_route(&input, &missing_route).unwrap()["method"],
        "peer.accepted"
    );
    assert_eq!(
        b.work_router_ingest_inbox(true).unwrap(),
        Ingested::Rejected,
        "no origin binding agreement, no executor admission"
    );
    assert_eq!(
        b.work_router_state(WorkRole::Executor, missing["request"].as_str().unwrap())
            .unwrap(),
        None
    );
    let mut delayed = request.clone();
    delayed["request"] = json!("5".repeat(32));
    a.work_router_admit_request(&wa, &delayed, &clock(220))
        .unwrap();
    let delayed_pin = a
        .work_browser_request_pin(&wa, delayed["request"].as_str().unwrap(), &clock(220))
        .unwrap();
    let mut replacement = pin.clone();
    replacement.generation = 2;
    let replacement = env
        .handler
        .as_ref()
        .unwrap()
        .authenticate_browser_registration(&replacement)
        .await
        .unwrap();
    b.work_browser_pin_registration(&lb, &wb, &replacement, &clock(220))
        .unwrap();
    assert!(
        b.work_browser_pin_origin_request(&lb, &wb, &delayed_pin, &clock(220))
            .is_err(),
        "a delayed original generation must never be rebound at the executor"
    );
}
