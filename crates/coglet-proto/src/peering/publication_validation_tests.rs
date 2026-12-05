//! Validation-refusal custody order on the actual responder/real iroh streams.
//! Synthetic enrollment flags and publication: NOT installed authority proof.
use super::*;
use crate::transport::{PublicationRefused, ReplyPublication};

struct Registration {
    reset: Arc<AtomicBool>,
    retired: Arc<AtomicBool>,
    reset_before_retired: Arc<AtomicBool>,
}
impl Drop for Registration {
    fn drop(&mut self) {
        self.reset_before_retired
            .store(self.reset.load(Ordering::SeqCst), Ordering::SeqCst);
        self.retired.store(true, Ordering::SeqCst);
    }
}
impl ReplyPublication for Registration {
    fn with_poll(
        &self,
        _poll: &mut dyn FnMut() -> Result<(), PublicationRefused>,
    ) -> Result<(), PublicationRefused> {
        panic!("invalid response must not reach a publication poll")
    }
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(std::future::pending())
    }
}
struct Handler {
    reply: Value,
    reset: Arc<AtomicBool>,
    retired: Arc<AtomicBool>,
    reset_before_retired: Arc<AtomicBool>,
}
impl PeeringHandler for Handler {
    fn handle_enroll<'a>(
        &'a self,
        _ctx: PeeringContext,
        _request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        panic!("not an enrollment fixture")
    }
    fn handle_route<'a>(
        &'a self,
        _ctx: PeeringContext,
        _request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        panic!("no ordinary fallback")
    }
    fn handle_route_reply<'a>(
        &'a self,
        _ctx: PeeringContext,
        _request: Value,
    ) -> Pin<Box<dyn Future<Output = PeeringRouteReply> + Send + 'a>> {
        Box::pin(async move {
            PeeringRouteReply::guarded(
                self.reply.clone(),
                Arc::new(Registration {
                    reset: self.reset.clone(),
                    retired: self.retired.clone(),
                    reset_before_retired: self.reset_before_retired.clone(),
                }),
            )
        })
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invalid_route_reply_resets_before_publication_registration_retires() {
    let endpoint = || async {
        iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")
            .unwrap()
            .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
            .alpns(vec![PEERING_ALPN.to_vec()])
            .bind()
            .await
            .unwrap()
    };
    let a = endpoint().await;
    let b = endpoint().await;
    let accepted = {
        let b = b.clone();
        tokio::spawn(async move { b.accept().await.unwrap().await.unwrap() })
    };
    let address = iroh::EndpointAddr::new(b.id()).with_ip_addr(b.bound_sockets()[0]);
    let client = a.connect(address, PEERING_ALPN).await.unwrap();
    let server = accepted.await.unwrap();
    let session = PeeringSession::new(server.clone(), b.id()).unwrap();
    // This fixture selects responder publication only, not enrollment authority.
    session.inbound_enrolled.store(true, Ordering::SeqCst);
    session.outbound_enrolled.store(true, Ordering::SeqCst);
    let corr = "d1".repeat(16);
    for reply in [
        json!({"method":"peer.accepted"}), // missing required correlation
        peer_enrolled(&corr),              // wrong terminal method
        peer_accepted(&"ff".repeat(16)),   // well-formed but wrong invocation
    ] {
        let reset = Arc::new(AtomicBool::new(false));
        let retired = Arc::new(AtomicBool::new(false));
        let order = Arc::new(AtomicBool::new(false));
        let handler = Arc::new(Handler {
            reply,
            reset: reset.clone(),
            retired: retired.clone(),
            reset_before_retired: order.clone(),
        });
        let (mut send, mut recv) = client.open_bi().await.unwrap();
        let request = json!({
            "method":"peer.route", "correlation_id":corr,
            "household":"22".repeat(16),
            "sender":format!("hub:{}", a.id()), "receiver":format!("hub:{}", b.id()),
            "origin":format!("coglet:{}", "11".repeat(32)),
            "target":format!("coglet:{}", "22".repeat(32)),
            "actor":"33".repeat(32), "capability":"home.query",
            "deadline":5000, "payload":{"query":"synthetic"},
        });
        write_frame(&mut send, &request).await.unwrap();
        send.finish().unwrap();
        let (send, receive) = server.accept_bi().await.unwrap();
        let mut streams = StreamGuard::new(send, receive);
        // Observes local reset/stop calls, NOT peer acknowledgment/application
        // consumption. The wire reset is independently asserted below.
        streams.reset_observer = Some(reset.clone());
        timeout(Duration::from_secs(5), session.respond(streams, handler))
            .await
            .unwrap();
        assert!(reset.load(Ordering::SeqCst));
        assert!(retired.load(Ordering::SeqCst));
        assert!(
            order.load(Ordering::SeqCst),
            "registration retired before actual stream reset"
        );
        let result = timeout(Duration::from_secs(5), recv.read_to_end(4096))
            .await
            .unwrap();
        match result {
            Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) => {
                assert_eq!(code, 1u32.into());
            }
            other => panic!("invalid reply must reset(1), not publish: {other:?}"),
        }
    }
    client.close(0u32.into(), b"fixture complete");
    server.close(0u32.into(), b"fixture complete");
    a.close().await;
    b.close().await;
}
