// Real RuntimeService/WAL sources over mutually enrolled encrypted peering.
// This qualifies observation exchange, NOT installed Work/effect admission.
use coglet_proto::peering::{
    PEERING_ALPN, PeerClockSample, PeeringBinding, PeeringContext, PeeringHandler,
    PeeringSession, peer_enrolled, peer_failure,
};
use serde_json::{Value, json};
use std::{future::Future, pin::Pin, sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}}};

struct ClockHandler {
    source: crate::RuntimeClockSource,
    peer: iroh::EndpointId,
    household: String,
    attending: iroh::EndpointId,
    enabled: bool,
}
impl PeeringHandler for ClockHandler {
    fn supports_clock(&self) -> bool { self.enabled }
    fn handle_enroll<'a>(&'a self, ctx: PeeringContext, request: Value) -> Pin<Box<dyn Future<Output=Value> + Send + 'a>> {
        Box::pin(async move {
            let corr = request["correlation_id"].as_str().unwrap();
            if ctx.peer != self.peer || request["household"] != self.household || request["attending"] != format!("hub:{}",self.attending) {
                return peer_failure(corr,"unauthenticated",false);
            }
            peer_enrolled(corr)
        })
    }
    fn handle_route<'a>(&'a self, _ctx: PeeringContext, request: Value) -> Pin<Box<dyn Future<Output=Value> + Send + 'a>> {
        Box::pin(async move { peer_failure(request["correlation_id"].as_str().unwrap(),"permission_denied",false) })
    }
    fn handle_clock<'a>(&'a self, binding: PeeringBinding, coglet: &'a str) -> Pin<Box<dyn Future<Output=Result<PeerClockSample,coglet_proto::transport::TransportError>> + Send + 'a>> {
        Box::pin(async move {
            // Trusted-local fixture owner binds THIS source and exact peer. A
            // real router must also join its current route/delegation policy.
            if !binding.is_current() || binding.peer() != self.peer {
                return Err(coglet_proto::transport::TransportError("wrong peer".into()));
            }
            let sample = self.source.observe().map_err(coglet_proto::transport::TransportError)?;
            if sample.coglet() != coglet { return Err(coglet_proto::transport::TransportError("wrong runtime".into())); }
            Ok(PeerClockSample { coglet:sample.coglet().into(), anchor:sample.anchor().into(), instance:sample.instance().into(),
                logical_us:sample.logical_us(), continuous_us:sample.continuous_us() })
        })
    }
}
fn enroll(sender: &PeeringSession, household: &str, attending: iroh::EndpointId, corr: &str, versions: Value) -> Value {
    json!({"method":"peer.enroll","correlation_id":corr,"household":household,
        "sender":format!("hub:{}",sender.local()),"receiver":format!("hub:{}",sender.peer()),
        "attending":format!("hub:{attending}"),"offer":{"versions":versions}})
}
async fn endpoint() -> iroh::Endpoint {
    iroh::Endpoint::builder(iroh::endpoint::presets::Minimal).alpns(vec![PEERING_ALPN.to_vec()])
        .bind_addr(std::net::SocketAddr::from(([127,0,0,1],0))).unwrap().bind().await.unwrap()
}

