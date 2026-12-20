//! Fixture readiness only: no production hook, wire change, or auth relaxation.
use super::*;
use coglet_proto::peering::PeeringContext;
use std::{future::Future, pin::Pin};
use tokio::sync::Notify;

pub(super) async fn remote_ready(session: &PeeringSession, expired: &Value) {
    remote_ready_observed(session, expired, || {}).await;
}

async fn remote_ready_observed(session: &PeeringSession, expired: &Value, on_not_ready: impl Fn()) {
    // A local mutual flag does not acknowledge B's reverse-enroll completion.
    // An expired, nonprivate probe cannot admit work; only B's real router
    // deadline refusal proves the receiver has crossed its transport auth gate.
    // Keep this probe separate from the original deadline qualification request.
    let mut probe = expired.clone();
    probe["correlation_id"] = json!("8e".repeat(16));
    probe["payload"]["request"] = json!("8f".repeat(16));
    assert_eq!(probe["deadline"], 1);
    assert_eq!(probe["payload"]["deadline"], 1);
    assert!(probe.get("private").is_none());
    tokio::time::timeout(Duration::from_secs(5), async {
        while !session.is_mutually_enrolled() {
            tokio::task::yield_now().await;
        }
        loop {
            let reply = session.route(probe.clone()).await.unwrap();
            assert_eq!(reply["method"], "peer.failure", "{reply}");
            assert_eq!(reply["correlation_id"], probe["correlation_id"]);
            match reply["error"]["code"].as_str() {
                Some("deadline_exceeded") => return,
                Some("unauthenticated") => {
                    // The ONLY transitional response is ADR-0046's pre-enroll
                    // refusal. Any other refusal/transport error fails the test.
                    assert_eq!(reply["error"]["retryable"], false);
                    on_not_ready();
                    tokio::task::yield_now().await;
                }
                _ => panic!("unexpected readiness refusal: {reply}"),
            }
        }
    })
    .await
    .expect("remote enrollment did not become ready within five seconds");
}

struct EnrollObserved {
    router: Arc<PeeringRouter>,
    returned: Arc<Notify>,
    route_calls: Arc<std::sync::atomic::AtomicUsize>,
}
impl PeeringHandler for EnrollObserved {
    fn handle_enroll<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let reply = self.router.handle_enroll(ctx, request).await;
            assert_eq!(reply["method"], "peer.enrolled");
            self.returned.notify_one();
            reply
        })
    }
    fn handle_route<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        self.route_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.router.handle_route(ctx, request)
    }
}

// Current-thread execution is intentional: the biased select observes A's
// enrollment handler return before polling B's enroll future again. Holding that
// real future prevents its reply+EOF validation/outbound flag store, while A's
// independent serve task can set its inbound flag and reply normally. No raw
// re-enrollment model or mock deadline response is involved. This establishes a
// transport scheduling cut, NOT attribution of the historical daemon failure.
#[tokio::test(flavor = "current_thread")]
async fn held_reverse_completion_fences_remote_readiness_before_real_deadline() {
    tokio::time::timeout(Duration::from_secs(15), held_reverse_proof())
        .await
        .expect("held reverse-completion proof exceeded fifteen seconds");
}

