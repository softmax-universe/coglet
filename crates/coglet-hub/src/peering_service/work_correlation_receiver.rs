//! Disposable authenticated Store receiver for correlation custody tests.
//! Caller-supplied transport flags here are fixture-only, not encrypted peer proof.
use super::*;
use crate::peering::{AuthorityLayer, OriginBinding, PeerRoutePin, RouteAdmissionInput};
use crate::work_router::Ingested;
pub(super) struct Receiver {
    pub(super) _dir: tempfile::TempDir,
    pub(super) store: Store,
    pub(super) authority: Authority,
    pub(super) witness: Witness,
    pub(super) link: WorkLink,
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
