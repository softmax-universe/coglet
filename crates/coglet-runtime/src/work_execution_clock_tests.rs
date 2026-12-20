//! Fault-clock negatives complement the real WAMR/Service integration in hub.
//! These use MockEngine emissions and per-instance native-clock injection.
use super::*;
use crate::WorkExecutionEvidence;

#[path = "work_admission_tests.rs"]
mod admission_tests;

struct Pair {
    f: Fixture,
    setup: Value,
    runtime: Arc<Mutex<RuntimeService>>,
    clock: Arc<AtomicU64>,
    source: RuntimeClockSource,
    session: PeeringSession,
    remote: PeeringSession,
    a: iroh::Endpoint,
    b: iroh::Endpoint,
    tasks: Vec<tokio::task::JoinHandle<std::result::Result<(), TransportError>>>,
}
impl Pair {
    async fn new(origin: u64, executor: u64, hook_time: Option<u64>) -> Self {
        Self::with_native_code(origin, executor, hook_time, None).await
    }
    async fn with_native_code(
        origin: u64,
        executor: u64,
        hook_time: Option<u64>,
        code: Option<Vec<u8>>,
    ) -> Self {
        #[cfg(not(feature = "native-engine"))]
        let _ = &code;
        let f = Fixture::new(origin, 1_000_000);
        let mut setup = f.setup.clone();
        setup["manifest"]["id"] = f.action["args"]["executor"].clone();
        setup["manifest"]["subscriptions"] = json!(["intent.assign"]);
        setup["initial_files"]["/code/fast-loop/work.json"] = json!(hex::encode(
            serde_json::to_vec(&json!({
            "owner":f.action["args"]["owner"],"executor":f.action["args"]["executor"],
            "router_source":format!("surface:{}", "d".repeat(64))}))
            .unwrap()
        ));
        #[cfg(feature = "native-engine")]
        if let Some(code) = code {
            let encoded = &setup["initial_files"]["/code/build/provenance.cbor"];
            let raw = hex::decode(encoded.as_str().unwrap()).unwrap();
            let mut provenance = crate::profile_codec::decode_build_record(&raw).unwrap();
            provenance["rewritten_sha256"] = json!(digest(&code));
            setup["initial_files"]["/code/build/provenance.cbor"] =
                json!(hex::encode(cbor(&provenance).unwrap()));
            setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(code));
            setup["manifest"]["required_capabilities"] = json!(["intent.complete"]);
            setup["manifest"]["budgets"] = json!({"compute_mode":"wamr-aot","compute":100_000_000,
                "host_bytes":8_000_000,"memory_pages":1024,"wall_time_us":5_000_000,"max_events":16});
            setup["manifest"]["budgets"]["compute_mode"] = json!(coglet_engine_wamr::COMPUTE_MODE);
            setup["initial_files"]["/code/fast-loop/work.json"] = json!(hex::encode(
                serde_json::to_vec(&json!({
                "owner":f.action["args"]["owner"],"executor":f.action["args"]["executor"],
                "router_source":format!("surface:{}", "d".repeat(64)),
                "catalog_sha256":"7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
                "llm_sender":format!("hub:{}", "e".repeat(64)),"route":"unsupported"}))
                .unwrap()
            ));
        }
        let mut runtime = RuntimeService::open_with_catalog(
            &f.dir.path().join("executor"),
            &setup,
            128,
            f.catalog.clone(),
        )
        .unwrap();
        let clock = Arc::new(AtomicU64::new(100));
        let read = clock.clone();
        runtime.test_clock_sample = Some(Arc::new(move || {
            Ok(("executor-work-boot".into(), read.load(Ordering::SeqCst)))
        }));
        runtime.state.runtime.time = executor;
        runtime.supervised_now().unwrap();
        let runtime = Arc::new(Mutex::new(runtime));
        let source = RuntimeClockSource::bind(runtime.clone()).unwrap();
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
        let session = PeeringSession::new(ca, a.id()).unwrap();
        let remote = PeeringSession::new(cb, b.id()).unwrap();
        let read = clock.clone();
        let sample_hook = hook_time.map(|time| {
            Arc::new(move || read.store(time, Ordering::SeqCst)) as Arc<dyn Fn() + Send + Sync>
        });
        let tasks = vec![
            tokio::spawn(session.clone().serve(Arc::new(Handler {
                source: source.clone(),
                peer: b.id(),
                work: true,
                sample_hook: None,
            }))),
            tokio::spawn(remote.clone().serve(Arc::new(Handler {
                source: RuntimeClockSource::bind(f.service.clone()).unwrap(),
                peer: a.id(),
                work: true,
                sample_hook,
            }))),
        ];
        Self {
            f,
            setup,
            runtime,
            clock,
            source,
            session,
            remote,
            a,
            b,
            tasks,
        }
    }
    async fn enroll(&self) {
        for (session, corr) in [(&self.session, "6"), (&self.remote, "7")] {
            let reply = session
                .enroll(enrollment(session, &corr.repeat(32), json!(["0.3"])))
                .await
                .unwrap();
            assert_eq!(reply["selection"]["version"], "0.3");
        }
    }
    async fn calibrate(&self, corr: &str) -> crate::Result<WorkExecutionEvidence> {
        self.source
            .calibrate_work_request(&self.session, &corr.repeat(32), &self.f.action)
            .await
    }
    async fn second_connection(&mut self) -> PeeringSession {
        let listen = self.b.clone();
        let accepted = tokio::spawn(async move { listen.accept().await.unwrap().await.unwrap() });
        let ca = self
            .a
            .connect(
                iroh::EndpointAddr::new(self.b.id()).with_ip_addr(self.b.bound_sockets()[0]),
                PEERING_ALPN,
            )
            .await
            .unwrap();
        let cb = accepted.await.unwrap();
        let session = PeeringSession::new(ca, self.a.id()).unwrap();
        let remote = PeeringSession::new(cb, self.b.id()).unwrap();
        self.tasks
            .push(tokio::spawn(session.clone().serve(Arc::new(Handler {
                source: self.source.clone(),
                peer: self.b.id(),
                work: true,
                sample_hook: None,
            }))));
        self.tasks
            .push(tokio::spawn(remote.clone().serve(Arc::new(Handler {
                source: RuntimeClockSource::bind(self.f.service.clone()).unwrap(),
                peer: self.a.id(),
                work: true,
                sample_hook: None,
            }))));
        for (s, corr) in [(&session, "4"), (&remote, "5")] {
            assert_eq!(
                s.enroll(enrollment(s, &corr.repeat(32), json!(["0.3"])))
                    .await
                    .unwrap()["selection"]["version"],
                "0.3"
            );
        }
        session
    }
    async fn close(self) {
        self.session.revoke();
        self.remote.revoke();
        for t in self.tasks {
            t.abort();
            let _ = t.await;
        }
        self.a.close().await;
        self.b.close().await;
    }
}

