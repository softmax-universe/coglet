//! Native origin + encrypted Service calibration. Opt-in compiled Work covers
//! executor/Store/final-report custody; the app relay remains simulated.
use super::*;
use coglet_runtime::{NativeEngine, RuntimeClockSource, RuntimeService, TrustedExtensionCatalog};
#[macro_use]
#[path = "../../../coglet-runtime/tests/support/work_execution.rs"]
mod work_fixture;
#[path = "work_admission_native_tests.rs"]
mod admission;
#[cfg(feature = "installed-work-host")]
#[path = "multi_target_tests.rs"]
mod multi_target;

struct NativeSource {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    setup: Value,
    catalog: TrustedExtensionCatalog,
    runtime: Arc<Mutex<RuntimeService>>,
}
impl NativeSource {
    fn new(coglet: &str, epoch: u64, action: Option<&Value>) -> Self {
        Self::with_work_guest(coglet, epoch, action, false)
    }
    fn with_work_guest(coglet: &str, epoch: u64, action: Option<&Value>, work: bool) -> Self {
        let cases: Value =
            serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        setup["manifest"]["id"] = json!(coglet);
        setup["manifest"]["required_capabilities"] = json!(["intent.request"]);
        setup["manifest"]["exclusive_outputs"] = json!([]);
        if action.is_none() {
            admission::configure(&mut setup, coglet);
        }
        setup["inputs"]["grants"] = json!(["intent.request"]);
        let budgets = json!({"compute_mode":"wamr-2.4.3-fast-cumulative-v1","compute":1_000_000,
            "memory_pages":2,"host_bytes":1_000_000,"wall_time_us":5_000_000,"max_events":16});
        setup["manifest"]["budgets"] = budgets.clone();
        setup["inputs"]["budgets"] = budgets.clone();
        if work {
            admission::configure_guest(&mut setup, coglet);
            setup["manifest"]["required_capabilities"] = json!(["intent.complete", "llm.complete"]);
            setup["manifest"]["budgets"]["compute"] = json!(10_000_000);
            setup["manifest"]["budgets"]["memory_pages"] = json!(256);
            setup["manifest"]["budgets"]["host_bytes"] = json!(1_048_576);
            setup["manifest"]["budgets"]["wall_time_us"] = json!(1_000_000);
            setup["inputs"]["budgets"] = setup["manifest"]["budgets"].clone();
        }
        let budgets = setup["manifest"]["budgets"].clone();
        let code = if work {
            work_fixture::guest()
        } else if let Some(action) = action {
            let raw = coglet_runtime::cbor(action).unwrap();
            let data = raw.iter().map(|b| format!("\\{b:02x}")).collect::<String>();
            wat::parse_str(format!(r#"(module
                (import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
                (memory (export "memory") 1 2) (data (i32.const 0) "{data}")
                (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
                (func (export "handle") (param i32 i32) (param $step i64) (param i64 i64) (result i32)
                    local.get $step i64.const 1 i64.eq
                    if (result i32) i32.const 0 i32.const {} call $emit else i32.const 0 end))"#, raw.len())).unwrap()
        } else {
            wat::parse_str(
                r#"(module (memory (export "memory") 1 2)
                (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
                (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))"#,
            )
            .unwrap()
        };
        setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&code));
        let bytes = hex::decode(
            setup["initial_files"]["/code/build/provenance.cbor"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let mut provenance = coglet_proto::wire::decode(&bytes).unwrap();
        provenance["rewritten_sha256"] = json!(coglet_runtime::digest(&code));
        setup["initial_files"]["/code/build/provenance.cbor"] =
            json!(hex::encode(coglet_runtime::cbor(&provenance).unwrap()));
        let catalog = TrustedExtensionCatalog::from_pinned_bytes(
            include_bytes!("../../../../spec/catalogs/intent.catalog.v1.json"),
            "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("native.wal");
        let mut runtime =
            RuntimeService::open_with_catalog(&path, &setup, 128, catalog.clone()).unwrap();
        let runtime_bytes = if work { 128 } else { 16 } * 1024 * 1024;
        let mut engine = NativeEngine::new(code, &budgets, runtime_bytes, 256 * 1024).unwrap();
        // A genuinely executed no-effect first step establishes this isolated
        // fixture's logical epoch, BEFORE the normal native clock anchor. No
        // test-only time hook, WAL rewrite or retained-anchor modification.
        let mut inputs = setup["inputs"].clone();
        inputs["logical_time"] = json!(epoch);
        let mut event = inputs["events"][0].clone();
        event["logical_time"] = json!(epoch);
        if !(work && epoch == 0) {
            runtime.enqueue(event.clone()).unwrap();
            let first = runtime.run_next(&inputs, &mut engine).unwrap().unwrap();
            assert_eq!(first["journal"]["status"], "committed");
            assert!(first["journal"]["actions"].as_array().unwrap().is_empty());
            assert!(first["journal"]["usage"]["compute"].as_u64().unwrap() > 0);
        }
        runtime.supervised_now().unwrap();
        if let Some(action) = action {
            let now = runtime.supervised_now().unwrap();
            inputs["logical_time"] = json!(now);
            event["logical_time"] = json!(now);
            event["seq"] = json!(event["seq"].as_u64().unwrap() + 1);
            runtime.enqueue(event).unwrap();
            let emitted = runtime.run_next(&inputs, &mut engine).unwrap().unwrap();
            assert_eq!(emitted["journal"]["status"], "committed");
            assert_eq!(emitted["journal"]["actions"], json!([action]));
            assert!(emitted["journal"]["usage"]["compute"].as_u64().unwrap() > 0);
        }
        Self {
            _dir: dir,
            path,
            setup,
            catalog,
            runtime: Arc::new(Mutex::new(runtime)),
        }
    }
    fn reopen(&mut self) {
        // Swap away all owners before reopening the SAME WAL. Reopening must
        // retain native anchor/history but can never impersonate its emitter.
        let replacement = NativeSource::new(
            "coglet:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            1,
            None,
        );
        let old = std::mem::replace(&mut self.runtime, replacement.runtime.clone());
        drop(old);
        let runtime =
            RuntimeService::open_with_catalog(&self.path, &self.setup, 128, self.catalog.clone())
                .unwrap();
        self.runtime = Arc::new(Mutex::new(runtime));
    }
}

#[cfg(feature = "installed-work-host")]
#[test]
fn multiple_target_executors_select_their_own_native_clock_and_once_only_claim() {
    use crate::installed_work::Executor;
    use coglet_proto::authority::{Grant, Scope};
    let first = NativeSource::new(
        &format!("coglet:{}", "aa".repeat(32)),
        105_118_250_710,
        None,
    );
    let second = NativeSource::new(
        &format!("coglet:{}", "bb".repeat(32)),
        378_159_776_647,
        None,
    );
    let p1 = iroh::SecretKey::from_bytes(&[90; 32]).public();
    let p2 = iroh::SecretKey::from_bytes(&[91; 32]).public();
    let p3 = iroh::SecretKey::from_bytes(&[92; 32]).public();
    let witness = |n: &NativeSource| {
        let target = n.setup["manifest"]["id"].as_str().unwrap().to_owned();
        Witness {
            hub: p1,
            device: p2,
            target: target.clone(),
            scope: Scope {
                actor: format!("hub:{p1}"),
                ticket: None,
            },
            grant: Grant {
                method: "hub.inbox".into(),
                target: Some(target),
                generation: 1,
                expires: u64::MAX,
            },
            delegation_generation: 1,
        }
    };
    let mut all = Vec::new();
    Executor::append_target(
        &mut all,
        first.runtime.clone(),
        RuntimeClockSource::bind(first.runtime.clone()).unwrap(),
        &admission::source(),
        vec![(p1, witness(&first)), (p3, witness(&first))],
        None,
    );
    Executor::append_target(
        &mut all,
        second.runtime.clone(),
        RuntimeClockSource::bind(second.runtime.clone()).unwrap(),
        &admission::source(),
        vec![(p2, witness(&second))],
        None,
    );
    // Construct the same flat dispatcher as Host::run.
    let dispatcher = Executor::dispatcher(all).unwrap();
    let a = dispatcher.for_peer(p1).unwrap();
    let b = dispatcher.for_peer(p2).unwrap();
    let c = dispatcher.for_peer(p3).unwrap();
    assert!(a.clock.observe().unwrap().logical_us() < 106_000_000_000);
    assert!(b.clock.observe().unwrap().logical_us() > 378_000_000_000);
    assert!(c.clock.observe().unwrap().logical_us() < 106_000_000_000);
    assert!(a.claim());
    assert!(!a.claim());
    assert!(b.claim());
    assert!(c.claim());
    assert!(
        dispatcher
            .for_peer(iroh::SecretKey::from_bytes(&[93; 32]).public())
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_service_real_native_work_admission_both_clock_signs_and_refuses_reopen() {
    qualify_service(false, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires compiled fast-loop-work at COGLET_WORK_JOIN_WASM"]
async fn installed_service_real_store_compiled_work_both_clock_signs() {
    qualify_service(true, false).await;
}
#[cfg(feature = "installed-work-host")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires compiled fast-loop-work at COGLET_WORK_JOIN_WASM"]
async fn installed_executor_worker_compiled_work_both_clock_signs() {
    qualify_service(true, true).await;
}
#[cfg(feature = "installed-work-host")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_executor_ask_refuses_before_attempt() {
    qualify_service(false, true).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires compiled Work guest at COGLET_WORK_JOIN_WASM"]
async fn calibrated_ask_loopback_all_provider_phases_and_uncertain_no_resend() {
    qualify_service_kind(true, false, true).await;
}
async fn qualify_service(work: bool, installed: bool) {
    qualify_service_kind(work, installed, false).await;
}
async fn qualify_service_kind(work: bool, installed: bool, ask: bool) {
    let cases = if ask {
        vec![
            (378_159_776_647, 105_118_250_710, "ask-ok"),
            (105_118_250_710, 378_159_776_647, "ask-ok"),
            (378_159_776_647, 105_118_250_710, "Connect"),
            (378_159_776_647, 105_118_250_710, "Connected"),
            (378_159_776_647, 105_118_250_710, "Write"),
            (378_159_776_647, 105_118_250_710, "Read"),
            (378_159_776_647, 105_118_250_710, "Retain"),
            (378_159_776_647, 105_118_250_710, "uncertain"),
            (378_159_776_647, 105_118_250_710, "expired-Connect"),
            (378_159_776_647, 105_118_250_710, "expired-Connected"),
            (378_159_776_647, 105_118_250_710, "expired-Write"),
            (378_159_776_647, 105_118_250_710, "expired-Read"),
            (378_159_776_647, 105_118_250_710, "expired-Retain"),
        ]
    } else if installed {
        vec![
            (378_159_776_647, 105_118_250_710, "worker"),
            (105_118_250_710, 378_159_776_647, "worker"),
            (378_159_776_647, 105_118_250_710, "worker-recall"),
            (105_118_250_710, 378_159_776_647, "worker-recall"),
            (378_159_776_647, 0, "worker"),
        ]
    } else {
        vec![
            (378_159_776_647, 105_118_250_710, "valid"),
            (105_118_250_710, 378_159_776_647, "valid"),
            (378_159_776_647, 105_118_250_710, "delivery"),
            (105_118_250_710, 378_159_776_647, "delivery"),
            (378_159_776_647, 105_118_250_710, "reopen"),
            (105_118_250_710, 378_159_776_647, "expired"),
        ]
    };
    for (origin, executor_epoch, mode) in cases {
        if mode == "delivery" && !work {
            continue;
        }
        // Without a compiled guest the installed worker only checks that an ask
        // is refused. A recall goes on to calibration, which needs the guest.
        if mode == "worker-recall" && !work {
            continue;
        }
        let f = Fixture::with_kind(
            origin,
            if mode == "expired" {
                1_000_000
            } else {
                5_000_000
            },
            true,
            if mode == "worker-recall" {
                "recall"
            } else if work && !ask {
                "remember"
            } else {
                "ask"
            },
        );
        let request = f.action["action"]["args"]["request"].as_str().unwrap();
        let routed: String = f
            .store
            .db
            .query_row(
                "SELECT request_json FROM peering_outbound WHERE correlation_id=?1",
                [f.action["action"]["correlation_id"].as_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        let routed: Value = serde_json::from_str(&routed).unwrap();
        assert_eq!(routed["payload"], f.action["action"]["args"]);
        assert_ne!(routed["correlation_id"], request);
        let mut receiver = super::correlation_receiver::receiver_route(&f.link, &routed);
        let candidate = receiver
            .store
            .work_executor_original(&receiver.witness, request)
            .unwrap();
        assert_eq!(candidate["args"], f.action["action"]["args"]);
        assert_eq!(
            candidate["correlation_id"],
            f.action["action"]["correlation_id"]
        );
        let mut original_action = f.action["action"].clone();
        original_action["deadline"] = original_action["args"]["deadline"].clone();
        let mut original = NativeSource::new(&f.link.origin, origin, Some(&original_action));
        let pin = RuntimeService::work_request_binding_pin(&original_action).unwrap();
        assert_eq!(pin, f.pin); // Outer translated Surface deadline differs.
        if mode == "reopen" {
            original.reopen();
        }
        let before_wal = std::fs::read(&original.path).unwrap();
        let mut executor =
            NativeSource::with_work_guest(&f.link.executor, executor_epoch, None, work);
        let executor_wal = std::fs::read(&executor.path).unwrap();
        let executor_source = RuntimeClockSource::bind(executor.runtime.clone()).unwrap();
        let a = super::peer_tests::endpoint(f.local_key.clone()).await;
        let b = super::peer_tests::endpoint(f.peer_key.clone()).await;
        let (socket, mut app) = UnixStream::pair().unwrap();
        let runtime = original.runtime.clone();
        let deadline = original_action["args"]["deadline"].as_u64().unwrap();
        let relay = move || {
            let mut bytes = [0; 101];
            app.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            app.read_exact(&mut bytes)
                .unwrap_or_else(|e| panic!("relay {mode}: {e}"));
            assert_eq!(&bytes[..5], &[0, 0, 0, 97, 84]);
            let id = std::str::from_utf8(&bytes[5..37]).unwrap();
            let pin = std::str::from_utf8(&bytes[37..]).unwrap();
            if mode == "expired" {
                let until = Instant::now() + Duration::from_secs(2);
                while runtime
                    .lock()
                    .unwrap()
                    .supervised_clock_observation()
                    .unwrap()
                    .logical_us()
                    < deadline
                {
                    assert!(Instant::now() < until);
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            let observed = runtime
                .lock()
                .unwrap()
                .supervised_work_request_binding(id, pin);
            match observed {
                Ok(observed) => {
                    let mut reply = vec![84];
                    reply.extend_from_slice(&bytes[5..]);
                    reply.extend(hex::decode(observed.anchor()).unwrap());
                    reply.extend(hex::decode(observed.instance()).unwrap());
                    reply.extend(observed.logical_us().to_be_bytes());
                    reply.extend(observed.continuous_us().to_be_bytes());
                    app.write_all(&reply).unwrap();
                }
                Err(_) => app.write_all(&[82]).unwrap(),
            }
        };
        let peer_pin = PeerLinkPin {
            household: f.link.household.clone(),
            local_router: f.link.local_router.clone(),
            remote_router: f.link.remote_router.clone(),
            attending: f.link.local_router.clone(),
        };
        let origin_runtime = original.runtime.clone();
        let service = Arc::new(Service {
            local: f.local,
            links: Arc::new(BTreeMap::from([(f.peer, peer_pin)])),
            router: PeeringRouter::new(
                f.local,
                Arc::new(Mutex::new(f.store)),
                Arc::new(move || origin_runtime.lock().ok()?.supervised_now().ok()),
                Arc::new(|| true),
                PeeringLimits::default(),
            ),
            operations: Arc::new(tokio::sync::Semaphore::new(32)),
            driver: None,
            #[cfg(feature = "installed-work-host")]
            executor: None,
            work_clock: Some(Arc::new(Source {
                coglet: f.link.origin.clone(),
                socket: Mutex::new(Some(socket)),
            })),
        });
        let listener = a.clone();
        let accepted = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
        let client_connection = b
            .connect(
                iroh::EndpointAddr::new(a.id()).with_ip_addr(a.bound_sockets()[0]),
                coglet_proto::peering::PEERING_ALPN,
            )
            .await
            .unwrap();
        let server_connection = accepted.await.unwrap();
        let session = PeeringSession::new(client_connection, b.id()).unwrap();
        let serving = tokio::spawn(service.clone().serve(server_connection));
        let client = tokio::spawn(session.clone().serve(Arc::new(super::peer_tests::Client)));
        session.enroll(json!({"method":"peer.enroll","correlation_id":"e".repeat(32),"household":f.link.household,
            "sender":f.link.remote_router,"receiver":f.link.local_router,"attending":f.link.local_router,"offer":{"versions":["0.3","0.1"]}})).await.unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while !session.is_mutually_enrolled() {
            assert!(Instant::now() < until);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        #[cfg(feature = "installed-work-host")]
        if installed && !work {
            let before = std::fs::read(&executor.path).unwrap();
            let store = Arc::new(Mutex::new(receiver.store));
            let worker = crate::installed_work::Executor::new(
                executor.runtime.clone(),
                receiver.witness,
                admission::source(),
            )
            .unwrap();
            let result = tokio::time::timeout(
                Duration::from_secs(1),
                worker.run(store.clone(), session.clone()),
            )
            .await
            .unwrap();
            assert!(result.is_err());
            assert_eq!(std::fs::read(&executor.path).unwrap(), before);
            let s = store.lock().unwrap();
            assert_eq!(
                s.work_router_state(crate::work_router::WorkRole::Executor, request)
                    .unwrap()
                    .as_deref(),
                Some("claimed")
            );
            assert!(!s.db.query_row("SELECT attempted FROM work_router_items WHERE role='executor' AND request=?1", [request], |r| r.get::<_, bool>(0)).unwrap());
            assert_eq!(
                s.db.query_row("SELECT COUNT(*) FROM work_execution_custody", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
            session.revoke();
            serving.abort();
            client.abort();
            continue;
        }
        let relay = std::thread::spawn(relay);
        #[cfg(feature = "installed-work-host")]
        if matches!(mode, "worker" | "worker-recall") {
            admission::installed_worker(
                receiver,
                &executor,
                &session,
                service.router.store(),
                &f.witness,
                &original.runtime,
            )
            .await;
            relay.join().unwrap();
            session.revoke();
            serving.abort();
            client.abort();
            continue;
        }
        let before = executor
            .runtime
            .lock()
            .unwrap()
            .supervised_clock_observation()
            .unwrap();
        let observed = executor_source
            .calibrate_work_request(&session, &"f".repeat(32), &candidate)
            .await;
        let after = executor
            .runtime
            .lock()
            .unwrap()
            .supervised_clock_observation()
            .unwrap();
        if ask {
            admission::execute_ask(receiver, &executor, &session, observed.unwrap(), mode).await;
        } else if !matches!(mode, "valid" | "delivery") {
            assert!(observed.is_err(), "{mode}");
        } else {
            let proof = observed.unwrap();
            assert_eq!(proof.request(), original_action["args"]["request"]);
            assert_eq!(proof.origin(), f.link.origin);
            assert_eq!(proof.request_body(), &original_action["args"]);
            assert_eq!(proof.correlation(), original_action["correlation_id"]);
            assert_eq!(proof.binding_sha256(), pin);
            assert!(proof.is_current_for(&session));
            let mapping = &proof.deadline().mapping;
            assert!(after.logical_us() >= before.logical_us());
            assert!(after.continuous_us() >= before.continuous_us());
            assert!(mapping.executor_before >= before.logical_us());
            assert!(mapping.executor_after <= after.logical_us());
            assert!(mapping.origin_sample < deadline);
            assert_eq!(
                proof.deadline().local_deadline,
                mapping.executor_before + deadline - mapping.origin_sample
            );
            assert!(proof.deadline().local_deadline > mapping.executor_after);
            assert!(proof.deadline().local_deadline - mapping.executor_before <= 30_000_000);
            assert_eq!(
                mapping.origin_sample > after.logical_us(),
                origin > executor_epoch
            );
            {
                let runtime = executor.runtime.lock().unwrap();
                proof
                    .check_current(&runtime, &session, Some(mapping))
                    .unwrap();
                assert!(proof.check_current(&runtime, &session, None).is_err());
                let mut changed = mapping.clone();
                changed.origin_sample += 1;
                assert!(
                    proof
                        .check_current(&runtime, &session, Some(&changed))
                        .is_err()
                );
                assert!(
                    proof
                        .check_current(&original.runtime.lock().unwrap(), &session, Some(mapping))
                        .is_err()
                );
            }
            if work {
                admission::execute(
                    receiver,
                    &executor,
                    &session,
                    proof.clone(),
                    (mode == "delivery").then_some((
                        service.router.store(),
                        &f.witness,
                        &original.runtime,
                    )),
                )
                .await;
            } else {
                admission::qualify(receiver, &executor, &f.link, &session, proof.clone());
            }
            session.revoke();
            assert!(!proof.is_current_for(&session));
            assert!(
                proof
                    .check_current(&executor.runtime.lock().unwrap(), &session, Some(mapping))
                    .is_err()
            );
        }
        assert_eq!(std::fs::read(&original.path).unwrap(), before_wal);
        if !ask && !matches!(mode, "valid" | "delivery") {
            assert_eq!(std::fs::read(&executor.path).unwrap(), executor_wal);
        }
        if work && mode == "delivery" {
            let committed = std::fs::read(&executor.path).unwrap();
            let records = executor.runtime.lock().unwrap().records().to_vec();
            drop(executor_source);
            executor.reopen();
            let mut runtime = executor.runtime.lock().unwrap();
            assert_eq!(runtime.records(), records);
            refused! {
                runtime.check_calibrated_work(request);
                runtime.calibrated_work_completion(request);
                runtime.run_next(&executor.setup["inputs"], &mut coglet_runtime::MockEngine::new(json!([])));
            };
            assert_eq!(std::fs::read(&executor.path).unwrap(), committed);
        }
        relay.join().unwrap();
        session.revoke();
        serving.abort();
        client.abort();
        a.close().await;
        b.close().await;
    }
}
