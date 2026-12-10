//! Real loopback iroh encryption and production Service callback; the local app
//! relay is a synthetic anonymous socket responder, not a native runtime proof.
use super::*;
use coglet_proto::peering::{PEERING_ALPN, peer_enrolled};

pub(super) struct Client;
impl PeeringHandler for Client {
    fn supports_work_clock(&self) -> bool {
        true
    }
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
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            peer_failure(
                request["correlation_id"].as_str().unwrap(),
                "permission_denied",
                false,
            )
        })
    }
}
pub(super) async fn endpoint(key: SecretKey) -> iroh::Endpoint {
    iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
        .secret_key(key)
        .alpns(vec![PEERING_ALPN.to_vec()])
        .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
        .unwrap()
        .bind()
        .await
        .unwrap()
}
#[cfg(feature = "installed-work-host")]
#[tokio::test]
async fn inbound_only_work_dial_drains_when_endpoint_closes() {
    let f = Fixture::new();
    let endpoint = endpoint(f.local_key.clone()).await;
    let service = Arc::new(Service {
        local: f.local,
        links: Arc::new(BTreeMap::new()),
        router: PeeringRouter::new(
            f.local,
            Arc::new(Mutex::new(f.store)),
            Arc::new(|| Some(100)),
            Arc::new(|| true),
            PeeringLimits::default(),
        ),
        operations: Arc::new(tokio::sync::Semaphore::new(32)),
        driver: None,
        executor: None,
        work_clock: None,
    });
    let dial = service.dial_work(endpoint.clone(), f.peer);
    tokio::pin!(dial);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), &mut dial)
            .await
            .is_err(),
        "empty outbound set must not end the inbound original lifetime"
    );
    endpoint.close().await;
    tokio::time::timeout(Duration::from_secs(2), dial)
        .await
        .expect("shutdown must release the drained outbound lifetime sentinel");
}
#[cfg(feature = "installed-work-host")]
#[tokio::test]
async fn outbound_work_preclaim_refusal_closes_original_lifetime() {
    let f = Fixture::new();
    let local = endpoint(f.local_key.clone()).await;
    let remote = endpoint(f.peer_key.clone()).await;
    // Startup deliberately refuses a Store containing attempted Work. This
    // pre-claim test needs only a pinned peer, not Fixture's attempted request.
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("preclaim.db")).unwrap();
    store
        .peering_pin_link(&PeerLinkPin {
            household: f.link.household.clone(),
            local_router: f.link.local_router.clone(),
            remote_router: f.link.remote_router.clone(),
            attending: f.link.local_router.clone(),
        })
        .unwrap();
    let mut service = Service::from_store(
        Arc::new(Mutex::new(store)),
        f.local,
        serde_json::from_value(json!({
            "links": [{"household": f.link.household, "local_router": f.link.local_router,
                "remote_router": f.link.remote_router, "attending": f.link.local_router}],
            "drive": {"epoch": "8".repeat(32), "initial_logical_us": 100,
                "peers": {(f.link.remote_router): {"receiver_clock_offset": 0,
                    "addresses": remote.bound_sockets()}}}
        }))
        .unwrap(),
    )
    .unwrap();
    // Force a real pre-claim serve_work refusal after a successful connection.
    service.links = Arc::new(BTreeMap::new());
    let accept = tokio::spawn(async move {
        let connection = remote.accept().await.unwrap().await.unwrap();
        connection.closed().await;
        remote.close().await;
    });
    tokio::time::timeout(
        Duration::from_secs(3),
        Arc::new(service).dial_work(local.clone(), f.peer),
    )
    .await
    .expect("pre-claim refusal must close, not wait for an inbound original");
    assert!(local.is_closed());
    accept.await.unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_service_work_clock_negotiates_only_with_source_and_rechecks_after_relay() {
    for mode in ["valid", "missing", "stale", "revoke", "legacy"] {
        let f = Fixture::new();
        let a = endpoint(f.local_key.clone()).await;
        let b = endpoint(f.peer_key.clone()).await;
        let (socket, mut app) = UnixStream::pair().unwrap();
        let source = Arc::new(Source {
            coglet: f.link.origin.clone(),
            socket: Mutex::new(Some(socket)),
        });
        let store = Arc::new(Mutex::new(f.store));
        let peer_pin = PeerLinkPin {
            household: f.link.household.clone(),
            local_router: f.link.local_router.clone(),
            remote_router: f.link.remote_router.clone(),
            attending: f.link.local_router.clone(),
        };
        let service = Arc::new(Service {
            local: f.local,
            links: Arc::new(BTreeMap::from([(f.peer, peer_pin.clone())])),
            router: PeeringRouter::new(
                f.local,
                store.clone(),
                Arc::new(|| Some(100)),
                Arc::new(|| true),
                PeeringLimits::default(),
            ),
            operations: Arc::new(tokio::sync::Semaphore::new(32)),
            driver: None,
            #[cfg(feature = "installed-work-host")]
            executor: None,
            work_clock: if mode == "legacy" { None } else { Some(source) },
        });
        assert_eq!(
            service.enrollment_offer(&peer_pin)["offer"]["versions"],
            if mode == "legacy" {
                json!(["0.1"])
            } else {
                json!(["0.3", "0.1"])
            }
        );
        let listen = a.clone();
        let accepted = tokio::spawn(async move { listen.accept().await.unwrap().await.unwrap() });
        let cb = b
            .connect(
                iroh::EndpointAddr::new(a.id()).with_ip_addr(a.bound_sockets()[0]),
                PEERING_ALPN,
            )
            .await
            .unwrap();
        let ca = accepted.await.unwrap();
        let session = PeeringSession::new(cb, b.id()).unwrap();
        let serving = tokio::spawn(service.clone().serve(ca));
        let client = tokio::spawn(session.clone().serve(Arc::new(Client)));
        assert!(
            session
                .sample_work_clock(&"9".repeat(32), &f.link.origin, &"5".repeat(32), &f.pin)
                .await
                .is_err()
        );
        let request = json!({"method":"peer.enroll","correlation_id":"e".repeat(32),"household":f.link.household,
            "sender":f.link.remote_router,"receiver":f.link.local_router,"attending":f.link.local_router,"offer":{"versions":["0.3","0.1"]}});
        let enrolled = session.enroll(request).await.unwrap();
        assert_eq!(
            enrolled["selection"]["version"],
            if mode == "legacy" { "0.1" } else { "0.3" }
        );
        let until = Instant::now() + Duration::from_secs(3);
        while !session.is_mutually_enrolled() {
            assert!(Instant::now() < until);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let relay = if mode == "legacy" {
            None
        } else {
            let link = f.link.clone();
            let changed = store.clone();
            let expected = f.pin.clone();
            Some(std::thread::spawn(move || {
                let mut bytes = [0; 101];
                app.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                app.read_exact(&mut bytes).unwrap();
                assert_eq!(&bytes[..5], &[0, 0, 0, 97, 84]);
                assert_eq!(&bytes[37..], expected.as_bytes());
                if mode == "missing" {
                    app.write_all(&[82]).unwrap();
                    return;
                }
                if mode == "revoke" {
                    changed
                        .lock()
                        .unwrap()
                        .work_router_revoke_link(&link)
                        .unwrap();
                }
                let (_, now) = coglet_runtime::supervisor_clock_sample().unwrap();
                let mut response = vec![84];
                response.extend_from_slice(&bytes[5..]);
                response.extend([0xaa; 32]);
                response.extend([0xbb; 32]);
                response.extend(1000u64.to_be_bytes());
                response.extend((if mode == "stale" { 1 } else { now }).to_be_bytes());
                app.write_all(&response).unwrap();
            }))
        };
        let observed = session
            .sample_work_clock(&"f".repeat(32), &f.link.origin, &"5".repeat(32), &f.pin)
            .await;
        if mode == "valid" {
            let proof = observed.unwrap();
            assert_eq!(proof.sample().logical_us, 1000);
            assert_eq!(proof.binding_sha256(), f.pin);
            assert!(proof.is_current_for(&session));
        } else {
            assert!(observed.is_err(), "{mode}");
        }
        if let Some(relay) = relay {
            relay.join().unwrap();
        }
        session.revoke();
        serving.abort();
        client.abort();
        a.close().await;
        b.close().await;
    }
}
