//! Original-emission lookup over real mutually authenticated encrypted peering.
//! No installed adapter, provider or executor effect is claimed by this test.
use super::*;
use coglet_proto::peering::{
    PEERING_ALPN, PeerClockSample, PeeringBinding, PeeringContext, PeeringHandler, PeeringSession,
    peer_enrolled, peer_failure,
};
use coglet_proto::transport::TransportError;
use std::{future::Future, pin::Pin};

struct Handler {
    source: RuntimeClockSource,
    peer: iroh::EndpointId,
    work: bool,
}
impl PeeringHandler for Handler {
    fn supports_clock(&self) -> bool {
        true
    }
    fn supports_work_clock(&self) -> bool {
        self.work
    }
    fn handle_enroll<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            if ctx.peer != self.peer {
                return peer_failure(
                    request["correlation_id"].as_str().unwrap(),
                    "unauthenticated",
                    false,
                );
            }
            peer_enrolled(request["correlation_id"].as_str().unwrap())
        })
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
    fn handle_work_clock<'a>(
        &'a self,
        binding: PeeringBinding,
        coglet: &'a str,
        request: &'a str,
        pin: &'a str,
    ) -> Pin<
        Box<dyn Future<Output = std::result::Result<PeerClockSample, TransportError>> + Send + 'a>,
    > {
        Box::pin(async move {
            if !binding.is_current() || binding.peer() != self.peer {
                return Err(TransportError("wrong peer".into()));
            }
            let proof = self
                .source
                .observe_work_request_binding(request, pin)
                .map_err(TransportError)?;
            let s = proof.sample();
            if s.coglet() != coglet {
                return Err(TransportError("wrong original runtime".into()));
            }
            Ok(PeerClockSample {
                coglet: s.coglet().into(),
                anchor: s.anchor().into(),
                instance: s.instance().into(),
                logical_us: s.logical_us(),
                continuous_us: s.continuous_us(),
            })
        })
    }
}
async fn endpoint() -> iroh::Endpoint {
    iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
        .alpns(vec![PEERING_ALPN.to_vec()])
        .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
        .unwrap()
        .bind()
        .await
        .unwrap()
}
fn enrollment(session: &PeeringSession, corr: &str, versions: Value) -> Value {
    json!({"method":"peer.enroll","correlation_id":corr,"household":"1".repeat(32),
        "sender":format!("hub:{}",session.local()),"receiver":format!("hub:{}",session.peer()),
        "attending":format!("hub:{}",session.local()),"offer":{"versions":versions}})
}
#[tokio::test]
async fn work_origin_request_bound_encrypted_exchange_refuses_unemitted_expired_and_retired_source()
{
    for (work, origin_us, executor_us) in [
        (false, 378_159_776_647, 105_118_250_710),
        (true, 378_159_776_647, 105_118_250_710),
        (true, 105_118_250_710, 378_159_776_647),
    ] {
        let f = Fixture::new(origin_us, 1_000_000);
        let source = RuntimeClockSource::bind(f.service.clone()).unwrap();
        let mut setup = f.setup.clone();
        setup["manifest"]["id"] = f.action["args"]["executor"].clone();
        setup["manifest"]["subscriptions"] = json!(["intent.assign"]);
        let router_id = format!("surface:{}", "c".repeat(64));
        setup["initial_files"]["/code/fast-loop/work.json"] = json!(hex::encode(serde_json::to_vec(&json!({
            "owner":f.action["args"]["owner"],"executor":f.action["args"]["executor"],"router_source":router_id
        })).unwrap()));
        let mut local = RuntimeService::open_with_catalog(
            &f.dir.path().join("executor"),
            &setup,
            128,
            f.catalog.clone(),
        )
        .unwrap();
        let local_clock = Arc::new(AtomicU64::new(100));
        let read = local_clock.clone();
        local.test_clock_sample = Some(Arc::new(move || {
            Ok(("executor-work-boot".into(), read.load(Ordering::SeqCst)))
        }));
        local.state.runtime.time = executor_us;
        local.supervised_now().unwrap();
        let local = Arc::new(Mutex::new(local));
        let local_source = RuntimeClockSource::bind(local.clone()).unwrap();
        let a = endpoint().await;
        let b = endpoint().await;
        let listen = b.clone();
        let accepted = tokio::spawn(async move { listen.accept().await.unwrap().await.unwrap() });
        let ca = a
            .connect(
                iroh::EndpointAddr::new(b.id()).with_ip_addr(b.bound_sockets()[0]),
                PEERING_ALPN,
            )
            .await
            .unwrap();
        let cb = accepted.await.unwrap();
        let sa = PeeringSession::new(ca, a.id()).unwrap();
        let sb = PeeringSession::new(cb, b.id()).unwrap();
        let serve_a = tokio::spawn(sa.clone().serve(Arc::new(Handler {
            source: local_source.clone(),
            peer: b.id(),
            work,
        })));
        let serve_b = tokio::spawn(sb.clone().serve(Arc::new(Handler {
            source: source.clone(),
            peer: a.id(),
            work,
        })));
        let pin = RuntimeService::work_request_binding_pin(&f.action).unwrap();
        let request = f.action["args"]["request"].as_str().unwrap();
        let coglet = f.action["coglet"].as_str().unwrap();
        assert!(
            sa.sample_work_clock(&"3".repeat(32), coglet, request, &pin)
                .await
                .is_err()
        );
        let expected = if work { "0.3" } else { "0.2" };
        assert_eq!(
            sa.enroll(enrollment(
                &sa,
                &"4".repeat(32),
                json!(["0.3", "0.2", "0.1"])
            ))
            .await
            .unwrap()["selection"]["version"],
            expected
        );
        assert!(!sa.work_clock_negotiated());
        assert!(
            sa.sample_work_clock(&"5".repeat(32), coglet, request, &pin)
                .await
                .is_err()
        );
        assert_eq!(
            sb.enroll(enrollment(
                &sb,
                &"6".repeat(32),
                json!(["0.3", "0.2", "0.1"])
            ))
            .await
            .unwrap()["selection"]["version"],
            expected
        );
        assert!(
            sa.sample_work_clock(&"7".repeat(32), coglet, request, &pin)
                .await
                .is_err()
        );
        f.emit();
        let original = std::fs::read(f.dir.path().join("wal")).unwrap();
        if work {
            let observed = sa
                .sample_work_clock(&"8".repeat(32), coglet, request, &pin)
                .await
                .unwrap();
            assert!(observed.is_current_for(&sa));
            assert!(!observed.is_current_for(&sb));
            assert_eq!(observed.request(), request);
            assert_eq!(observed.binding_sha256(), pin);
            assert_eq!(observed.sample().logical_us, origin_us);
            assert_eq!(observed.sample().anchor, source.observe().unwrap().anchor());
            let evidence = local_source
                .calibrate_work_request(&sa, &"b".repeat(32), &f.action)
                .await
                .unwrap();
            assert_eq!(evidence.request_body(), &f.action["args"]);
            assert_eq!(
                evidence.correlation(),
                f.action["correlation_id"].as_str().unwrap()
            );
            assert_eq!(evidence.deadline().local_deadline, executor_us + 1_000_000);
            assert_ne!(
                evidence.deadline().local_deadline,
                f.action["args"]["deadline"].as_u64().unwrap()
            );
            assert_eq!(
                evidence.origin_instance(),
                source.observe().unwrap().instance()
            );
            evidence.check_current(&local.lock().unwrap()).unwrap();
            let event = json!({"source":router_id,"kind":"intent.assign","seq":1,
                "logical_time":executor_us,"correlation_id":evidence.correlation(),"payload":evidence.request_body()});
            let mut router = crate::surface::work_test_session(
                &router_id,
                setup["manifest"]["id"].as_str().unwrap(),
                include_bytes!("../../../spec/catalogs/intent.catalog.v1.json"),
                "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
                &[("intent.assign", "event")],
            );
            crate::surface::work_test_session_at(&mut router, executor_us);
            crate::surface::work_test_session_expiry(
                &mut router,
                setup["manifest"]["id"].as_str().unwrap(),
                executor_us + 30_000_000,
            );
            {
                let mut runtime = local.lock().unwrap();
                runtime.record_surface_epoch(&router_id, 1).unwrap();
                let before = std::fs::read(f.dir.path().join("executor")).unwrap();
                let mut wrong = event.clone();
                wrong["correlation_id"] = json!("c".repeat(32));
                assert!(
                    runtime
                        .admit_calibrated_work(&router, &wrong, evidence.clone())
                        .is_err()
                );
                assert_eq!(
                    std::fs::read(f.dir.path().join("executor")).unwrap(),
                    before
                );
                runtime
                    .admit_calibrated_work(&router, &event, evidence.clone())
                    .unwrap();
                runtime.check_calibrated_work(request).unwrap();
                assert_eq!(
                    serde_json::to_value(&runtime.state.work_admissions[request]).unwrap()["event"],
                    event
                );
                assert_eq!(
                    runtime
                        .state
                        .staged_boundary
                        .as_ref()
                        .unwrap()
                        .changes
                        .len(),
                    1
                );
                assert!(
                    !runtime
                        .state
                        .runtime
                        .files
                        .files()
                        .contains_key(coglet_types::work_clock::CLOCK_PATH)
                );
                assert!(
                    runtime
                        .state
                        .staged_boundary
                        .as_ref()
                        .unwrap()
                        .runtime
                        .files
                        .files()
                        .contains_key(coglet_types::work_clock::CLOCK_PATH)
                );
                let admitted = std::fs::read(f.dir.path().join("executor")).unwrap();
                assert!(
                    runtime
                        .admit_calibrated_work(&router, &event, evidence.clone())
                        .is_err()
                );
                assert_eq!(
                    std::fs::read(f.dir.path().join("executor")).unwrap(),
                    admitted
                );
            }
            let executor_wal = std::fs::read(f.dir.path().join("executor")).unwrap();
            local_clock.store(1_000_099, Ordering::SeqCst);
            evidence.check_current(&local.lock().unwrap()).unwrap();
            local_clock.store(1_000_100, Ordering::SeqCst);
            assert!(evidence.check_current(&local.lock().unwrap()).is_err());
            assert_eq!(
                std::fs::read(f.dir.path().join("executor")).unwrap(),
                executor_wal
            );
            assert!(
                sa.sample_work_clock(&"9".repeat(32), coglet, request, &"f".repeat(64))
                    .await
                    .is_err()
            );
            f.clock.store(1_000_100, Ordering::SeqCst);
            assert!(
                sa.sample_work_clock(&"a".repeat(32), coglet, request, &pin)
                    .await
                    .is_err()
            );
            assert_eq!(std::fs::read(f.dir.path().join("wal")).unwrap(), original);
            sb.revoke();
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while observed.is_current_for(&sa) {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        } else {
            assert!(!sa.work_clock_negotiated());
            assert!(
                sa.sample_work_clock(&"8".repeat(32), coglet, request, &pin)
                    .await
                    .is_err()
            );
        }
        serve_a.abort();
        serve_b.abort();
        let _ = serve_a.await;
        let _ = serve_b.await;
        drop(local_source);
        drop(local);
        if work {
            let reopened = RuntimeService::open_with_catalog(
                &f.dir.path().join("executor"),
                &setup,
                128,
                f.catalog.clone(),
            )
            .unwrap();
            assert!(reopened.state.work_admissions.contains_key(request));
            assert!(reopened.check_calibrated_work(request).is_err());
            assert!(reopened.work_execution.is_none());
        }
        a.close().await;
        b.close().await;
    }
}
