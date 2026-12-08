//! Unit enforcement tests. These do not qualify installed provider/adapter I/O.
use super::*;
use coglet_types::work_clock::ClockMapping;

fn setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone()
}
fn admission(executor: &Value) -> WorkAdmission {
    let owner = format!("coglet:{}", "e".repeat(64));
    let mapping = ClockMapping {
        origin_router: format!("hub:{}", "a".repeat(64)),
        executor_router: format!("hub:{}", "b".repeat(64)),
        origin: owner.clone(),
        owner: owner.clone(),
        executor: executor.as_str().unwrap().into(),
        origin_anchor: "a".repeat(64),
        executor_anchor: "b".repeat(64),
        peer_epoch: "c".repeat(32),
        work_epoch: 1,
        origin_sample: 900_000_000,
        executor_before: 10_000,
        executor_after: 10_001,
        valid_until: 30_010_000,
    };
    let event = json!({"source":format!("surface:{}", "c".repeat(64)),"kind":"intent.assign","seq":1,
        "logical_time":10_001,"correlation_id":"f".repeat(32),"payload":{
            "request":"d".repeat(32),"owner":owner,"executor":executor,
            "turn":"1".repeat(32),"call":"2".repeat(32),"epoch":1,
            "deadline":901_000_000,"kind":"ask","text":"unit fixture"}});
    let action = json!({"capability":"intent.request","coglet":owner,
        "args":event["payload"],"correlation_id":event["correlation_id"]});
    WorkAdmission {
        binding_sha256: RuntimeService::work_request_binding_pin(&action).unwrap(),
        event,
        origin: owner,
        origin_instance: "1".repeat(64),
        executor_instance: "2".repeat(64),
        source_epoch: 1,
        execution: mapping.deadline(901_000_000, 10_001).unwrap(),
    }
}
fn completion(a: &WorkAdmission) -> Value {
    let mut args = a.event["payload"].clone();
    args.as_object_mut().unwrap().remove("kind");
    args.as_object_mut().unwrap().remove("text");
    args["status"] = json!("succeeded");
    args["summary"] = json!("unit answer");
    json!({"coglet":a.event["payload"]["executor"],"capability":"intent.complete",
        "id":"9".repeat(32),"args":args,"deadline":a.execution.local_deadline,
        "correlation_id":a.event["correlation_id"]})
}
#[test]
fn work_completion_preserves_every_original_tuple_member_and_separate_local_deadline() {
    let s = setup();
    let a = admission(&s["manifest"]["id"]);
    let valid = completion(&a);
    check_completion(&a, &valid).unwrap();
    assert_ne!(valid["deadline"], valid["args"]["deadline"]);
    for key in [
        "request", "owner", "executor", "turn", "call", "epoch", "deadline",
    ] {
        let mut changed = valid.clone();
        changed["args"][key] = Value::Null;
        assert!(check_completion(&a, &changed).is_err(), "{key}");
    }
    for key in ["coglet", "correlation_id", "deadline"] {
        let mut changed = valid.clone();
        changed[key] = Value::Null;
        assert!(check_completion(&a, &changed).is_err(), "{key}");
    }
}
#[test]
fn work_guards_leave_non_work_runtime_unchanged() {
    let s = setup();
    let dir = tempfile::tempdir().unwrap();
    let service = RuntimeService::open(&dir.path().join("wal"), &s, 128).unwrap();
    let bytes = std::fs::read(dir.path().join("wal")).unwrap();
    service.check_work_execution_live().unwrap();
    service
        .check_work_execution_inputs(&[], &json!({"boundary":[]}))
        .unwrap();
    service
        .check_work_execution_event(&json!({"kind":"runtime.timer"}))
        .unwrap();
    service
        .check_work_execution_action(&json!({"capability":"speech.speak"}))
        .unwrap();
    service.check_work_execution_llm(&json!({})).unwrap();
    service
        .check_work_execution_commit(&json!({"journal":{}}))
        .unwrap();
    let host = StepHost::new(
        service.state.runtime.files.clone(),
        Default::default(),
        &s["inputs"],
        service.state.contract_profile,
    );
    host.check_work_execution(&service).unwrap();
    assert_eq!(std::fs::read(dir.path().join("wal")).unwrap(), bytes);
}
#[test]
fn retained_admission_and_projection_never_reconstruct_live_native_permission() {
    let s = setup();
    let dir = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open(&dir.path().join("wal"), &s, 128).unwrap();
    let a = admission(&s["manifest"]["id"]);
    let action = completion(&a);
    let id = a.event["payload"]["request"].as_str().unwrap().to_owned();
    service.state.work_admissions.insert(id, a.clone());
    let before = serde_json::to_value(&service.state.work_admissions).unwrap();
    assert!(service.check_work_execution_live().is_err());
    assert!(
        service
            .check_work_execution_inputs(std::slice::from_ref(&a.event), &json!({"boundary":[]}))
            .is_err()
    );
    assert!(
        service
            .check_work_execution_event(&json!({"kind":"llm.reply"}))
            .is_err()
    );
    assert!(
        service
            .check_work_execution_event(&json!({"kind":"runtime.timer"}))
            .is_err()
    );
    assert!(service.check_work_execution_action(&action).is_err());
    assert!(
        service
            .check_work_execution_llm(&json!({"correlation_id":a.event["correlation_id"]}))
            .is_err()
    );
    assert!(
        service
            .check_work_execution_commit(&json!({"journal":{"actions":[action]}}))
            .is_err()
    );
    let host = StepHost::new(
        service.state.runtime.files.clone(),
        Default::default(),
        &s["inputs"],
        service.state.contract_profile,
    );
    assert!(host.check_work_execution(&service).is_err());
    assert_eq!(
        serde_json::to_value(&service.state.work_admissions).unwrap(),
        before
    );
}

