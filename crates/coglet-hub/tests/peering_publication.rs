//! Actual installed Service + encrypted PeeringSession; synthetic NONPRIVATE
//! policy/payload. No provider, compiled consumer or private qualification.
use coglet_hub::{
    Error, Store,
    peering::{AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin},
    peering_service::{Link, Service, Settings},
};
use coglet_proto::{
    authority::{Authority, publication::PublicationDrain},
    peering::{
        PEERING_ALPN, PeeringContext, PeeringHandler, PeeringRouteReply, PeeringSession,
        peer_enrolled,
    },
    wire::{read_frame, write_frame},
};
use iroh::{Endpoint, EndpointId, endpoint::presets};
use serde_json::{Value, json};
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

async fn endpoint(blocked: bool) -> Endpoint {
    let config = iroh::endpoint::QuicTransportConfig::builder();
    let config = if blocked {
        config
            .send_window(16)
            .stream_receive_window(16u32.into())
            .build()
    } else {
        config.build()
    };
    Endpoint::builder(presets::Minimal)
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
struct PublicPeer;
impl PeeringHandler for PublicPeer {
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
        panic!("no reverse requests")
    }
}
// Pause AFTER production registration/final materialization and BEFORE the
// unchanged transport takes the result. Never manufacture a publication policy.
struct Handoff {
    service: Service,
    ready: Arc<tokio::sync::Notify>,
    resume: Arc<tokio::sync::Notify>,
}
impl PeeringHandler for Handoff {
    fn handle_enroll<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        self.service.handle_enroll(ctx, request)
    }
    fn handle_route<'a>(
        &'a self,
        _: PeeringContext,
        _: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        panic!("installed guarded reply must not fall back")
    }
    fn handle_route_reply<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = PeeringRouteReply> + Send + 'a>> {
        Box::pin(async move {
            let reply = self.service.handle_route_reply(ctx, request).await;
            self.ready.notify_one();
            self.resume.notified().await;
            reply
        })
    }
}
fn enroll(a: EndpointId, b: EndpointId) -> Value {
    json!({"method":"peer.enroll","correlation_id":"e1".repeat(16),"household":"22".repeat(16),
        "sender":format!("hub:{a}"),"receiver":format!("hub:{b}"),"attending":format!("hub:{a}"),"offer":{"versions":["0.1"]}})
}
fn active(path: &std::path::Path) -> i64 {
    rusqlite::Connection::open(path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM proto_publications WHERE active=1",
            [],
            |r| r.get(0),
        )
        .unwrap()
}
async fn retired(path: &std::path::Path) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while active(path) != 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn installed_service_original_custody_and_first_write_revalidation() {
    // Original policy, not synthetic ReplyPublication. Production setters must
    // refuse while registered; staged denial causes actual reset/retirement.
    // Separately labelled disposable corruption still exercises each-poll checks.
    for cut in [
        "normal",
        "abandon-before-attachment",
        "link",
        "origin",
        "layer",
        "kill",
        "private",
        "drain",
        "receipt",
        "corrupt-link",
        "pending-drain",
        "pending-link",
        // Separate Kernel action ticket domain: conservative database-wide
        // refusal, NOT a claim this public route derives that ticket's grant.
        "kernel-ticket",
        "pending-kernel-ticket",
    ] {
        tokio::time::timeout(Duration::from_secs(15), async {
            let partial = cut.starts_with("pending-");
            let a = endpoint(partial).await;
            let b = endpoint(partial).await;
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("kernel.db");
            let mut store = Store::open(&path).unwrap();
            let household = "22".repeat(16);
            let sender = format!("hub:{}",a.id());
            let receiver = format!("hub:{}",b.id());
            let origin = format!("coglet:{}","11".repeat(32));
            let target = format!("coglet:{}","44".repeat(32));
            let actor = "33".repeat(32);
            let link = PeerLinkPin { household:household.clone(), local_router:receiver.clone(), remote_router:sender.clone(), attending:sender.clone() };
            store.peering_pin_link(&link).unwrap();
            let route = PeerRoutePin { household:household.clone(), sender:sender.clone(), receiver:receiver.clone(), origin:origin.clone(), target:target.clone(), capability:"home.query".into() };
            store.peering_pin_route(&route).unwrap();
            let binding = OriginBinding { sender:sender.clone(), origin:origin.clone(), actor:actor.clone(), ticket:None };
            store.peering_pin_origin_binding(&binding).unwrap();
            for layer in AuthorityLayer::ALL { store.peering_set_layer_grant(layer,"home.query",true).unwrap(); }
            let service = Service::open(root.path(), b.id(), Settings { links:vec![Link { household:household.clone(),local_router:receiver.clone(),remote_router:sender.clone(),attending:sender.clone() }], drive:None }).unwrap();
            let kernel = if cut.ends_with("kernel-ticket") {
                Some(coglet_hub::Kernel::open(root.path(), b.id(), Arc::new(|| Some(1))).unwrap())
            } else { None };
            let ticket = "ab".repeat(16);
            let ready = Arc::new(tokio::sync::Notify::new());
            let resume = Arc::new(tokio::sync::Notify::new());
            let handler = Arc::new(Handoff {service,ready:ready.clone(),resume:resume.clone()});
            let listener = b.clone();
            let accept = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
            let client = a.connect(iroh::EndpointAddr::new(b.id()).with_ip_addr(b.bound_sockets()[0]),PEERING_ALPN).await.unwrap();
            let server = accept.await.unwrap();
            let sa = PeeringSession::new(client.clone(),a.id()).unwrap();
            let sb = PeeringSession::new(server.clone(),b.id()).unwrap();
            let serve_a = tokio::spawn(sa.clone().serve(Arc::new(PublicPeer)));
            let serve_b = tokio::spawn(sb.clone().serve(handler));
            assert_eq!(sa.enroll(enroll(a.id(),b.id())).await.unwrap()["method"],"peer.enrolled");
            let mut reverse = enroll(b.id(),a.id()); reverse["attending"] = json!(sender);
            assert_eq!(sb.enroll(reverse).await.unwrap()["method"],"peer.enrolled");
            let corr = "c1".repeat(16);
            let request = json!({"method":"peer.route","correlation_id":corr,"household":household,"sender":sender,"receiver":receiver,
                "origin":origin,"target":target,"actor":actor,"capability":"home.query","deadline":u64::MAX,"payload":{"query":"synthetic"}});
            let (mut send,mut recv) = client.open_bi().await.unwrap();
            write_frame(&mut send,&request).await.unwrap(); send.finish().unwrap();
            ready.notified().await;
            assert_eq!(active(&path),1,"actual installed registration: {cut}");
            if cut == "abandon-before-attachment" {
                // Service has registered, but the actual responder StreamGuard
                // has not yet received the paired result. Abandoning this caller
                // cannot acknowledge retirement of its separately owned stream.
                serve_b.abort(); let _ = serve_b.await;
                match recv.read_to_end(4096).await {
                    Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) => assert_eq!(code,1u32.into()),
                    other => panic!("abandoned unhanded result: {other:?}"),
                }
                assert_eq!(active(&path), 1, "missing attachment acknowledgment remains fenced even after reset");
                assert!(matches!(store.peering_revoke_link(&household,&receiver,&sender),Err(Error::Unavailable)));
                let authority = Authority::open(&path).unwrap();
                let drain = PublicationDrain::new(&"99".repeat(16),&"88".repeat(32)).unwrap();
                authority.begin_publication_drain(&drain).unwrap();
                assert!(!authority.publication_drain_ready(&drain).unwrap());
                serve_a.abort(); let _=serve_a.await;
                client.close(0u32.into(),b"done"); server.close(0u32.into(),b"done"); a.close().await; b.close().await;
                return;
            }
            if partial {
                resume.notify_one();
                let mut header = [0; 4];
                recv.read_exact(&mut header).await.unwrap();
                assert!(u32::from_be_bytes(header) > 16, "whole frame cannot fit preconnection credit");
                assert_eq!(active(&path), 1, "actual partial write retains registration");
            }
            let mut mutation = || match cut {
                "link" | "pending-link" => store.peering_revoke_link(&household,&receiver,&sender),
                "origin" => store.peering_revoke_origin_binding(&binding),
                "layer" => store.peering_set_layer_grant(AuthorityLayer::ALL[0],"home.query",false),
                "kill" => store.peering_latch_local_kill().map(|_| ()),
                "private" => store.peering_set_private_classification(&route, &coglet_hub::peering::PrivateClassification::MixedOrUnclassifiable),
                _ => unreachable!(),
            };
            let setter = matches!(cut, "link" | "pending-link" | "origin" | "layer" | "kill" | "private");
            match cut {
                "kernel-ticket" | "pending-kernel-ticket" => {
                    let db = rusqlite::Connection::open(&path).unwrap();
                    let before: i64 = db.query_row("SELECT count(*) FROM audit", [], |r| r.get(0)).unwrap();
                    assert!(matches!(kernel.as_ref().unwrap().end_ticket(&receiver, &ticket).await, Err(Error::Unavailable)), "no ticket success before actual transport retirement: {cut}");
                    assert_eq!(db.query_row("SELECT count(*) FROM ended_tickets", [], |r| r.get::<_,i64>(0)).unwrap(), 0);
                    assert_eq!(db.query_row("SELECT count(*) FROM audit", [], |r| r.get::<_,i64>(0)).unwrap(), before);
                    assert_eq!(active(&path), 1, "ticket refusal is not stream retirement");
                    Authority::open(&path).unwrap().begin_publication_drain(&PublicationDrain::new(&"99".repeat(16),&"88".repeat(32)).unwrap()).unwrap();
                },
                "link" | "pending-link" | "origin" | "layer" | "kill" | "private" => {
                    assert!(matches!(mutation(), Err(Error::Unavailable)), "no pre-retirement success: {cut}");
                    assert_eq!(active(&path), 1, "refusal is not transport retirement: {cut}");
                    Authority::open(&path).unwrap().begin_publication_drain(&PublicationDrain::new(&"99".repeat(16),&"88".repeat(32)).unwrap()).unwrap();
                },
                "corrupt-link" => {
                    // Disposable raw corruption, NOT a production setter bypass.
                    // The per-poll authorizer is still an independent defense.
                    let db = rusqlite::Connection::open(&path).unwrap();
                    assert_eq!(db.execute("UPDATE peering_links SET active=0",[]).unwrap(), 1);
                },
                "drain" | "pending-drain" => {
                    Authority::open(&path).unwrap().begin_publication_drain(&PublicationDrain::new(&"99".repeat(16),&"88".repeat(32)).unwrap()).unwrap();
                },
                "receipt" => {
                    // Disposable corruption control; no original custody is edited
                    // in production. Exact digest mismatch must refuse publication.
                    let mut db = rusqlite::Connection::open(&path).unwrap();
                    let tx = db.transaction().unwrap();
                    tx.execute_batch("DROP TRIGGER peering_receipts_no_update").unwrap();
                    assert_eq!(tx.execute("UPDATE peering_receipts SET request_digest=?1",["55".repeat(32)]).unwrap(), 1);
                    tx.commit().unwrap();
                },
                "normal" => {},
                _ => unreachable!(),
            }
            if !partial { resume.notify_one(); }
            if cut == "normal" {
                assert_eq!(read_frame(&mut recv).await.unwrap(),json!({"method":"peer.accepted","correlation_id":corr}));
                assert!(recv.read_to_end(1).await.unwrap().is_empty());
            } else {
                match recv.read_to_end(4096).await {
                    Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) => assert_eq!(code,1u32.into(),"{cut}"),
                    other => panic!("{cut}: forbidden post-invalidation terminal: {other:?}"),
                }
            }
            retired(&path).await;
            if setter { mutation().unwrap_or_else(|e| panic!("retired setter {cut}: {e:?}")); }
            if let Some(kernel) = kernel {
                kernel.end_ticket(&receiver, &ticket).await.unwrap();
                let db = rusqlite::Connection::open(&path).unwrap();
                assert_eq!(db.query_row("SELECT count(*) FROM ended_tickets WHERE actor=?1 AND ticket=?2", rusqlite::params![receiver,ticket], |r| r.get::<_,i64>(0)).unwrap(), 1);
            }
            serve_a.abort(); serve_b.abort(); let _=serve_a.await; let _=serve_b.await;
            client.close(0u32.into(),b"done"); server.close(0u32.into(),b"done"); a.close().await; b.close().await;
        }).await.unwrap_or_else(|_|panic!("timeout at {cut}"));
        eprintln!("installed-publication-cut passed: {cut}");
    }
}
