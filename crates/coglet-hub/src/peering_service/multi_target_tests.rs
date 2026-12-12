//! Production ingress with independent native receiver epochs.
use super::*;
use crate::installed_work::{Executor, tests::provision};
use crate::memory_boundary::Witness;
use coglet_runtime::RuntimeClockSource;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn service_routes_only_exact_peer_target_using_its_native_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let key = iroh::SecretKey::generate();
    let hub = key.public();
    let keys = [iroh::SecretKey::generate(), iroh::SecretKey::generate()];
    let p1 = keys[0].public();
    let p2 = keys[1].public();
    let p3 = iroh::SecretKey::generate().public();
    let one = provision(dir.path(), 10, hub, p1);
    let two = provision(dir.path(), 20, hub, p2);
    let mut store = Store::open(dir.path().join("kernel.db")).unwrap();
    let mut all = Vec::new();
    let mut natives = Vec::new();
    for (link, peer, epoch) in [(&one, p1, 105_118_250_710), (&two, p2, 378_159_776_647)] {
        let n = NativeSource::new(&link.executor, epoch, None);
        let w: Witness = store
            .work_router_pinned_witness_for(
                crate::work_router::WorkRole::Executor,
                &link.executor,
                (&link.origin, &link.local_router, &link.remote_router),
            )
            .unwrap();
        Executor::append_target(
            &mut all,
            n.runtime.clone(),
            RuntimeClockSource::bind(n.runtime.clone()).unwrap(),
            &format!("surface:{}", "cd".repeat(32)),
            vec![(peer, w)],
            None,
        );
        store
            .peering_pin_link(&PeerLinkPin {
                household: link.household.clone(),
                local_router: link.local_router.clone(),
                remote_router: link.remote_router.clone(),
                attending: link.remote_router.clone(),
            })
            .unwrap();
        store
            .peering_pin_origin_binding(&crate::peering::OriginBinding {
                sender: link.remote_router.clone(),
                origin: link.origin.clone(),
                actor: link.recv_actor.clone(),
                ticket: None,
            })
            .unwrap();
        store
            .peering_pin_route(&crate::peering::PeerRoutePin {
                household: link.household.clone(),
                sender: link.remote_router.clone(),
                receiver: link.local_router.clone(),
                origin: link.origin.clone(),
                target: link.executor.clone(),
                capability: "intent.request".into(),
            })
            .unwrap();
        natives.push(n);
    }
    for layer in crate::peering::AuthorityLayer::ALL {
        store
            .peering_set_layer_grant(layer, "intent.request", true)
            .unwrap();
    }
    let store = Arc::new(Mutex::new(store));
    let service = Service {
        local: hub,
        links: Arc::new(
            [(&one, p1), (&two, p2)]
                .into_iter()
                .map(|(link, peer)| {
                    (
                        peer,
                        PeerLinkPin {
                            household: link.household.clone(),
                            local_router: link.local_router.clone(),
                            remote_router: link.remote_router.clone(),
                            attending: link.remote_router.clone(),
                        },
                    )
                })
                .collect(),
        ),
        // Deliberately unusable fallback. Each valid route needs its target clock.
        router: PeeringRouter::new(
            hub,
            store.clone(),
            Arc::new(|| None),
            Arc::new(|| true),
            PeeringLimits::default(),
        ),
        operations: Arc::new(tokio::sync::Semaphore::new(32)),
        driver: None,
        work_clock: None,
        executor: None,
    }
    .with_executor(Arc::new(Executor::dispatcher(all).unwrap()));
    for (i, (link, peer, epoch)) in [(&one, p1, 105_118_250_710_u64), (&two, p2, 378_159_776_647)]
        .into_iter()
        .enumerate()
    {
        let request = |id: &str, target: &str, deadline: u64| {
            json!({
            "method":"peer.route","correlation_id":id,"household":link.household,
            "sender":link.remote_router,"receiver":link.local_router,"origin":link.origin,
            "target":target,"actor":link.recv_actor,"capability":"intent.request",
            "deadline":deadline,"payload":{"request":id,"owner":link.owner,
            "executor":target,"turn":"11".repeat(16),"call":id,"epoch":1,
            "deadline":deadline,"kind":"ask","text":"fixture"}})
        };
        let context = |peer| PeeringContext {
            peer,
            local: hub,
            mutual_enrolled: true,
            received_at: tokio::time::Instant::now(),
        };
        let before: i64 = store
            .lock()
            .unwrap()
            .db
            .query_row("SELECT COUNT(*) FROM peering_inbox", [], |r| r.get(0))
            .unwrap();
        let wrong = if i == 0 { &two.executor } else { &one.executor };
        for (j, foreign) in [(0, peer), (1, p3)] {
            let id = format!("{:032x}", 100 + i * 10 + j);
            let reply = service
                .handle_route(context(foreign), request(&id, wrong, epoch + 5_000_000))
                .await;
            assert_eq!(reply["error"]["code"], "permission_denied", "{reply}");
        }
        assert_eq!(
            store
                .lock()
                .unwrap()
                .db
                .query_row("SELECT COUNT(*) FROM peering_inbox", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            before
        );
        let id = format!("{:032x}", 200 + i);
        let reply = service
            .handle_route(
                context(peer),
                request(&id, &link.executor, epoch + 5_000_000),
            )
            .await;
        assert_eq!(reply["method"], "peer.accepted", "{reply}");
        let id = format!("{:032x}", 300 + i);
        let reply = service
            .handle_route(context(peer), request(&id, &link.executor, epoch - 1))
            .await;
        assert_eq!(reply["error"]["code"], "deadline_exceeded", "{reply}");
    }
    // Exercise the actual encrypted Service::serve_work owner selection too.
    // Each accepted ask has no provider, so its own worker ends before attempt.
    let service = Arc::new(service);
    let endpoint = super::super::peer_tests::endpoint(key).await;
    for (index, key) in keys.into_iter().enumerate() {
        let client = super::super::peer_tests::endpoint(key).await;
        let listener = endpoint.clone();
        let accept = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
        let connection = client
            .connect(
                iroh::EndpointAddr::new(endpoint.id()).with_ip_addr(endpoint.bound_sockets()[0]),
                coglet_proto::peering::PEERING_ALPN,
            )
            .await
            .unwrap();
        let server = accept.await.unwrap();
        let session = coglet_proto::peering::PeeringSession::new(connection, client.id()).unwrap();
        let serving_client = tokio::spawn(
            session
                .clone()
                .serve(Arc::new(super::super::peer_tests::Client)),
        );
        let serving_host = tokio::spawn(service.clone().serve_work(server));
        let link = if index == 0 { &one } else { &two };
        let enrolled = session
            .enroll(json!({"method":"peer.enroll",
            "correlation_id":"e".repeat(32), "household":link.household,
            "sender":link.remote_router,"receiver":link.local_router,
            "attending":link.remote_router,"offer":{"versions":["0.3","0.1"]}}))
            .await
            .unwrap();
        assert_eq!(enrolled["method"], "peer.enrolled", "{enrolled}");
        let outcome = tokio::time::timeout(Duration::from_secs(5), serving_host)
            .await
            .unwrap()
            .unwrap();
        assert!(outcome, "selected original must consume its own lifetime");
        let dispatcher = service.executor.as_ref().unwrap();
        assert!(dispatcher.for_peer(client.id()).unwrap().is_claimed());
        if index == 0 {
            assert!(!dispatcher.for_peer(p2).unwrap().is_claimed());
        }
        session.revoke();
        client.close().await;
        let _ = serving_client.await.unwrap();
    }
    endpoint.close().await;
    drop(natives);
}
