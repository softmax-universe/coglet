//! Real responder streams + actual queued durable registration output. Synthetic
//! enrollment/policy; not installed private/provider qualification.
use super::*;
use crate::authority::Authority;
use std::sync::Condvar;

struct Queued {
    worker: Option<tokio::task::JoinHandle<Arc<crate::authority::publication::DurablePublication>>>,
    entered: Arc<tokio::sync::Notify>,
    release: Arc<(Mutex<bool>, Condvar)>,
}
impl Drop for Queued {
    fn drop(&mut self) {
        // Force queued-output destruction BEFORE allowing the outer responder's
        // actual StreamGuard to reset. No timer is used to select this cut.
        drop(self.worker.take());
        self.entered.notify_one();
        let (lock, wake) = &*self.release;
        let mut go = lock.lock().unwrap();
        while !*go {
            go = wake.wait(go).unwrap();
        }
    }
}
struct Release(Arc<(Mutex<bool>, Condvar)>);
impl Drop for Release {
    fn drop(&mut self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }
}
struct Handler {
    authority: Authority,
    ready: Arc<tokio::sync::Notify>,
    entered: Arc<tokio::sync::Notify>,
    release: Arc<(Mutex<bool>, Condvar)>,
}
impl PeeringHandler for Handler {
    fn handle_enroll<'a>(
        &'a self,
        _: PeeringContext,
        _: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        panic!("synthetic selected enrollment only")
    }
    fn handle_route<'a>(
        &'a self,
        _: PeeringContext,
        _: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        panic!("no fallback")
    }
    fn handle_route_reply<'a>(
        &'a self,
        _: PeeringContext,
        _: Value,
    ) -> Pin<Box<dyn Future<Output = PeeringRouteReply> + Send + 'a>> {
        Box::pin(async move {
            let authority = self.authority.clone();
            let worker = tokio::task::spawn_blocking(move || {
                authority
                    .register_publication_pending_transport(
                        &"ab".repeat(32),
                        &"cd".repeat(32),
                        |_| Ok(()),
                    )
                    .unwrap()
            });
            while !worker.is_finished() {
                tokio::task::yield_now().await;
            }
            let _queued = Queued {
                worker: Some(worker),
                entered: self.entered.clone(),
                release: self.release.clone(),
            };
            self.ready.notify_one();
            std::future::pending().await
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn queued_registration_output_cannot_retire_before_outer_stream_reset() {
    let root = std::env::temp_dir().join(format!(
        "queued-registration-{}",
        hex::encode(iroh::SecretKey::generate().to_bytes())
    ));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("authority.db");
    let authority = Authority::open(&path).unwrap();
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
    let session = PeeringSession::new(server.clone(), b.id()).unwrap();
    session.inbound_enrolled.store(true, Ordering::SeqCst);
    session.outbound_enrolled.store(true, Ordering::SeqCst);
    let ready = Arc::new(tokio::sync::Notify::new());
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let unblock = Release(release.clone());
    let handler = Arc::new(Handler {
        authority,
        ready: ready.clone(),
        entered: entered.clone(),
        release,
    });
    let (mut send, mut recv) = client.open_bi().await.unwrap();
    let request = json!({"method":"peer.route","correlation_id":"d1".repeat(16),"household":"22".repeat(16),
        "sender":format!("hub:{}",a.id()),"receiver":format!("hub:{}",b.id()),"origin":format!("coglet:{}","11".repeat(32)),
        "target":format!("coglet:{}","22".repeat(32)),"actor":"33".repeat(32),"capability":"home.query","deadline":5000,"payload":{"query":"synthetic"}});
    write_frame(&mut send, &request).await.unwrap();
    send.finish().unwrap();
    let (send, receive) = server.accept_bi().await.unwrap();
    let reset = Arc::new(AtomicBool::new(false));
    let mut streams = StreamGuard::new(send, receive);
    streams.reset_observer = Some(reset.clone());
    let responder = tokio::spawn(async move { session.respond(streams, handler).await });
    timeout(Duration::from_secs(5), ready.notified())
        .await
        .unwrap();
    responder.abort();
    timeout(Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    assert!(
        !reset.load(Ordering::SeqCst),
        "destructor barrier precedes actual local reset"
    );
    let db = rusqlite::Connection::open(&path).unwrap();
    // Repeated independent writers give any queued last-drop retirement worker
    // a chance to run while reset is held back by the deterministic barrier.
    let until = Instant::now() + Duration::from_millis(100);
    while Instant::now() < until {
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM proto_publications WHERE active=1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        assert!(
            matches!(db.execute("INSERT INTO proto_peers VALUES(?1)",["ee".repeat(32)]), Err(rusqlite::Error::SqliteFailure(_, Some(ref message))) if message == "live publication requires drain"),
            "mutation must be denied by the active-publication interlock before reset"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    drop(unblock);
    let _ = responder.await;
    assert!(reset.load(Ordering::SeqCst));
    match timeout(Duration::from_secs(5), recv.read_to_end(4096))
        .await
        .unwrap()
    {
        Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) => {
            assert_eq!(code, 1u32.into())
        }
        other => panic!("no pre-first-write disclosure: {other:?}"),
    }
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM proto_publications WHERE active=1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1,
        "unacknowledged attachment remains conservative"
    );
    client.close(0u32.into(), b"done");
    server.close(0u32.into(), b"done");
    a.close().await;
    b.close().await;
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}
