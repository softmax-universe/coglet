//! Owner-only relay acceptance uses the production Kernel over authenticated
//! iroh, then its scoped local consumer API (not an export lease). The SAME
//! source's real adapter-produced history reaches the existing read receiver.
use super::*;

struct EventLink {
    hub: Endpoint,
    device: Endpoint,
    session: Session,
    server:
        tokio::task::JoinHandle<std::result::Result<(), coglet_proto::transport::TransportError>>,
}
impl EventLink {
    async fn connect(fx: &Fx, kernel: &Kernel, device_key: &SecretKey, target: &str) -> Self {
        kernel.open_window(Duration::from_secs(30)).await.unwrap();
        let token = kernel
            .invite(
                device_key.public(),
                Duration::from_secs(30),
                vec![Grant {
                    method: "hub.events".into(),
                    target: Some(target.into()),
                    expires: 1000,
                    generation: 0,
                }],
            )
            .await
            .unwrap();
        let hub = endpoint(fx.hub.clone(), true).await;
        let device = endpoint(device_key.clone(), false).await;
        let listener = hub.clone();
        let accepting =
            tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
        let conn = device.connect(hub.addr(), ALPN).await.unwrap();
        let server = Session::with_clock(
            accepting.await.unwrap(),
            hub.id(),
            Role::Hub,
            Arc::new(|| Some(1)),
        )
        .unwrap();
        let server = tokio::spawn(server.serve(Arc::new(kernel.clone())));
        let session =
            Session::with_clock(conn, device.id(), Role::Device, Arc::new(|| Some(1))).unwrap();
        let req = json!({"method":"hub.enroll","target":null,"correlation_id":id(1400),
            "params":{"invite":token,"offer":{"versions":["2.0"]}},"timeout_ms":10000});
        let reply = session.request(req).await.unwrap();
        assert!(reply.get("result").is_some(), "{reply}");
        Self {
            hub,
            device,
            session,
            server,
        }
    }
    async fn close(self) {
        self.server.abort();
        let _ = self.server.await;
        self.hub.close().await;
        self.device.close().await;
    }
}
async fn registry(fx: &Fx) -> Kernel {
    let k = fx.open();
    let mut a = fx.reg_a();
    let mut b = fx.reg_b();
    let methods = ["hub.events", "manage.read", "manage.tail_log", "hub.status"];
    a.delegation = delegation_methods(fx, &fx.a, &fx.dev_a, &methods);
    b.delegation = delegation_methods(fx, &fx.b, &fx.dev_b, &methods);
    k.register(a).await.unwrap();
    k.register(b).await.unwrap();
    k
}
fn event(fx: &Fx, seq: u64) -> Value {
    json!({"source":fx.source,"kind":"speech.start","seq":seq,"logical_time":1201,
        "payload":{"utterance":id(1401),"position_ms":0},"correlation_id":id(1402)})
}
fn events(target: &str, event: &Value, n: u64) -> Value {
    json!({"method":"hub.events","target":target,"correlation_id":id(n),
        "params":{"offset":0,"events":[event]},"timeout_ms":10000})
}
fn no_payload(reply: &Value, event: &Value) {
    assert_eq!(reply["error"]["code"], "permission_denied", "{reply}");
    assert!(reply.get("result").is_none(), "{reply}");
    assert!(
        !reply
            .to_string()
            .contains(event["payload"]["utterance"].as_str().unwrap()),
        "{reply}"
    );
}
fn no_lease(host: &Host, source: &str) {
    let adapter = SurfaceSession::with_service(
        SurfaceBinding::new(source.into(), vec![host.target.clone()]).unwrap(),
        host.handler.share_service(&host.target).unwrap(),
    )
    .unwrap();
    assert_eq!(
        adapter.grant_epoch(),
        0,
        "ordinary authority must not install adapter leases"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relay_private_owner_only() {
    let mut fx = Fx::new();
    fx.hub = key(91);
    fx.dev_a = key(92);
    fx.dev_b = key(93);
    let k = registry(&fx).await;
    let owner = cog(&fx.a);
    let foreign = cog(&fx.b);
    let ingress = EventLink::connect(&fx, &k, &fx.dev_a, &owner).await;
    let other = EventLink::connect(&fx, &k, &fx.dev_b, &foreign).await;
    let event = event(&fx, 1);
    let req = events(&owner, &event, 1410);
    let admitted = ingress.session.request(req.clone()).await.unwrap();
    assert_eq!(admitted["result"]["next_offset"], 1, "{admitted}");
    let deliveries = k.private_deliveries(&owner, &fx.source, 1).await.unwrap();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].1, event);
    assert!(k.private_deliveries(&foreign, &fx.source, 1).await.is_err());
    assert!(
        k.private_deliveries(&owner, &format!("surface:{}", key(94).public()), 1)
            .await
            .is_err()
    );
    assert!(
        k.events(&owner).await.unwrap().is_empty(),
        "legacy API cannot export private events"
    );
    assert!(k.event_deliveries(&owner).await.unwrap().is_empty());
    // The foreign host has its own legitimate enrollment + target delegation.
    // Neither that nor claiming the owner's target changes the source audience.
    no_payload(
        &other
            .session
            .request(events(&foreign, &event, 1411))
            .await
            .unwrap(),
        &event,
    );
    no_payload(
        &other
            .session
            .request(events(&owner, &event, 1412))
            .await
            .unwrap(),
        &event,
    );
    let mut wrong_source = event.clone();
    wrong_source["source"] = json!(format!("surface:{}", key(94).public()));
    let mut wrong_source_request = events(&owner, &wrong_source, 1413);
    wrong_source_request["params"]["offset"] = json!(1);
    no_payload(
        &ingress.session.request(wrong_source_request).await.unwrap(),
        &event,
    );
    assert_eq!(
        k.private_deliveries(&owner, &fx.source, 1).await.unwrap(),
        deliveries
    );
    assert!(
        k.ack_private_events(&foreign, &fx.source, 1, &deliveries[0].0)
            .await
            .is_err()
    );
    assert_eq!(
        k.private_deliveries(&owner, &fx.source, 1).await.unwrap(),
        deliveries
    );
    // Existing receiver, real adapter ingress and committed output: a valid
    // method grant is still not the source/owner/actor private binding.
    let alice = cog(&key(21));
    let subscriber = cog(&key(23));
    let host = Host::new(&fx, &fx.a, &fx.dev_a, &[alice.clone(), subscriber.clone()]);
    host.handler
        .provision_private_owner(
            &owner,
            &fx.source,
            vec!["speech.end".into(), "speech.start".into()],
            BTreeSet::from([alice.clone()]),
        )
        .await
        .unwrap();
    no_lease(&host, &fx.source);
    let step = host.commit_private_event(&fx, Some(&deliveries[0].1));
    let service = host.handler.share_service(&owner).unwrap();
    assert!(
        service.lock().unwrap().records()[0]["events"]
            .as_array()
            .unwrap()
            .contains(&event),
        "the exact router-admitted event/correlation must reach durable receiver history"
    );
    let link = Link::connect(&fx, &host).await;
    positive(&link, &host, &alice, step).await;
    all_denied(&link, &host, &subscriber).await;
    k.ack_private_events(&owner, &fx.source, 1, &deliveries[0].0)
        .await
        .unwrap();
    assert!(
        k.private_deliveries(&owner, &fx.source, 1)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        ingress.session.request(req).await.unwrap()["result"],
        admitted["result"]
    );
    assert!(
        k.private_deliveries(&owner, &fx.source, 1)
            .await
            .unwrap()
            .is_empty(),
        "retry is receipt-only"
    );
    link.close().await;
    ingress.close().await;
    other.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relay_subscription_not_authority() {
    let mut fx = Fx::new();
    fx.hub = key(101);
    fx.dev_a = key(102);
    fx.dev_b = key(103);
    let k = registry(&fx).await;
    let (owner, subscribed_target) = (cog(&fx.a), cog(&fx.b));
    let (delegated_key, delegated_device) = (key(105), key(106));
    let delegated_target = cog(&delegated_key);
    k.register(reg(&fx.hub, &delegated_key, &delegated_device, vec![]))
        .await
        .unwrap();
    let alice = cog(&key(21));
    let subscriber = cog(&key(23));
    let enrolled_actor = cog(&key(24));
    let old = Host::new(&fx, &fx.a, &fx.dev_a, &[alice.clone(), subscriber.clone()]);
    let subscribed = Host::new(&fx, &fx.b, &fx.dev_b, std::slice::from_ref(&subscriber));
    let delegated = Host::fixture(
        &fx,
        &delegated_key,
        &delegated_device,
        std::slice::from_ref(&subscriber),
        false,
        &[],
    );
    assert_eq!(
        subscribed.setup["manifest"]["subscriptions"],
        json!(["speech.start"])
    );
    assert_eq!(delegated.setup["manifest"]["subscriptions"], json!([]));
    old.handler
        .provision_private_owner(
            &owner,
            &fx.source,
            vec!["speech.end".into(), "speech.start".into()],
            BTreeSet::from([alice.clone()]),
        )
        .await
        .unwrap();
    for host in [&subscribed, &delegated] {
        host.handler
            .provision_private_observer(&host.target, &fx.source, 1)
            .await
            .unwrap();
    }
    for host in [&old, &subscribed, &delegated] {
        no_lease(host, &fx.source);
    }
    let old_link = Link::connect(&fx, &old).await;
    let subscribed_link = Link::connect(&fx, &subscribed).await;
    let delegated_link = Link::connect(&fx, &delegated).await;
    // Three distinct actual setups: a subscribed manifest with ordinary grants;
    // an enrolled peer with no registry/delegation; and an unsubscribed target
    // with a valid hosting delegation. None has the source's effective policy.
    let enrolled = EventLink::connect(&fx, &k, &key(104), &owner).await;
    let subscribed_ingress = EventLink::connect(&fx, &k, &fx.dev_b, &subscribed_target).await;
    let delegated_ingress = EventLink::connect(&fx, &k, &delegated_device, &delegated_target).await;
    let event = event(&fx, 1);
    for (link, target, op) in [
        (&enrolled, &owner, 1421),
        (&subscribed_ingress, &subscribed_target, 1422),
        (&delegated_ingress, &delegated_target, 1423),
    ] {
        no_payload(
            &link
                .session
                .request(events(target, &event, op))
                .await
                .unwrap(),
            &event,
        );
    }
    for (link, host) in [
        (&subscribed_link, &subscribed),
        (&delegated_link, &delegated),
    ] {
        denial(
            &link
                .session
                .request(request(host, "manage.read", &subscriber, 1424))
                .await
                .unwrap(),
        );
        assert!(
            k.private_deliveries(&host.target, &fx.source, 1)
                .await
                .is_err()
        );
        no_lease(host, &fx.source);
        assert!(
            host.handler
                .authorize_private_export(&host.target, &fx.source, "speech.start", &subscriber)
                .is_err()
        );
    }
    assert!(
        k.private_deliveries(&owner, &fx.source, 1)
            .await
            .unwrap()
            .is_empty()
    );
    // The exact same observation succeeds only through the explicitly owned
    // source, then reaches actual adapter admission/retained runtime history.
    let owner_ingress = EventLink::connect(&fx, &k, &fx.dev_a, &owner).await;
    let accepted = owner_ingress
        .session
        .request(events(&owner, &event, 1425))
        .await
        .unwrap();
    assert_eq!(accepted["result"]["next_offset"], 1, "{accepted}");
    let captured = k.private_deliveries(&owner, &fx.source, 1).await.unwrap();
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0].1, event);
    let step = old.commit_private_event(&fx, Some(&captured[0].1));
    all_denied(&old_link, &old, &subscriber).await;
    all_denied(&old_link, &old, &enrolled_actor).await;
    positive(&old_link, &old, &alice, step).await;
    for host in [&subscribed, &delegated] {
        no_lease(host, &fx.source);
    }
    assert!(
        old.handler
            .authorize_private_export(&owner, &fx.source, "speech.start", &subscriber)
            .is_err()
    );
    k.ack_private_events(&owner, &fx.source, 1, &captured[0].0)
        .await
        .unwrap();
    old_link.close().await;
    subscribed_link.close().await;
    delegated_link.close().await;
    enrolled.close().await;
    subscribed_ingress.close().await;
    delegated_ingress.close().await;
    owner_ingress.close().await;
}
