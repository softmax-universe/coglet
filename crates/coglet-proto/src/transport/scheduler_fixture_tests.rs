//! Scheduler-custody mechanism probe, not a claim of historical timing.
//! The two occupied classifications are held explicitly, not produced by load.
use super::*;
use iroh::{Endpoint, SecretKey, endpoint::presets};
use std::sync::atomic::AtomicUsize;

struct CountEnroll(AtomicUsize);
impl OperationHandler for CountEnroll {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            assert_eq!(request["method"], "hub.enroll");
            json!({"type":"reply","correlation_id":request["correlation_id"],"result":{"selection":{"version":"2.0"},"device":ctx.peer.to_string(),"hub":ctx.local.to_string()}})
        })
    }
}
struct Pair {
    hub: Endpoint,
    device: Endpoint,
    server: Session,
    client: Session,
}
async fn pair(label: &str) -> Pair {
    let key = |role: &str| {
        use sha2::{Digest, Sha256};
        SecretKey::from_bytes(
            &Sha256::digest(format!("scheduler-fixture-probe:{label}:{role}")).into(),
        )
    };
    let hub = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .secret_key(key("hub"))
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let device = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .secret_key(key("device"))
        .bind()
        .await
        .unwrap();
    let listener = hub.clone();
    let accepted = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
    let connection = device.connect(hub.addr(), ALPN).await.unwrap();
    let server = Session::new(accepted.await.unwrap(), hub.id(), Role::Hub).unwrap();
    let client = Session::new(connection, device.id(), Role::Device).unwrap();
    Pair {
        hub,
        device,
        server,
        client,
    }
}
fn enroll() -> Value {
    json!({"method":"hub.enroll","target":null,"correlation_id":"ae".repeat(16),"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":10000})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shared_fixture_classifications_reset_third_enrollment_but_unique_identities_do_not() {
    tokio::time::timeout(Duration::from_secs(30), async {
        // Three independently bound encrypted connections, same authenticated
        // identities: their receiver Sessions share the process-wide scheduler.
        let a = pair("shared").await;
        let b = pair("shared").await;
        let c = pair("shared").await;
        assert_eq!(a.hub.id(), b.hub.id());
        assert_eq!(b.device.id(), c.device.id());
        let held_a = a.server.scheduler.classify().unwrap();
        let held_b = b.server.scheduler.classify().unwrap();
        let handler = Arc::new(CountEnroll(AtomicUsize::new(0)));
        let serve = tokio::spawn(c.server.clone().serve(handler.clone()));
        let error = c.client.request(enroll()).await.unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("stream reset by peer: error 1")
                || message.contains("sending stopped by peer: error 1"),
            "{error}"
        );
        assert_eq!(handler.0.load(Ordering::SeqCst), 0);
        drop((held_a, held_b));
        // Same authenticated reconnect scope, not a fresh identity: releasing
        // the original permits admits the original still-unhandled enrollment.
        let reply = c.client.request(enroll()).await.unwrap();
        assert!(reply.get("error").is_none(), "{reply}");
        assert_eq!(handler.0.load(Ordering::SeqCst), 1);
        serve.abort();
        let _ = serve.await;
        for p in [a, b, c] {
            p.device.close().await;
            p.hub.close().await;
        }

        let a = pair("unique-a").await;
        let b = pair("unique-b").await;
        let c = pair("unique-c").await;
        assert_ne!(a.hub.id(), b.hub.id());
        assert_ne!(b.device.id(), c.device.id());
        let held_a = a.server.scheduler.classify().unwrap();
        let held_b = b.server.scheduler.classify().unwrap();
        let handler = Arc::new(CountEnroll(AtomicUsize::new(0)));
        let serve = tokio::spawn(c.server.clone().serve(handler.clone()));
        let reply = c.client.request(enroll()).await.unwrap();
        assert!(reply.get("error").is_none(), "{reply}");
        assert_eq!(handler.0.load(Ordering::SeqCst), 1);
        drop((held_a, held_b));
        serve.abort();
        let _ = serve.await;
        for p in [a, b, c] {
            p.device.close().await;
            p.hub.close().await;
        }
    })
    .await
    .unwrap();
}
