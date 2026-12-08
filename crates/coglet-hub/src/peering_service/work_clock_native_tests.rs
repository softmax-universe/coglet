//! Joined native-source/installed-Service proof. The anonymous app relay is
//! simulated here; actual Swift ownership is separately exercised on Darwin.
//! This is NOT executor guest/effect/provider admission qualification.
use super::*;
use coglet_runtime::{NativeEngine, RuntimeClockSource, RuntimeService, TrustedExtensionCatalog};
#[path = "../work_router/work_executor/native_tests.rs"]
mod executor_join;

struct NativeSource {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    setup: Value,
    catalog: TrustedExtensionCatalog,
    runtime: Arc<Mutex<RuntimeService>>,
}
impl NativeSource {
    fn new(coglet: &str, epoch: u64, action: Option<&Value>) -> Self {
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
            executor_join::configure(&mut setup, coglet);
        }
        setup["inputs"]["grants"] = json!(["intent.request"]);
        let budgets = json!({"compute_mode":"wamr-2.4.3-fast-cumulative-v1","compute":1_000_000,
            "memory_pages":2,"host_bytes":1_000_000,"wall_time_us":5_000_000,"max_events":16});
        setup["manifest"]["budgets"] = budgets.clone();
        setup["inputs"]["budgets"] = budgets.clone();
        let code = if let Some(action) = action {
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
        let mut engine = NativeEngine::new(code, &budgets, 16 * 1024 * 1024, 256 * 1024).unwrap();
        // A genuinely executed no-effect first step establishes this isolated
        // fixture's logical epoch, BEFORE the normal native clock anchor. No
        // test-only time hook, WAL rewrite or retained-anchor modification.
        let mut inputs = setup["inputs"].clone();
        inputs["logical_time"] = json!(epoch);
        let mut event = inputs["events"][0].clone();
        event["logical_time"] = json!(epoch);
        runtime.enqueue(event.clone()).unwrap();
        let first = runtime.run_next(&inputs, &mut engine).unwrap().unwrap();
        assert_eq!(first["journal"]["status"], "committed");
        assert!(first["journal"]["actions"].as_array().unwrap().is_empty());
        assert!(first["journal"]["usage"]["compute"].as_u64().unwrap() > 0);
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_service_real_native_emission_calibrates_both_clock_signs_and_refuses_reopen() {
    for (origin, executor, mode) in [
        (378_159_776_647, 105_118_250_710, "valid"),
        (105_118_250_710, 378_159_776_647, "valid"),
        (378_159_776_647, 105_118_250_710, "reopen"),
        (105_118_250_710, 378_159_776_647, "expired"),
    ] {
        let f = Fixture::new_with_lifetime(
            origin,
            if mode == "expired" {
                1_000_000
            } else {
                5_000_000
            },
        );
        let request = f.action["action"]["args"]["request"]
            .as_str()
            .unwrap()
            .to_owned();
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
        assert_eq!(
            routed["correlation_id"],
            f.action["action"]["correlation_id"]
        );
        assert_ne!(routed["correlation_id"], request);
        assert_eq!(routed["payload"], f.action["action"]["args"]);
        let mut original_action = f.action["action"].clone();
        original_action["deadline"] = original_action["args"]["deadline"].clone();
        let mut original = NativeSource::new(&f.link.origin, origin, Some(&original_action));
        let pin = RuntimeService::work_request_binding_pin(&original_action).unwrap();
        assert_eq!(pin, f.pin); // Outer translated Surface deadline differs.
        if mode == "reopen" {
            original.reopen();
        }
        let before_wal = std::fs::read(&original.path).unwrap();
        let executor = NativeSource::new(&f.link.executor, executor, None);
        let clock = RuntimeClockSource::bind(executor.runtime.clone()).unwrap();
        let a = super::peer_tests::endpoint(f.local_key.clone()).await;
        let b = super::peer_tests::endpoint(f.peer_key.clone()).await;
        let (socket, mut app) = UnixStream::pair().unwrap();
        let runtime = original.runtime.clone();
        let deadline = original_action["args"]["deadline"].as_u64().unwrap();
        let relay = std::thread::spawn(move || {
            let mut bytes = [0; 101];
            app.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            app.read_exact(&mut bytes).unwrap();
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
        });
        let peer_pin = PeerLinkPin {
            household: f.link.household.clone(),
            local_router: f.link.local_router.clone(),
            remote_router: f.link.remote_router.clone(),
            attending: f.link.local_router.clone(),
        };
        let service = Arc::new(Service {
            local: f.local,
            links: Arc::new(BTreeMap::from([(f.peer, peer_pin)])),
            router: PeeringRouter::new(
                f.local,
                Arc::new(Mutex::new(f.store)),
                Arc::new(|| Some(100)),
                Arc::new(|| true),
                PeeringLimits::default(),
            ),
            operations: Arc::new(tokio::sync::Semaphore::new(32)),
            driver: None,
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
        // Original metadata is obtained from the actual routed/dequeued Store
        // bytes, not injected out-of-band from the original guest fixture.
        let mut receiver = executor_join::receiver_route(&f.link, &routed);
        let candidate = receiver
            .store
            .work_executor_original(&receiver.witness, &request)
            .unwrap();
        assert_eq!(
            candidate["correlation_id"],
            original_action["correlation_id"]
        );
        let calibrated = clock
            .calibrate_work_request(&session, &"f".repeat(32), &candidate)
            .await;
        if mode != "valid" {
            assert!(calibrated.is_err(), "{mode}");
        } else {
            let proof = calibrated.unwrap();
            assert_eq!(proof.request_body(), &original_action["args"]);
            assert_eq!(
                proof.correlation(),
                original_action["correlation_id"].as_str().unwrap()
            );
            assert_eq!(proof.origin(), f.link.origin);
            assert_eq!(proof.binding_sha256(), pin);
            {
                let before = executor.runtime.lock().unwrap();
                let now = proof.check_current(&before).unwrap();
                let local = proof.deadline().local_deadline;
                assert!(now.logical_us() < local);
                assert!(local - now.logical_us() <= 5_000_000);
                assert_ne!(proof.request_body()["deadline"].as_u64().unwrap(), local);
            }
            // Another mutually enrolled connection to the SAME endpoint cannot
            // borrow the first connection's opaque native observation.
            let listener = a.clone();
            let accepted =
                tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
            let connection = b
                .connect(
                    iroh::EndpointAddr::new(a.id()).with_ip_addr(a.bound_sockets()[0]),
                    coglet_proto::peering::PEERING_ALPN,
                )
                .await
                .unwrap();
            let other = PeeringSession::new(connection, b.id()).unwrap();
            let other_serving = tokio::spawn(service.clone().serve(accepted.await.unwrap()));
            let other_client =
                tokio::spawn(other.clone().serve(Arc::new(super::peer_tests::Client)));
            other.enroll(json!({"method":"peer.enroll","correlation_id":"a".repeat(32),"household":f.link.household,
                "sender":f.link.remote_router,"receiver":f.link.local_router,"attending":f.link.local_router,"offer":{"versions":["0.3","0.1"]}})).await.unwrap();
            let until = Instant::now() + Duration::from_secs(3);
            while !other.is_mutually_enrolled() {
                assert!(Instant::now() < until);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(proof.is_current_for(&session));
            assert!(!proof.is_current_for(&other));
            executor_join::qualify(
                receiver,
                &executor.runtime,
                &executor.path,
                &f.link,
                &session,
                &other,
                proof.clone(),
            );
            other.revoke();
            other_serving.abort();
            other_client.abort();
            let before = executor.runtime.lock().unwrap();
            session.revoke();
            assert!(proof.check_current(&before).is_err());
        }
        assert_eq!(std::fs::read(&original.path).unwrap(), before_wal);
        relay.join().unwrap();
        session.revoke();
        serving.abort();
        client.abort();
        a.close().await;
        b.close().await;
    }
}
