use super::*;
use crate::{
    Store,
    peering::{AuthorityLayer, OriginBinding},
    peering_service::publication,
};
use coglet_proto::{authority::Authority, transport::ReplyPublication};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};

#[test]
fn original_receipt_and_fresh_receiving_clock_are_required_at_registration_and_poll() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kernel.db");
    let mut store = Store::open(&path).unwrap();
    let authority = Authority::open(&path).unwrap();
    let sender = format!("hub:{}", iroh::SecretKey::generate().public());
    let receiver = format!("hub:{}", iroh::SecretKey::generate().public());
    let route = PeerRoutePin {
        household: "11".repeat(16),
        sender: sender.clone(),
        receiver: receiver.clone(),
        origin: format!("coglet:{}", "22".repeat(32)),
        target: format!("coglet:{}", "33".repeat(32)),
        capability: "home.query".into(),
    };
    let actor = "44".repeat(32);
    store
        .peering_pin_link(&crate::peering::PeerLinkPin {
            household: route.household.clone(),
            local_router: receiver.clone(),
            remote_router: sender.clone(),
            attending: sender.clone(),
        })
        .unwrap();
    store.peering_pin_route(&route).unwrap();
    store
        .peering_pin_origin_binding(&OriginBinding {
            sender: sender.clone(),
            origin: route.origin.clone(),
            actor: actor.clone(),
            ticket: None,
        })
        .unwrap();
    for layer in AuthorityLayer::ALL {
        store
            .peering_set_layer_grant(layer, "home.query", true)
            .unwrap();
    }
    let request = json!({"method":"peer.route","correlation_id":"55".repeat(16),"household":route.household,"sender":sender,"receiver":receiver,"origin":route.origin,"target":route.target,"actor":actor,"capability":"home.query","deadline":100,"payload":{"query":"synthetic"}});
    let input = crate::peering::RouteAdmissionInput {
        mutual_enrollment: true,
        transport_peer_hub: sender,
        local_router_hub: receiver,
        authority_current: true,
        receiver_logical_now: Some(1),
        limits: crate::peering::PeeringLimits::default(),
    };
    let clock = Arc::new(AtomicU64::new(10));
    let current = clock.clone();
    let sample: Clock = Arc::new(move || match current.load(Ordering::SeqCst) {
        u64::MAX => None,
        now => Some(now),
    });
    let owner = "66".repeat(32);
    assert!(
        publication::register(&authority, &owner, request.clone(), sample.clone()).is_err(),
        "no producer receipt"
    );
    store.peering_admit_route(&input, &request).unwrap();
    let mut changed = request.clone();
    changed["payload"]["query"] = json!("changed");
    assert!(
        publication::register(&authority, &owner, changed, sample.clone()).is_err(),
        "digest possession does not authorize other bytes"
    );
    let mut private = request.clone();
    private["private"] = json!({"source":"77".repeat(32),"owner":route.target,"epoch":1});
    assert!(
        publication::register(&authority, &owner, private, sample.clone()).is_err(),
        "private must stay off"
    );
    for now in [100, u64::MAX] {
        clock.store(now, Ordering::SeqCst);
        assert!(
            publication::register(&authority, &owner, request.clone(), sample.clone()).is_err(),
            "expired/missing receiving clock"
        );
    }
    clock.store(99, Ordering::SeqCst);
    let registration = publication::register(&authority, &owner, request.clone(), sample).unwrap();
    let mut polls = 0;
    registration
        .with_poll(&mut || {
            polls += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(polls, 1);
    clock.store(100, Ordering::SeqCst);
    assert!(
        registration
            .with_poll(&mut || {
                polls += 1;
                Ok(())
            })
            .is_err()
    );
    assert_eq!(polls, 1, "no actual write on expired Pending wake");
    clock.store(99, Ordering::SeqCst);
    assert!(
        registration
            .with_poll(&mut || {
                polls += 1;
                Ok(())
            })
            .is_err(),
        "refusal remains sticky"
    );
    assert_eq!(polls, 1);
    drop(registration);

    // Expiry during admission rolls back the original inbox/receipt/audit;
    // identical retained retries must also resample before disclosing acceptance.
    let before = store.peering_receipt_count().unwrap();
    let mut fresh = request.clone();
    fresh["correlation_id"] = json!("aa".repeat(16));
    for attempted in [&fresh, &request] {
        let samples = std::cell::Cell::new(0);
        let result = store.peering_admit_route_sampled(&input, attempted, || {
            samples.set(samples.get() + 1);
            (true, Some(if samples.get() == 1 { 99 } else { 100 }))
        });
        assert!(matches!(result, Err(crate::Error::DeadlineExceeded)));
        assert_eq!(samples.get(), 2);
        assert_eq!(store.peering_receipt_count().unwrap(), before);
    }
}