async fn held_reverse_proof() {
    let (a, b) = (node(&SecretKey::generate()), node(&SecretKey::generate()));
    let mut endpoints = Vec::new();
    for _ in 0..2 {
        endpoints.push(
            Endpoint::builder(presets::Minimal)
                .clear_ip_transports()
                .alpns(vec![PEERING_ALPN.to_vec()])
                .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
                .unwrap()
                .bind()
                .await
                .unwrap(),
        );
    }
    let (ep_a, ep_b) = (&endpoints[0], &endpoints[1]);
    let target = EndpointAddr::new(ep_b.id()).with_ip_addr(
        ep_b.bound_sockets()
            .into_iter()
            .find(|a| a.is_ipv4())
            .unwrap(),
    );
    let (conn_a, conn_b) = tokio::join!(ep_a.connect(target, PEERING_ALPN), async {
        ep_b.accept().await.unwrap().await.unwrap()
    });
    let conn_a = conn_a.unwrap();
    let sa = PeeringSession::new(conn_a, ep_a.id()).unwrap();
    let sb = PeeringSession::new(conn_b, ep_b.id()).unwrap();
    let (hub_a, hub_b) = (format!("hub:{}", ep_a.id()), format!("hub:{}", ep_b.id()));
    let household = "77".repeat(16);
    let (face, exec) = (a.witness.target.clone(), b.witness.target.clone());
    let (actor_a, actor_b) = (actor("a1"), actor("b2"));
    pin_peering(
        &mut a.store.lock().unwrap(),
        &household,
        &hub_a,
        &hub_b,
        &hub_a,
        &face,
        &exec,
        &actor_b,
        true,
    );
    pin_peering(
        &mut b.store.lock().unwrap(),
        &household,
        &hub_b,
        &hub_a,
        &hub_a,
        &face,
        &exec,
        &actor_a,
        false,
    );
    let router = |id, store| {
        Arc::new(PeeringRouter::new(
            id,
            store,
            Arc::new(|| Some(100)),
            Arc::new(|| true),
            PeeringLimits::default(),
        ))
    };
    let returned = Arc::new(Notify::new());
    // JoinSet aborts both serve tasks even on timeout/assertion failure.
    let mut serving = tokio::task::JoinSet::new();
    serving.spawn(sa.clone().serve(Arc::new(EnrollObserved {
        router: router(ep_a.id(), a.store.clone()),
        returned: returned.clone(),
        route_calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    })));
    let route_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    serving.spawn(sb.clone().serve(Arc::new(EnrollObserved {
        router: router(ep_b.id(), b.store.clone()),
        returned: Arc::new(Notify::new()),
        route_calls: route_calls.clone(),
    })));
    let enroll = |corr: &str, sender: &str, receiver: &str| json!({"method":"peer.enroll","correlation_id":corr.repeat(16),"household":household,"sender":sender,"receiver":receiver,"attending":hub_a,"offer":{"versions":["0.1"]}});
    assert_eq!(
        sa.enroll(enroll("81", &hub_a, &hub_b)).await.unwrap()["method"],
        "peer.enrolled"
    );
    let reverse = sb.enroll(enroll("82", &hub_b, &hub_a));
    tokio::pin!(reverse);
    tokio::select! {
        biased;
        _ = returned.notified() => {},
        reply = &mut reverse => panic!("reverse completion escaped the held phase: {reply:?}"),
    }
    // reverse stays pinned and UNPOLLED until the explicit release below.
    while !sa.is_mutually_enrolled() {
        tokio::task::yield_now().await;
    }
    assert!(!sb.is_mutually_enrolled());
    let expired = json!({"method":"peer.route","correlation_id":"90".repeat(16),"household":household,"sender":hub_a,"receiver":hub_b,"origin":face,"target":exec,"actor":actor_a,"capability":"intent.request","deadline":1,"payload":{"request":"10".repeat(16),"owner":format!("coglet:{}", "0b".repeat(32)),"executor":exec,"turn":"22".repeat(16),"call":"33".repeat(16),"epoch":1,"deadline":1,"kind":"ask","text":"synthetic readiness proof"}});
    let refused = sa.route(expired.clone()).await.unwrap();
    assert_eq!(refused["error"]["code"], "unauthenticated");
    assert_eq!(b.store.lock().unwrap().peering_receipt_count().unwrap(), 0);
    assert_eq!(b.store.lock().unwrap().peering_inbox_len().unwrap(), 0);
    let not_ready = Notify::new();
    let ready = remote_ready_observed(&sa, &expired, || not_ready.notify_one());
    tokio::pin!(ready);
    tokio::select! {
        biased;
        _ = not_ready.notified() => {},
        _ = &mut ready => panic!("local mutual flag incorrectly qualified remote readiness"),
    }
    assert!(!sb.is_mutually_enrolled());
    assert_eq!(route_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    // Explicit release: allow B's REAL enroll future to consume reply+EOF.
    assert_eq!(reverse.await.unwrap()["method"], "peer.enrolled");
    assert!(sb.is_mutually_enrolled());
    ready.await;
    let refused = sa.route(expired.clone()).await.unwrap();
    assert_eq!(refused["method"], "peer.failure");
    assert_eq!(refused["error"]["code"], "deadline_exceeded");
    assert_eq!(route_calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(b.store.lock().unwrap().peering_receipt_count().unwrap(), 0);
    assert_eq!(b.store.lock().unwrap().peering_inbox_len().unwrap(), 0);
    serving.shutdown().await;
    for ep in endpoints {
        ep.close().await;
    }
}