#[cfg(feature = "device")]
#[tokio::test]
async fn live_peer_evidence_guards_entry_commit_reply_timer_expiry_and_revocation() {
    use coglet_proto::peering::{
        PEERING_ALPN, PeerClockSample, PeeringBinding, PeeringContext, PeeringHandler,
        PeeringSession, peer_enrolled, peer_failure,
    };
    use coglet_proto::transport::TransportError;
    use std::{
        future::Future,
        pin::Pin,
        sync::{
            Arc, Mutex,
            atomic::{AtomicU64, Ordering},
        },
    };
    struct Handler {
        source: crate::RuntimeClockSource,
        peer: iroh::EndpointId,
    }
    impl PeeringHandler for Handler {
        fn supports_clock(&self) -> bool {
            true
        }
        fn supports_work_clock(&self) -> bool {
            true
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
            Box<
                dyn Future<Output = std::result::Result<PeerClockSample, TransportError>>
                    + Send
                    + 'a,
            >,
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
                    return Err(TransportError("wrong runtime".into()));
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
    fn enroll(s: &PeeringSession, c: char) -> Value {
        json!({"method":"peer.enroll","correlation_id":c.to_string().repeat(32),"household":"1".repeat(32),
            "sender":format!("hub:{}",s.local()),"receiver":format!("hub:{}",s.peer()),
            "attending":format!("hub:{}",s.local()),"offer":{"versions":["0.3"]}})
    }
    // Synthetic origin emission, but genuine native clock sources, WAL admission
    // and mutually authenticated loopback QUIC. No provider/adapter is invoked.
    for (mode, origin_time, executor_time) in [
        ("revoke", 900_000_000u64, 10_000u64),
        ("expire", 900_000_000, 10_000),
        ("late-native-return", 900_000_000, 10_000),
        ("ffi-positive", 900_000_000, 10_000),
        ("ffi-size-expiry", 900_000_000, 10_000),
        ("ffi-copy-expiry", 900_000_000, 10_000),
        ("ffi-gate-refused", 900_000_000, 10_000),
        ("revoke", 10_000, 900_000_000),
        ("expire", 10_000, 900_000_000),
        ("late-native-return", 10_000, 900_000_000),
        ("ffi-positive", 10_000, 900_000_000),
        ("ffi-size-expiry", 10_000, 900_000_000),
        ("ffi-copy-expiry", 10_000, 900_000_000),
        ("ffi-gate-refused", 10_000, 900_000_000),
    ] {
        if (mode == "late-native-return" || mode.starts_with("ffi-"))
            && !cfg!(feature = "native-engine")
        {
            continue;
        }
        let dir = tempfile::tempdir().unwrap();
        let catalog = TrustedExtensionCatalog::from_pinned_bytes(
            include_bytes!("../../../spec/catalogs/intent.catalog.v1.json"),
            "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
        )
        .unwrap();
        let mut origin_setup = setup();
        let executor = json!(format!("coglet:{}", "b".repeat(64)));
        let router_id = format!("surface:{}", "c".repeat(64));
        let original = json!({"coglet":origin_setup["manifest"]["id"],"id":"1".repeat(32),
        "capability":"intent.request","args":{"request":"2".repeat(32),
        "owner":origin_setup["manifest"]["id"],"executor":executor,"turn":"3".repeat(32),
        "call":"4".repeat(32),"epoch":16,"deadline":origin_time+1_000_000,"kind":"ask","text":"unit question"},
        "deadline":origin_time+1_000_000,"correlation_id":"5".repeat(32)});
        origin_setup["manifest"]["required_capabilities"] = json!(["intent.request"]);
        origin_setup["manifest"]["exclusive_outputs"] = json!([]);
        origin_setup["inputs"]["grants"] = json!(["intent.request"]);
        origin_setup["inputs"]["logical_time"] = json!(origin_time);
        origin_setup["inputs"]["events"][0]["logical_time"] = json!(origin_time);
        let mut origin = RuntimeService::open_with_catalog(
            &dir.path().join("origin"),
            &origin_setup,
            128,
            catalog.clone(),
        )
        .unwrap();
        origin.test_clock_sample = Some(Arc::new(|| Ok(("origin-guard-boot".into(), 100))));
        origin.state.runtime.time = origin_time;
        origin.supervised_now().unwrap();
        origin
            .enqueue(origin_setup["inputs"]["events"][0].clone())
            .unwrap();
        let mut script = origin_setup["guest_script"].clone();
        script["calls"] = json!([{"op":"emit","argument":original,"result":0}]);
        origin
            .run_next(&origin_setup["inputs"], &mut MockEngine::new(script))
            .unwrap()
            .unwrap();
        let origin = Arc::new(Mutex::new(origin));
        let origin_source = crate::RuntimeClockSource::bind(origin.clone()).unwrap();
        let mut local_setup = setup();
        local_setup["manifest"]["id"] = executor.clone();
        local_setup["manifest"]["subscriptions"] = json!(["intent.assign"]);
        local_setup["manifest"]["required_capabilities"] = json!(["intent.complete"]);
        local_setup["manifest"]["exclusive_outputs"] = json!([]);
        #[cfg(feature = "native-engine")]
        let native_code = {
            let mut args = original["args"].clone();
            args.as_object_mut().unwrap().remove("kind");
            args.as_object_mut().unwrap().remove("text");
            args["status"] = json!("succeeded");
            args["summary"] = json!("native answer");
            let action = json!({"coglet":executor,"capability":"intent.complete",
                "id":"9".repeat(32),"args":args,"deadline":executor_time+1_000_000,
                "correlation_id":original["correlation_id"]});
            let bytes = cbor(&action).unwrap();
            let escaped: String = bytes.iter().map(|b| format!("\\{b:02x}")).collect();
            let code = wat::parse_str(format!(
                r#"(module
                (import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
                (memory (export "memory") 1 2) (data (i32.const 0) "{escaped}")
                (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
                (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
                    i32.const 0 i32.const {} call $emit if unreachable end i32.const 0))"#,
                bytes.len()
            ))
            .unwrap();
            let budgets = &mut local_setup["manifest"]["budgets"];
            budgets["compute_mode"] = json!(coglet_engine_wamr::COMPUTE_MODE);
            budgets["compute"] = json!(1_000_000);
            budgets["memory_pages"] = json!(2);
            budgets["host_bytes"] = json!(1_000_000);
            budgets["wall_time_us"] = json!(5_000_000);
            local_setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&code));
            let raw = hex::decode(
                local_setup["initial_files"]["/code/build/provenance.cbor"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            let mut provenance = crate::profile_codec::decode_build_record(&raw).unwrap();
            provenance["rewritten_sha256"] = json!(digest(&code));
            local_setup["initial_files"]["/code/build/provenance.cbor"] =
                json!(hex::encode(cbor(&provenance).unwrap()));
            code
        };
        local_setup["initial_files"]["/code/fast-loop/work.json"] = json!(hex::encode(
            serde_json::to_vec(&json!({
        "owner":original["args"]["owner"],"executor":executor,"router_source":router_id}))
            .unwrap()
        ));
        let mut local = RuntimeService::open_with_catalog(
            &dir.path().join("local"),
            &local_setup,
            128,
            catalog.clone(),
        )
        .unwrap();
        let clock = Arc::new(AtomicU64::new(100));
        let read = clock.clone();
        local.test_clock_sample = Some(Arc::new(move || {
            Ok(("executor-guard-boot".into(), read.load(Ordering::SeqCst)))
        }));
        local.state.runtime.time = executor_time;
        local.supervised_now().unwrap();
        let local = Arc::new(Mutex::new(local));
        let local_source = crate::RuntimeClockSource::bind(local.clone()).unwrap();
        let ea = endpoint().await;
        let eb = endpoint().await;
        let listen = eb.clone();
        let accepted = tokio::spawn(async move { listen.accept().await.unwrap().await.unwrap() });
        let ca = ea
            .connect(
                iroh::EndpointAddr::new(eb.id()).with_ip_addr(eb.bound_sockets()[0]),
                PEERING_ALPN,
            )
            .await
            .unwrap();
        let sa = PeeringSession::new(ca, ea.id()).unwrap();
        let sb = PeeringSession::new(accepted.await.unwrap(), eb.id()).unwrap();
        let serve_a = tokio::spawn(sa.clone().serve(Arc::new(Handler {
            source: local_source.clone(),
            peer: eb.id(),
        })));
        let serve_b = tokio::spawn(sb.clone().serve(Arc::new(Handler {
            source: origin_source,
            peer: ea.id(),
        })));
        sa.enroll(enroll(&sa, '6')).await.unwrap();
        sb.enroll(enroll(&sb, '7')).await.unwrap();
        let evidence = local_source
            .calibrate_work_request(&sa, &"8".repeat(32), &original)
            .await
            .unwrap();
        let event = json!({"source":router_id,"kind":"intent.assign","seq":1,"logical_time":executor_time,
        "correlation_id":evidence.correlation(),"payload":evidence.request_body()});
        let mut router = crate::surface::work_test_session(
            &router_id,
            executor.as_str().unwrap(),
            include_bytes!("../../../spec/catalogs/intent.catalog.v1.json"),
            "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
            &[("intent.assign", "event"), ("intent.complete", "action")],
        );
        crate::surface::work_test_session_at(&mut router, executor_time);
        crate::surface::work_test_session_expiry(
            &mut router,
            executor.as_str().unwrap(),
            executor_time + 30_000_000,
        );
        {
            let mut runtime = local.lock().unwrap();
            runtime.record_surface_epoch(&router_id, 1).unwrap();
            runtime
                .admit_calibrated_work(&router, &event, evidence)
                .unwrap();
            let retained = runtime.state.work_admissions.clone();
            runtime
                .check_work_execution_inputs(std::slice::from_ref(&event), &json!({"boundary":[]}))
                .unwrap();
            runtime
                .check_work_execution_event(&json!({"kind":"llm.reply"}))
                .unwrap();
            runtime
                .check_work_execution_event(&json!({"kind":"runtime.timer"}))
                .unwrap();
            let result =
                json!({"journal":{"actions":[completion(retained.values().next().unwrap())]}});
            runtime.check_work_execution_commit(&result).unwrap();
            let mut wrong = event.clone();
            wrong["payload"]["text"] = json!("changed");
            assert!(runtime.check_work_execution_event(&wrong).is_err());
            #[cfg(feature = "native-engine")]
            let mut publication = None;
            #[cfg(feature = "native-engine")]
            {
                struct NativeReturn {
                    engine: crate::NativeEngine,
                    clock: Arc<AtomicU64>,
                    late: bool,
                }
                impl Engine for NativeReturn {
                    fn metadata(&self) -> Option<Value> {
                        self.engine.metadata()
                    }
                    fn admit(&mut self, i: &Value, h: &StepHost) -> Result<()> {
                        self.engine.admit(i, h)
                    }
                    fn execute(&mut self, i: &Value, h: &mut StepHost) -> Result<EngineReport> {
                        let report = self.engine.execute(i, h)?;
                        assert!(report.failure.is_none(), "{:?}", report.failure);
                        assert!(report.usage["compute"].as_u64().unwrap() > 0);
                        assert_eq!(h.actions.len(), 1);
                        if self.late {
                            self.clock.store(1_000_100, Ordering::SeqCst);
                        }
                        Ok(report)
                    }
                }
                let budgets = local_setup["manifest"]["budgets"].clone();
                let mut context = local_setup["inputs"].clone();
                context["logical_time"] = json!(executor_time);
                context["budgets"] = budgets.clone();
                context["grants"] = json!(["intent.complete"]);
                let mut engine = NativeReturn {
                    engine: crate::NativeEngine::new(
                        native_code.clone(),
                        &budgets,
                        8_388_608,
                        65_536,
                    )
                    .unwrap(),
                    clock: clock.clone(),
                    late: mode == "late-native-return",
                };
                let outcome = runtime.run_next(&context, &mut engine);
                if mode == "late-native-return" {
                    assert!(outcome.is_err());
                    assert!(runtime.store.records().is_empty());
                    assert!(runtime.state.runtime.unresolved_attempt.is_some());
                    assert!(runtime.state.runtime.pending_actions.is_empty());
                } else {
                    let journal = outcome.unwrap().unwrap()["journal"].clone();
                    assert_eq!(
                        journal["actions"][0]["args"]["deadline"],
                        original["args"]["deadline"]
                    );
                    assert_eq!(journal["actions"][0]["deadline"], executor_time + 1_000_000);
                    assert_eq!(
                        journal["actions"][0]["correlation_id"],
                        original["correlation_id"]
                    );
                    assert_eq!(runtime.store.records().len(), 1);
                    publication = Some(
                        runtime
                            .prepare_dispatch(&router, &"9".repeat(32), executor_time)
                            .unwrap(),
                    );
                }
            }
            drop(runtime);
            #[cfg(all(unix, feature = "native-engine"))]
            if let Some(raw) = publication {
                use std::io::Read;
                use std::os::unix::net::UnixStream;
                crate::surface::work_test_session_attach(&mut router, local.clone());
                let (mut writer, mut reader) = UnixStream::pair().unwrap();
                reader.set_nonblocking(true).unwrap();
                crate::socket::write_dequeued_frame(&mut writer, &router, None, &raw).unwrap();
                let mut observed = vec![0; raw.len() + 4];
                reader.read_exact(&mut observed).unwrap();
                assert_eq!(&observed[4..], raw);
                if mode.starts_with("ffi-") {
                    // Actual C entry, pointers and untouched canary buffers.
                    // Queue the same retained action on an independent trusted
                    // adapter fixture; it still uses the actual coordinator.
                    let mut copy_router = crate::surface::work_test_session(
                        &router_id,
                        executor.as_str().unwrap(),
                        include_bytes!("../../../spec/catalogs/intent.catalog.v1.json"),
                        "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
                        &[("intent.assign", "event"), ("intent.complete", "action")],
                    );
                    crate::surface::work_test_session_at(&mut copy_router, executor_time);
                    crate::surface::work_test_session_expiry(
                        &mut copy_router,
                        executor.as_str().unwrap(),
                        executor_time + 30_000_000,
                    );
                    crate::surface::work_test_session_attach(&mut copy_router, local.clone());
                    let gate = crate::OutputGate::new_closed();
                    gate.enable().unwrap();
                    copy_router = copy_router.with_output_gate(gate.clone());
                    copy_router.pump_dispatch(executor_time).unwrap();
                    assert_eq!(copy_router.front().unwrap(), raw);
                    if mode == "ffi-gate-refused" {
                        gate.revoke().unwrap();
                    }
                    let expire = clock.clone();
                    let mut link = crate::ffi::CogletSurfaceLink::for_read_copy_test(
                        copy_router,
                        Box::new(move || {
                            if mode == "ffi-size-expiry" {
                                expire.store(1_000_100, Ordering::SeqCst);
                            }
                        }),
                    );
                    let mut n = usize::MAX;
                    let status = unsafe {
                        crate::ffi::coglet_surface_recv(&mut link, std::ptr::null_mut(), 0, &mut n)
                    };
                    if mode == "ffi-size-expiry" || mode == "ffi-gate-refused" {
                        assert_eq!(status, -2);
                        assert_eq!(n, 0);
                    } else {
                        assert_eq!(status, 2);
                        assert_eq!(n, raw.len());
                        let mut out = vec![0xa5; raw.len()];
                        if mode == "ffi-copy-expiry" {
                            // Expire between the successful size query and the
                            // next actual copy. No byte/count may be exposed.
                            let expire = clock.clone();
                            link.before_read_copy_test(Box::new(move || {
                                expire.store(1_000_100, Ordering::SeqCst);
                            }));
                        }
                        let status = unsafe {
                            crate::ffi::coglet_surface_recv(
                                &mut link,
                                out.as_mut_ptr(),
                                out.len(),
                                &mut n,
                            )
                        };
                        if mode == "ffi-copy-expiry" {
                            assert_eq!(status, -2);
                            assert_eq!(n, 0);
                            assert!(out.iter().all(|b| *b == 0xa5));
                        } else {
                            assert_eq!(status, 0);
                            assert_eq!(n, raw.len());
                            assert_eq!(out, raw);
                        }
                    }
                }
                if mode == "expire" {
                    let refused = router.publish_work_action(&raw, &mut |check| {
                        // Deadline crosses AFTER queued-frame validation and
                        // immediately before the production nonblocking syscall.
                        clock.store(1_000_100, Ordering::SeqCst);
                        crate::native_mcp::send_nonblocking_checked(&writer, &raw, check)
                    });
                    assert!(refused.is_err());
                    assert_eq!(
                        reader.read(&mut [0u8; 1]).unwrap_err().kind(),
                        std::io::ErrorKind::WouldBlock
                    );
                }
                // The synthetic session must release its extra service owner
                // before the actual same-WAL reopen below.
            }
            let runtime = local.lock().unwrap();
            if mode == "expire" {
                clock.store(1_000_100, Ordering::SeqCst);
            } else {
                sa.revoke();
            }
            assert!(
                runtime
                    .check_work_execution_inputs(
                        std::slice::from_ref(&event),
                        &json!({"boundary":[]})
                    )
                    .is_err()
            );
            assert!(runtime.check_work_execution_commit(&result).is_err());
            assert!(
                runtime
                    .check_work_execution_event(&json!({"kind":"llm.reply"}))
                    .is_err()
            );
            assert!(
                runtime
                    .check_work_execution_event(&json!({"kind":"runtime.timer"}))
                    .is_err()
            );
            assert_eq!(runtime.state.work_admissions, retained);
        }
        sa.revoke();
        assert!(local.lock().unwrap().check_work_execution_live().is_err());
        serve_a.abort();
        serve_b.abort();
        let _ = serve_a.await;
        let _ = serve_b.await;
        drop(router);
        drop(local_source);
        drop(local);
        let reopened = RuntimeService::open_with_catalog(
            &dir.path().join("local"),
            &local_setup,
            128,
            catalog,
        )
        .unwrap();
        assert!(!reopened.state.work_admissions.is_empty());
        assert!(reopened.check_work_execution_live().is_err());
        ea.close().await;
        eb.close().await;
    }
}
