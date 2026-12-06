//! Real PeeringSession publisher + production operator socket. The route handler
//! and publication policy are synthetic: NOT installed private/provider proof.
use super::*;
use coglet_proto::{
    peering::{
        PEERING_ALPN, PeeringContext, PeeringHandler, PeeringRouteReply, PeeringSession,
        peer_accepted, peer_enrolled,
    },
    transport::PublicationRefused,
    wire::{read_frame, write_frame},
};
use std::{
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicUsize, Ordering},
};

#[derive(Default)]
struct Counts {
    polls: AtomicUsize,
    pending: AtomicUsize,
    ack: AtomicUsize,
}
struct Observed {
    registration: Arc<dyn ReplyPublication>,
    counts: Arc<Counts>,
}
impl ReplyPublication for Observed {
    fn with_poll(
        &self,
        poll: &mut dyn FnMut() -> Result<(), PublicationRefused>,
    ) -> Result<(), PublicationRefused> {
        self.registration.with_poll(&mut || {
            self.counts.polls.fetch_add(1, Ordering::SeqCst);
            poll()
        })
    }
    fn pending(&self) {
        self.counts.pending.fetch_add(1, Ordering::SeqCst);
    }
    fn acknowledged(&self) {
        self.counts.ack.fetch_add(1, Ordering::SeqCst);
    }
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.registration.cancelled()
    }
}
struct Handler(std::sync::Mutex<Option<Arc<dyn ReplyPublication>>>);
impl PeeringHandler for Handler {
    fn handle_enroll<'a>(
        &'a self,
        _: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move { peer_enrolled(request["correlation_id"].as_str().unwrap()) })
    }
    fn handle_route<'a>(
        &'a self,
        _: PeeringContext,
        _: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        panic!("must not fall back to an unguarded reply")
    }
    fn handle_route_reply<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = PeeringRouteReply> + Send + 'a>> {
        Box::pin(async move {
            assert!(ctx.mutual_enrolled);
            PeeringRouteReply::guarded(
                peer_accepted(request["correlation_id"].as_str().unwrap()),
                self.0.lock().unwrap().take().unwrap(),
            )
        })
    }
}
async fn endpoint(blocked: bool) -> iroh::Endpoint {
    let config = iroh::endpoint::QuicTransportConfig::builder();
    let config = if blocked {
        config
            .send_window(16)
            .stream_receive_window(16u32.into())
            .build()
    } else {
        config.build()
    };
    iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .alpns(vec![PEERING_ALPN.to_vec()])
        .transport_config(config)
        .bind()
        .await
        .unwrap()
}
async fn until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("actual publication lifecycle observation");
}
fn enroll(id: u8, a: iroh::EndpointId, b: iroh::EndpointId, attending: iroh::EndpointId) -> Value {
    json!({"method":"peer.enroll", "correlation_id":format!("{id:02x}").repeat(16),
        "household":"22".repeat(16), "sender":format!("hub:{a}"), "receiver":format!("hub:{b}"),
        "attending":format!("hub:{attending}"), "offer":{"versions":["0.1"]}})
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_revoke_waits_for_actual_peering_pending_reset_or_normal_ack() {
    for blocked in [false, true] {
        let f = Fixture::new().await;
        let registration = f.register();
        let counts = Arc::new(Counts::default());
        let publication: Arc<dyn ReplyPublication> = Arc::new(Observed {
            registration: registration.clone(),
            counts: counts.clone(),
        });
        let handler = Arc::new(Handler(std::sync::Mutex::new(Some(publication))));
        let a = endpoint(blocked).await;
        let b = endpoint(blocked).await;
        let listener = b.clone();
        let accepted = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
        let client = a
            .connect(
                iroh::EndpointAddr::new(b.id()).with_ip_addr(b.bound_sockets()[0]),
                PEERING_ALPN,
            )
            .await
            .unwrap();
        let server = accepted.await.unwrap();
        let session_a = PeeringSession::new(client.clone(), a.id()).unwrap();
        let session_b = PeeringSession::new(server.clone(), b.id()).unwrap();
        let serve_a = tokio::spawn(session_a.clone().serve(handler.clone()));
        let serve_b = tokio::spawn(session_b.clone().serve(handler));
        for (session, request) in [
            (&session_a, enroll(1, a.id(), b.id(), a.id())),
            (&session_b, enroll(2, b.id(), a.id(), a.id())),
        ] {
            assert_eq!(
                session.enroll(request).await.unwrap()["method"],
                "peer.enrolled"
            );
        }
        let (mut send, mut recv) = client.open_bi().await.unwrap();
        let corr = "d1".repeat(16);
        write_frame(&mut send, &json!({"method":"peer.route","correlation_id":corr,
            "household":"22".repeat(16),"sender":format!("hub:{}",a.id()),"receiver":format!("hub:{}",b.id()),
            "origin":format!("coglet:{}","11".repeat(32)),"target":format!("coglet:{}","22".repeat(32)),
            "actor":"33".repeat(32),"capability":"home.query","deadline":5000,"payload":{"query":"synthetic"}})).await.unwrap();
        send.finish().unwrap();
        let revoke = f.request(5, true);
        if blocked {
            until(|| counts.pending.load(Ordering::SeqCst) > 0).await;
            let prior = counts.polls.load(Ordering::SeqCst);
            assert_eq!(f.call(&revoke).await["receipt"]["state"], "queued");
            // Extra retained owner makes that first queued observation deterministic;
            // the actual publisher still owns the same registration independently.
            drop(registration);
            let applied = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let response = f.call(&revoke).await;
                    if response["receipt"]["state"] != "queued" {
                        break response;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert_eq!(applied["receipt"]["state"], "applied", "{applied}");
            assert_eq!(
                counts.polls.load(Ordering::SeqCst),
                prior,
                "no actual post-deny write"
            );
            assert_eq!(counts.ack.load(Ordering::SeqCst), 0);
            match tokio::time::timeout(Duration::from_secs(5), recv.read_to_end(4096))
                .await
                .unwrap()
            {
                Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(
                    code,
                ))) => assert_eq!(code, 1u32.into()),
                other => panic!("must reset(1), not publish terminal bytes: {other:?}"),
            }
        } else {
            assert_eq!(read_frame(&mut recv).await.unwrap(), peer_accepted(&corr));
            assert!(recv.read_to_end(1).await.unwrap().is_empty());
            until(|| counts.ack.load(Ordering::SeqCst) == 1).await;
            drop(registration);
            until(|| {
                f.db()
                    .query_row(
                        "SELECT NOT EXISTS(SELECT 1 FROM proto_publications WHERE active=1)",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap()
            })
            .await;
            assert_eq!(f.call(&revoke).await["receipt"]["state"], "applied");
        }
        assert_eq!(
            f.authority
                .authorize(f.device, "hub.status", None, Some(10), 1),
            Err(AuthorityError::PermissionDenied)
        );
        serve_a.abort();
        serve_b.abort();
        let _ = serve_a.await;
        let _ = serve_b.await;
        client.close(0u32.into(), b"done");
        server.close(0u32.into(), b"done");
        a.close().await;
        b.close().await;
        f.close().await;
    }
}