#[tokio::test]
async fn work_calibration_both_signs_preserve_tuple_mapping_and_expiry() {
    for (origin, executor) in [
        (378_159_776_647, 105_118_250_710),
        (105_118_250_710, 378_159_776_647),
    ] {
        let mut p = Pair::new(origin, executor, None).await;
        assert!(p.calibrate("8").await.is_err()); // not mutually enrolled
        p.enroll().await;
        assert!(p.calibrate("9").await.is_err()); // not emitted
        p.f.emit();
        let origin_wal = std::fs::read(p.f.dir.path().join("wal")).unwrap();
        let executor_wal = std::fs::read(p.f.dir.path().join("executor")).unwrap();
        let evidence = p.calibrate("a").await.unwrap();
        let second = p.second_connection().await;
        assert_eq!(second.local(), p.session.local());
        assert_eq!(second.peer(), p.session.peer());
        assert!(second.work_clock_negotiated());
        assert!(!evidence.is_current_for(&second));
        assert!(
            evidence
                .check_current(
                    &p.runtime.lock().unwrap(),
                    &second,
                    Some(&evidence.deadline().mapping)
                )
                .is_err()
        );
        // Refusing another connection must not consume the original evidence.
        assert_eq!(evidence.request_body(), &p.f.action["args"]);
        assert_eq!(evidence.correlation(), p.f.action["correlation_id"]);
        assert_eq!(evidence.origin(), p.f.action["coglet"]);
        assert_eq!(evidence.deadline().local_deadline, executor + 1_000_000);
        assert_ne!(evidence.deadline().local_deadline, origin + 1_000_000);
        let mapping = &evidence.deadline().mapping;
        let check =
            || evidence.check_current(&p.runtime.lock().unwrap(), &p.session, Some(mapping));
        check().unwrap();
        assert!(
            evidence
                .check_current(&p.runtime.lock().unwrap(), &p.remote, Some(mapping))
                .is_err()
        );
        assert!(
            evidence
                .check_current(&p.runtime.lock().unwrap(), &p.session, None)
                .is_err()
        );
        for key in [
            "origin_router",
            "executor_router",
            "origin",
            "owner",
            "executor",
            "origin_anchor",
            "executor_anchor",
            "peer_epoch",
            "work_epoch",
            "origin_sample",
            "executor_before",
            "executor_after",
            "valid_until",
        ] {
            let mut changed = serde_json::to_value(mapping).unwrap();
            changed[key] = if changed[key].is_string() {
                json!("f".repeat(if key == "peer_epoch" { 32 } else { 64 }))
            } else {
                json!(changed[key].as_u64().unwrap() + 1)
            };
            let changed = serde_json::from_value(changed).unwrap();
            assert!(
                evidence
                    .check_current(&p.runtime.lock().unwrap(), &p.session, Some(&changed))
                    .is_err(),
                "{key}"
            );
        }
        // Immutable binding includes original correlation and every tuple/body field.
        for key in [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline", "kind", "text",
        ] {
            let mut changed = p.f.action.clone();
            changed["args"][key] = if changed["args"][key].is_u64() {
                json!(changed["args"][key].as_u64().unwrap() + 1)
            } else {
                json!("6".repeat(32))
            };
            assert!(
                p.source
                    .calibrate_work_request(&p.session, &"b".repeat(32), &changed)
                    .await
                    .is_err(),
                "{key}"
            );
        }
        let mut changed = p.f.action.clone();
        changed["correlation_id"] = json!("c".repeat(32));
        let error = p
            .source
            .calibrate_work_request(&p.session, &"c".repeat(32), &changed)
            .await
            .err()
            .expect("changed correlation must refuse");
        assert_eq!(error, "Work calibration peer observation unavailable");
        assert!(!error.contains(changed["correlation_id"].as_str().unwrap()));
        // Outer Surface deadline is explicitly NOT part of the original tuple.
        changed = p.f.action.clone();
        changed["deadline"] = json!(17);
        let translated = p
            .source
            .calibrate_work_request(&p.session, &"d".repeat(32), &changed)
            .await
            .unwrap();
        assert_eq!(translated.request_body(), evidence.request_body());
        assert_eq!(translated.correlation(), evidence.correlation());
        p.clock.store(1_000_099, Ordering::SeqCst);
        check().unwrap();
        p.clock.store(1_000_100, Ordering::SeqCst);
        assert!(check().is_err()); // exact exclusive local expiry; origin has not advanced
        assert!(
            translated
                .check_current(
                    &p.runtime.lock().unwrap(),
                    &p.session,
                    Some(&translated.deadline().mapping)
                )
                .is_err()
        );
        p.clock.store(100, Ordering::SeqCst);
        assert!(check().is_err()); // rollback cannot revive it, even via a new source
        assert!(RuntimeClockSource::bind(p.runtime.clone()).is_err());
        assert_eq!(
            std::fs::read(p.f.dir.path().join("wal")).unwrap(),
            origin_wal
        );
        assert_eq!(
            std::fs::read(p.f.dir.path().join("executor")).unwrap(),
            executor_wal
        );
        p.close().await;
    }
}