#[tokio::test]
async fn actual_runtime_clock_exchange_unequal_epochs_both_signs_and_source_refusal() {
    for (label, origin_us, executor_us) in [("positive",378_159_776_747,105_118_250_710),("negative",105_118_250_710,378_159_776_747)] {
        let (dir, mut setup) = super::fixture(&format!("peering-{label}"));
        // Isolated WALs retain genuinely distinct original runtime epochs.
        setup["initial_actions"] = json!([]);
        setup["initial_effect_ids"]["actions"] = json!([]);
        let mut local = super::RuntimeService::open(&dir.join("executor"),&setup,128).unwrap();
        local.state.runtime.time = executor_us;
        local.supervised_at("executor-boot".into(),100).unwrap();
        local.test_clock_sample = Some(Arc::new(|| Ok(("executor-boot".into(),200))));
        let local = Arc::new(Mutex::new(local));
        let local_source = crate::RuntimeClockSource::bind(local.clone()).unwrap();
        setup["manifest"]["id"] = json!(format!("coglet:{}","c".repeat(64)));
        let mut origin = super::RuntimeService::open(&dir.join("origin"),&setup,128).unwrap();
        origin.state.runtime.time = origin_us;
        origin.supervised_at("origin-boot".into(),100).unwrap();
        let clock = Arc::new(AtomicU64::new(200));
        let read = clock.clone();
        origin.test_clock_sample = Some(Arc::new(move || Ok(("origin-boot".into(),read.load(Ordering::SeqCst)))));
        let origin = Arc::new(Mutex::new(origin));
        let origin_source = crate::RuntimeClockSource::bind(origin.clone()).unwrap();
        let expected = origin_source.observe().unwrap();
        let original_wal = std::fs::read(dir.join("origin")).unwrap();
        let executor_wal = std::fs::read(dir.join("executor")).unwrap();
        let a = endpoint().await;
        let b = endpoint().await;
        let listen = b.clone();
        let accepted = tokio::spawn(async move { listen.accept().await.unwrap().await.unwrap() });
        let address = iroh::EndpointAddr::new(b.id()).with_ip_addr(b.bound_sockets()[0]);
        let connection_a = a.connect(address,PEERING_ALPN).await.unwrap();
        let connection_b = accepted.await.unwrap();
        let sa = PeeringSession::new(connection_a.clone(),a.id()).unwrap();
        let sb = PeeringSession::new(connection_b,b.id()).unwrap();
        let household = "1".repeat(32);
        let serve_a = tokio::spawn(sa.clone().serve(Arc::new(ClockHandler {source:local_source.clone(),peer:b.id(),household:household.clone(),attending:a.id(),enabled:true})));
        let serve_b = tokio::spawn(sb.clone().serve(Arc::new(ClockHandler {source:origin_source.clone(),peer:a.id(),household:household.clone(),attending:a.id(),enabled:true})));
        assert!(sa.sample_runtime_clock(&"2".repeat(32),expected.coglet()).await.is_err());
        let ab = enroll(&sa,&household,a.id(),&"3".repeat(32),json!(["0.2","0.1"]));
        assert_eq!(sa.enroll(ab.clone()).await.unwrap()["selection"]["version"],"0.2");
        assert!(!sa.clock_negotiated());
        // Raw 0.2 request on one-sided enrollment must not expose metadata.
        let raw = json!({"method":"peer.clock","correlation_id":"4".repeat(32),"sender":format!("hub:{}",a.id()),"receiver":format!("hub:{}",b.id()),"coglet":expected.coglet()});
        let (mut send, mut recv) = connection_a.open_bi().await.unwrap();
        coglet_proto::wire::write_frame(&mut send,&raw).await.unwrap(); send.finish().unwrap();
        let refused = coglet_proto::wire::read_frame(&mut recv).await.unwrap();
        assert_eq!(refused["method"],"peer.failure");
        assert_eq!(sb.enroll(enroll(&sb,&household,a.id(),&"5".repeat(32),json!(["0.2","0.1"]))).await.unwrap()["selection"]["version"],"0.2");
        assert!(sa.clock_negotiated() && sb.clock_negotiated());
        assert_eq!(sa.enroll(ab).await.unwrap()["selection"]["version"],"0.2");
        let before = local_source.observe().unwrap();
        let evidence = sa.sample_runtime_clock(&"6".repeat(32),expected.coglet()).await.unwrap();
        let after = local_source.observe().unwrap();
        assert!(evidence.is_current_for(&sa));
        assert!(!evidence.is_current_for(&sb));
        assert_eq!(evidence.sample().anchor,expected.anchor());
        assert_eq!(evidence.sample().instance,expected.instance());
        assert_eq!(evidence.sample().logical_us,origin_us+100);
        assert_eq!(before.logical_us(),executor_us+100);
        assert_eq!(before,after);
        assert_ne!(evidence.sample().logical_us,before.logical_us());
        // Native observations form the actual bracket; projection never rebases
        // either runtime and keeps the immutable origin deadline independent.
        let mapping = coglet_types::work_clock::ClockMapping {
            origin_router:format!("hub:{}",b.id()), executor_router:format!("hub:{}",a.id()),
            origin:expected.coglet().into(),owner:expected.coglet().into(),executor:before.coglet().into(),
            origin_anchor:expected.anchor().into(),executor_anchor:before.anchor().into(),peer_epoch:"6".repeat(32),work_epoch:1,
            origin_sample:evidence.sample().logical_us,executor_before:before.logical_us(),executor_after:after.logical_us(),valid_until:before.logical_us()+30_000_000,
        };
        let original_deadline = origin_us + 1_000_100;
        let deadline = mapping.deadline(original_deadline,after.logical_us()).unwrap();
        assert_eq!(deadline.local_deadline,executor_us+1_000_100);
        assert!(deadline.current(Some(&mapping),original_deadline,deadline.local_deadline-1));
        assert!(!deadline.current(Some(&mapping),original_deadline,deadline.local_deadline));
        assert!(sa.sample_runtime_clock(&"7".repeat(32),before.coglet()).await.is_err());
        // Downgrade/new meaning on the same connection is refused, not adopted.
        assert!(sa.enroll(enroll(&sa,&household,a.id(),&"8".repeat(32),json!(["0.1"]))).await.is_err());
        assert!(sa.clock_negotiated());
        clock.store(150,Ordering::SeqCst); // rollback above durable time
        assert!(sa.sample_runtime_clock(&"9".repeat(32),expected.coglet()).await.is_err());
        clock.store(400,Ordering::SeqCst);
        assert!(sa.sample_runtime_clock(&"a".repeat(32),expected.coglet()).await.is_err());
        assert_eq!(std::fs::read(dir.join("origin")).unwrap(),original_wal);
        assert_eq!(std::fs::read(dir.join("executor")).unwrap(),executor_wal);
        sb.revoke();
        tokio::time::timeout(std::time::Duration::from_secs(5),connection_a.closed()).await.unwrap();
        assert!(!evidence.is_current_for(&sa));
        serve_a.abort(); serve_b.abort(); let _=serve_a.await; let _=serve_b.await;
        a.close().await; b.close().await;
        drop(evidence);drop(origin_source);drop(local_source);drop(origin);drop(local);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