#[tokio::test]
async fn work_calibration_refuses_late_exchange_rollback_overflow_and_reopened_receiver() {
    for (executor, hook) in [
        (105_118_250_710, Some(1_000_100)),
        (378_159_776_647, Some(99)),
        (u64::MAX - 10_000_000, None),
    ] {
        let p = Pair::new(100_000_000, executor, hook).await;
        p.enroll().await;
        p.f.emit();
        let wal = std::fs::read(p.f.dir.path().join("executor")).unwrap();
        assert!(p.calibrate("8").await.is_err(), "{executor} {hook:?}");
        assert_eq!(std::fs::read(p.f.dir.path().join("executor")).unwrap(), wal);
        p.close().await;
    }
    let mut p = Pair::new(100_000_000, 300_000_000, None).await;
    p.enroll().await;
    p.f.emit();
    let evidence = p.calibrate("8").await.unwrap();
    let source = RuntimeClockSource::bind(p.f.service.clone()).unwrap();
    // Drop every source of the actual receiver before SAME-WAL reopen.
    p.source = source;
    let other = p.f.service.clone();
    let old = std::mem::replace(&mut p.runtime, other);
    // The serving local test handler retains its source, so stop and JOIN it.
    let local_task = p.tasks.remove(0);
    local_task.abort();
    let _ = local_task.await;
    drop(old);
    let mut reopened = RuntimeService::open_with_catalog(
        &p.f.dir.path().join("executor"),
        &p.setup,
        128,
        p.f.catalog.clone(),
    )
    .unwrap();
    reopened.test_clock_sample = Some(Arc::new(|| Ok(("executor-work-boot".into(), 100))));
    let now = reopened.watched_clock_observation().unwrap();
    assert_eq!(now.anchor(), evidence.deadline().mapping.executor_anchor);
    assert_ne!(now.instance(), evidence.executor_instance());
    assert!(
        evidence
            .check_current(&reopened, &p.session, Some(&evidence.deadline().mapping))
            .is_err()
    );
    p.close().await;
}
