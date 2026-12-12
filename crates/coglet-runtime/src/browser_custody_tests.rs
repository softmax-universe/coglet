//! Trusted-host component fixtures, not signing, compiled-consumer, native
//! enrollment, provider disclosure or portable crash-matrix qualification.
#[cfg(all(feature = "native-engine", feature = "private-ownership-foundation"))]
#[path = "../tests/support/browser_held_face.rs"]
mod held_face;
use super::*;
use crate::browser_work::BrowserBinding;
use coglet_types::browser_work::{BROWSER_PIN, INTENT_PIN};
#[path = "browser_router_session_tests.rs"]
mod installed_router_attachment;
#[path = "browser_private_tests.rs"]
mod private_authority;
#[path = "browser_provider_tests.rs"]
mod provider_disclosure;
fn event(source: &str, kind: &str, seq: u64, payload: Value) -> Value {
    json!({"source":source,"kind":kind,"seq":seq,"logical_time":seq+100,"payload":payload,"correlation_id":"d".repeat(32)})
}
struct Fixture {
    dir: tempfile::TempDir,
    setup: Value,
    catalog: crate::TrustedExtensionCatalog,
    service: RuntimeService,
    registration: BrowserRegistration,
    router: SurfaceSession,
    browser: SurfaceSession,
    assign: Value,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cases: Value =
            serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        let owner = format!("coglet:{}", iroh::SecretKey::from_bytes(&[10; 32]).public());
        let router_id = format!("surface:{}", "b".repeat(64));
        let adapter = format!("surface:{}", "c".repeat(64));
        let wasm = hex::decode(
            setup["initial_files"]["/code/bin/step.wasm"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let binding = BrowserBinding {
            role: "browser-work/v1".into(),
            browser_executor: owner.clone(),
            wasm_sha256: digest(&wasm),
            browser_adapter: adapter.clone(),
            intent_catalog_sha256: INTENT_PIN.into(),
            browser_catalog_sha256: BROWSER_PIN.into(),
            generation: 1,
        };
        let config = json!({"binding":binding,"router_source":router_id,"owner":format!("coglet:{}","e".repeat(64)),"origins":["https://example.com"]});
        let request = json!({"request":"1".repeat(32),"owner":config["owner"],"executor":owner,"turn":"2".repeat(32),"call":"3".repeat(32),"epoch":1,"deadline":1_000_000,"kind":"do","app":"browser","text":"open https://example.com/"});
        let assign = event(&router_id, "intent.assign", 1, request.clone());
        let intent_raw = include_bytes!("../../../spec/catalogs/intent.catalog.v2.json");
        let browser_raw =
            include_bytes!("../../../apps/softmax-mac/Resources/Catalogs/browser.catalog.v1.json");
        let catalog = crate::TrustedExtensionCatalog::compose(vec![
            crate::TrustedExtensionCatalog::from_pinned_bytes(intent_raw, INTENT_PIN).unwrap(),
            crate::TrustedExtensionCatalog::from_pinned_bytes(browser_raw, BROWSER_PIN).unwrap(),
        ])
        .unwrap();

        setup["manifest"]["id"] = json!(owner);
        setup["manifest"]["subscriptions"] = json!(["intent.assign", "browser.stopped"]);
        setup["initial_files"]
            .as_object_mut()
            .unwrap()
            .retain(|path, _| path.starts_with("/code/"));
        setup["initial_files"]["/code/browser-work/config.json"] =
            json!(hex::encode(serde_json::to_vec(&config).unwrap()));
        // Initial ABI fixture actions are real committed pending intents, not
        // claimed outputs from the compiled browser guest (tested separately).
        let action = |id: &str, op: &str, args: Value| json!({"id":id.repeat(32),"coglet":owner,"capability":op,"args":args,"deadline":1_000_000,"correlation_id":"d".repeat(32)});
        let mut complete = request.clone();
        for k in ["kind", "app", "text"] {
            complete.as_object_mut().unwrap().remove(k);
        }
        complete["status"] = json!("succeeded");
        complete["summary"] = json!(SUMMARY);
        setup["initial_actions"] = json!([
            action(
                "4",
                "browser.open",
                json!({"url":"https://example.com/","task_label":TASK_LABEL})
            ),
            action("5", "browser.keep", json!({"tab_id":9,"why":KEEP_REASON})),
            action("6", "intent.complete", complete)
        ]);
        setup["initial_effect_ids"]["actions"] =
            json!(["4".repeat(32), "5".repeat(32), "6".repeat(32)]);
        let scope = crate::execution::ReceiptScope {
            actor: "local".into(),
            ticket: None,
            method: "hub.install".into(),
        };
        let mut service = RuntimeService::open_for_install_with_catalog(
            &dir.path().join("wal"),
            &setup,
            128,
            catalog.clone(),
            (
                &json!({"live_commit":"0".repeat(40)}),
                &"f".repeat(32),
                &scope,
            ),
            None,
            &|| Ok(1),
        )
        .unwrap();
        let (_, revision, generation) = service.managed_patch_basis().unwrap();
        // Internal trusted-host observation. Actual public minting from signed
        // installation is tested in tests/support/browser_registration.rs.
        let registration = BrowserRegistration {
            binding: binding.clone(),
            revision,
            code_generation: generation,
            delegation_generation: 1,
            history_digest: digest(&cbor(&service.managed_code_history().unwrap()).unwrap()),
            router: iroh::SecretKey::from_bytes(&[11; 32]).public().to_string(),
            device: iroh::SecretKey::from_bytes(&[12; 32]).public().to_string(),
        };
        service.managed_start().unwrap();
        let router = crate::surface::browser_test_session(
            &router_id,
            &owner,
            intent_raw,
            INTENT_PIN,
            &[("intent.assign", "event"), ("intent.complete", "action")],
        );
        let browser = crate::surface::browser_test_session(
            &adapter,
            &owner,
            browser_raw,
            BROWSER_PIN,
            &[
                ("browser.open", "action"),
                ("browser.keep", "action"),
                ("browser.stopped", "event"),
            ],
        );
        service.record_surface_epoch(&router_id, 1).unwrap();
        service.record_surface_epoch(&adapter, 1).unwrap();
        Self {
            dir,
            setup,
            catalog,
            service,
            registration,
            router,
            browser,
            assign,
        }
    }
    fn approve(&mut self) {
        // Explicit ephemeral trusted-local fixture consent, not config authority.
        self.service
            .provision_browser_private_execution(
                &self.registration,
                &self.router,
                &self.browser,
                &self.assign,
                109,
            )
            .unwrap();
    }
    fn admit(&mut self) {
        self.service
            .install_browser_work_boundary(&self.registration)
            .unwrap();
        self.approve();
        self.service
            .admit_browser_work(
                &self.registration,
                &self.router,
                &self.browser,
                &self.assign,
                110,
            )
            .unwrap();
    }
    fn dispatch(
        &mut self,
        id: &str,
        now: u64,
    ) -> Result<crate::browser_work::BrowserDispatchAttempt> {
        self.service.prepare_browser_work_dispatch(
            &self.registration,
            &self.router,
            &self.browser,
            &"1".repeat(32),
            &id.repeat(32),
            now,
        )
    }
    fn receipt(&mut self, id: &str, seq: u64, result: Value, now: u64) {
        let body = json!({"id":id.repeat(32),"correlation_id":"d".repeat(32),"accepted":true});
        self.service
            .record_surface_accept(&self.browser, &body, now)
            .unwrap();
        let outcome = event(
            &self.registration.binding().browser_adapter,
            "action.outcome",
            seq,
            json!({"id":id.repeat(32),"correlation_id":"d".repeat(32),"status":"succeeded","result":result}),
        );
        self.service
            .record_surface_outcome(&self.browser, &outcome, now + 1)
            .unwrap();
    }
    fn open(&mut self) {
        self.dispatch("4", 120).unwrap();
        self.receipt("4",1,json!({"tab_id":9,"nav_seq":1,"url":"https://example.com/redirect?q=CANARY","title":"PRIVATE_CANARY","nodes":[],"truncated":false}),130);
    }
    fn consume(&mut self) {
        let mut context = self.setup["inputs"].clone();
        context["coglet"] = json!(self.registration.binding().browser_executor);
        context["logical_time"] = json!(170);
        let mut engine = crate::MockEngine::new(self.setup["guest_script"].clone());
        self.service
            .run_next(&context, &mut engine)
            .unwrap()
            .unwrap();
        assert!(!self.service.store.records().is_empty());
        let retained = serde_json::to_string(self.service.store.records()).unwrap();
        assert!(
            retained.contains("PRIVATE_CANARY")
                || retained.contains(&hex::encode("PRIVATE_CANARY")),
            "test must journal actual private snapshot bytes before asserting export refusal"
        );
    }
}
#[path = "browser_store_window_tests.rs"]
mod store_window_tests;

#[cfg(unix)]
mod native_permit_tests {
    use super::*;
    use crate::browser_work::{BrowserDispatchAttempt, BrowserDispatchWritePermit};
    pub(super) use std::{
        io::Read,
        os::unix::net::UnixStream,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        },
        task::Poll,
    };

    impl Fixture {
        pub(super) fn permit<'a>(
            &'a self,
            attempt: &mut BrowserDispatchAttempt,
        ) -> BrowserDispatchWritePermit<'a> {
            let Self {
                service,
                registration,
                router,
                browser,
                ..
            } = self;
            service
                .browser_dispatch_write_permit(registration, router, browser, attempt)
                .unwrap()
        }
    }
    pub(super) fn clock(service: &mut RuntimeService, epoch: &'static str) -> Arc<AtomicU64> {
        let kernel = Arc::new(AtomicU64::new(100));
        let sample = kernel.clone();
        service.test_clock_sample = Some(Arc::new(move || {
            Ok((epoch.into(), sample.load(Ordering::SeqCst)))
        }));
        service.supervised_now().unwrap();
        kernel
    }
    pub(super) fn socket<T>(
        attempt: &mut BrowserDispatchAttempt,
        gate: &crate::OutputGate,
        write: impl FnOnce(
            &mut crate::socket::BrowserWorkSocketWriter<'_>,
            &mut BrowserDispatchAttempt,
        ) -> T,
    ) -> (T, Vec<u8>) {
        let (mut stream, mut peer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let (mut inflight, mut poisoned) = (None, false);
        let result = write(
            &mut crate::socket::BrowserWorkSocketWriter::for_dispatch_test(
                &mut stream,
                gate,
                &mut inflight,
                &mut poisoned,
                attempt,
            ),
            attempt,
        );
        drop(stream);
        let mut received = Vec::new();
        peer.read_to_end(&mut received).unwrap();
        (result, received)
    }
    pub(super) fn gate() -> Arc<crate::OutputGate> {
        let gate = crate::OutputGate::new_closed();
        gate.enable().unwrap();
        gate
    }
}
#[cfg(unix)]
use native_permit_tests::*;
#[cfg(unix)]
#[test]
fn browser_original_deadlines_rechecked_after_physical_gate_wait() {
    for mode in ["live", "both", "work", "action", "clock_rollback"] {
        let mut f = Fixture::new();
        // Only the kernel sampler is injected; native authority still uses the
        // actual durable epoch, admission, retained dispatch and session grants.
        let kernel = clock(&mut f.service, "socket-fixture");
        f.admit();
        kernel.store(220, Ordering::SeqCst);
        let mut attempt = f.dispatch("4", 120).unwrap();
        // Normal admission requires equal deadlines. Separate the retained
        // records ONLY in this component test to detect dropping either final
        // check independently; no synthetic limit is passed to the writer.
        if let Some(deadline) = match mode {
            "work" => Some(2_000_000),
            "action" => Some(500_000),
            _ => None,
        } {
            f.service
                .state
                .dispatches
                .get_mut(&attempt.action)
                .unwrap()
                .intent["deadline"] = json!(deadline);
        }
        let permit = f.permit(&mut attempt);
        let gate = gate();
        let (started, entered) = std::sync::mpsc::channel();
        let (locked, held) = std::sync::mpsc::channel();
        let other = gate.clone();
        let sample = kernel.clone();
        let holder = std::thread::spawn(move || {
            let _guard = other.hold_browser_publication_for_test();
            locked.send(()).unwrap();
            entered
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap();
            // The publication mutex is still held when the original native
            // epoch crosses the retained logical deadline.
            sample.store(
                match mode {
                    "live" => 221,
                    "clock_rollback" => 99,
                    "action" => 500_100,
                    _ => 1_000_100,
                },
                Ordering::SeqCst,
            );
        });
        held.recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let (result, received) = socket(&mut attempt, &gate, |writer, attempt| {
            f.service
                .poll_browser_work_dispatch(
                    &f.registration,
                    &f.router,
                    &f.browser,
                    attempt,
                    120,
                    |bytes| {
                        started.send(()).unwrap();
                        writer.poll_write(&permit, bytes, &mut || Ok(()))
                    },
                )
                .unwrap()
        });
        holder.join().unwrap();
        if mode == "live" {
            assert!(matches!(result, Poll::Ready(Ok(true))));
        } else {
            assert!(
                matches!(result, Poll::Ready(Err(e)) if e.kind() == std::io::ErrorKind::PermissionDenied),
                "{mode}"
            );
        }
        if mode == "live" {
            assert_eq!(received, attempt.bytes);
        } else {
            assert!(received.is_empty(), "{mode}: expired bytes crossed syscall");
        }
        assert!(gate.is_open(), "refusal must not change global lease");
    }
}
#[cfg(unix)]
#[test]
fn browser_native_permit_identity_and_final_sample_grants() {
    for mode in [
        "request",
        "action",
        "instance",
        "cursor",
        "live",
        "grant_final_sample",
    ] {
        let mut f = Fixture::new();
        let armed = Arc::new(AtomicBool::new(false));
        let count = Arc::new(AtomicUsize::new(0));
        let (a, c) = (armed.clone(), count.clone());
        clock(&mut f.service, "permit-fixture");
        f.service.test_clock_sample = Some(Arc::new(move || {
            let expired = a.load(Ordering::SeqCst) && c.fetch_add(1, Ordering::SeqCst) != 0;
            let kernel = if expired { 820 } else { 220 };
            Ok(("permit-fixture".into(), kernel))
        }));
        f.service.supervised_now().unwrap();
        f.admit();
        let mut attempt = f.dispatch("4", 120).unwrap();
        if mode == "grant_final_sample" {
            crate::surface::browser_test_grant_expires(
                &mut f.browser,
                &f.registration.binding().browser_executor,
                500,
            );
        }
        // A partial suffix can match another original frame byte-for-byte. This
        // narrow fixture changes identity ONLY: no hash-collision assumption.
        attempt.written = attempt.bytes.len() - 1;
        let permit = f.permit(&mut attempt);
        let gate = gate();
        // Snapshot A's actual identity while the supplied B permit retains the
        // same suffix digest. Identity disagreement must deny before any write.
        let original_action = attempt.action.clone();
        match mode {
            "request" => attempt.request = "f".repeat(32),
            "action" => attempt.action = "f".repeat(32),
            "instance" => attempt.instance = "other-instance".into(),
            "cursor" => {
                attempt.bytes.insert(0, 0);
                attempt.written += 1;
            }
            _ => (),
        }
        if mode == "grant_final_sample" {
            armed.store(true, Ordering::SeqCst);
        }
        let (result, received) = socket(&mut attempt, &gate, |writer, attempt| {
            writer.poll_write(&permit, &attempt.bytes[attempt.written..], &mut || Ok(()))
        });
        if mode == "live" {
            assert!(matches!(result, Poll::Ready(Ok(1))));
            assert_eq!(received.len(), 1);
        } else {
            assert!(
                matches!(result, Poll::Ready(Err(e)) if e.kind() == std::io::ErrorKind::PermissionDenied),
                "{mode}"
            );
            assert!(received.is_empty(), "{mode}");
        }
        // Original dispatch remains unchanged in runtime; no synthetic effect.
        assert!(f.service.state.dispatches.contains_key(&original_action));
    }
}
#[cfg(unix)]
#[test]
fn browser_native_permit_keeps_exact_origin_fence_through_gate() {
    // Explicit initial-ABI component fixture, not compiled installed orchestration.
    for mode in [
        "live",
        "origin_grant_expired",
        "wrong_tuple",
        "retired_origin",
    ] {
        let mut f = Fixture::new();
        clock(&mut f.service, "executor-fixture").store(220, Ordering::SeqCst);
        f.admit();
        let mut attempt = f.dispatch("4", 120).unwrap();
        let request = f.assign["payload"].clone();
        let id = request["request"].as_str().unwrap();
        let owner = request["owner"].as_str().unwrap();
        let mut setup = f.setup.clone();
        setup["manifest"]["id"] = json!(owner);
        setup["manifest"]["subscriptions"] = json!(["intent.report"]);
        setup["initial_files"]
            .as_object_mut()
            .unwrap()
            .remove("/code/browser-work/config.json");
        setup["initial_files"]["/code/face/work.json"] = json!(hex::encode(
            serde_json::to_vec(&json!({
                "browser":f.registration.binding(), "router_source":f.router.surface(),
                "speech_source":f.browser.surface(), "catalog_sha256":INTENT_PIN,
            }))
            .unwrap()
        ));
        let mut intent = json!({"id":id, "coglet":owner, "capability":"intent.request", "args":request,
        "deadline":1_000_000, "correlation_id":"d".repeat(32)});
        if mode == "wrong_tuple" {
            intent["args"]["call"] = json!("f".repeat(32));
        }
        setup["initial_actions"] = json!([intent]);
        setup["initial_effect_ids"]["actions"] = json!([id]);
        let dir = tempfile::tempdir().unwrap();
        let scope = crate::execution::ReceiptScope {
            actor: "local".into(),
            ticket: None,
            method: "hub.install".into(),
        };
        let mut origin = RuntimeService::open_for_install_with_catalog(
            &dir.path().join("wal"),
            &setup,
            128,
            f.catalog.clone(),
            (
                &json!({"live_commit":"0".repeat(40)}),
                &"f".repeat(32),
                &scope,
            ),
            None,
            &|| Ok(1),
        )
        .unwrap();
        origin.managed_start().unwrap();
        let kernel = clock(&mut origin, "origin-fixture");
        kernel.store(220, Ordering::SeqCst);
        let mut router = crate::surface::browser_test_session(
            f.router.surface(),
            owner,
            include_bytes!("../../../spec/catalogs/intent.catalog.v2.json"),
            INTENT_PIN,
            &[("intent.request", "action"), ("intent.report", "event")],
        );
        if mode == "origin_grant_expired" {
            crate::surface::browser_test_grant_expires(&mut router, owner, 500);
        }
        origin.record_surface_epoch(router.surface(), 1).unwrap();
        origin.record_surface_epoch(f.browser.surface(), 1).unwrap();
        origin.prepare_dispatch(&router, id, 110).unwrap();
        if mode == "retired_origin" {
            origin.state.dispatches.get_mut(id).unwrap().stopped = true;
        }
        let permit = f.permit(&mut attempt).with_origin(&origin, &router);
        if matches!(mode, "wrong_tuple" | "retired_origin") {
            assert!(permit.is_err(), "{mode}");
            continue;
        }
        let permit = permit.unwrap();
        let gate = gate();
        let held_gate = gate.clone();
        let k = kernel.clone();
        let (entered, ready) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _held = held_gate.hold_browser_publication_for_test();
            entered.send(()).unwrap();
            wait.recv_timeout(std::time::Duration::from_secs(2))
                .unwrap();
            if mode == "origin_grant_expired" {
                k.store(820, Ordering::SeqCst);
            }
        });
        ready
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let (result, received) = socket(&mut attempt, &gate, |writer, attempt| {
            // The writer and exact original permit are ready while publication
            // is still excluded; only this actual write invocation releases it.
            release.send(()).unwrap();
            writer.poll_write(&permit, &attempt.bytes, &mut || Ok(()))
        });
        holder.join().unwrap();
        if mode == "live" {
            assert!(matches!(result, Poll::Ready(Ok(_))));
            assert_eq!(received, attempt.bytes);
        } else {
            assert!(
                matches!(result, Poll::Ready(Err(e)) if e.kind() == std::io::ErrorKind::PermissionDenied),
                "{mode}"
            );
            assert!(
                received.is_empty(),
                "{mode}: refused origin crossed syscall"
            );
        }
    }
}
fn assert_exports_refused(service: &RuntimeService) {
    assert!(service.records().is_empty());
    #[cfg(feature = "native-engine")]
    {
        let mut output = Vec::new();
        assert_eq!(
            service.export_journal(&mut output).unwrap_err(),
            "permission_denied"
        );
        assert!(output.is_empty(), "not even a prefix may escape");
    }
    let trace = json!("5".repeat(32));
    assert_eq!(
        service.export_segment(&trace).unwrap_err(),
        "permission_denied"
    );
    let called = std::cell::Cell::new(false);
    assert_eq!(
        service
            .guest_read_records(&trace, &|_, _| {
                called.set(true);
                Ok(())
            })
            .unwrap_err(),
        "permission_denied"
    );
    assert!(
        !called.get(),
        "unrelated archive authority cannot bypass containment"
    );
    #[cfg(feature = "native-engine")]
    {
        assert!(service.receipt_trace().unwrap().is_none());
        assert_eq!(
            service
                .export_guest_read_archive(&trace, &|_, _| Ok(()))
                .unwrap_err(),
            "permission_denied"
        );
    }
    #[cfg(feature = "device")]
    assert_eq!(
        service
            .private_step_export_gate("local", None, &"8".repeat(32))
            .unwrap_err(),
        "permission_denied"
    );
}
// Component-only Face result writer fixture: committed ABI intents and real
// authenticated request outcomes/report admissions, not a compiled Face claim.
struct ResultFixture {
    fixture: Fixture,
    router: SurfaceSession,
    speech: SurfaceSession,
    request: Value,
}
impl ResultFixture {
    fn new(status: &str, value: Value) -> Self {
        Self::new_at_boundary(status, value, true)
    }
    fn new_at_boundary(status: &str, value: Value, prepared: bool) -> Self {
        Self::new_with_call(status, value, prepared, &"3".repeat(32))
    }
    fn new_with_call(status: &str, value: Value, prepared: bool, call: &str) -> Self {
        let mut f = Fixture::new();
        let mut setup = f.setup.clone();
        let owner = setup["manifest"]["id"].as_str().unwrap().to_owned();
        let mut binding = f.registration.binding().clone();
        binding.browser_executor = format!("coglet:{}", "e".repeat(64));
        let mut request = f.assign["payload"].clone();
        request["call"] = json!(call);
        request["owner"] = json!(owner);
        request["executor"] = json!(binding.browser_executor);
        request["deadline"] = json!(1000);
        setup["manifest"]["subscriptions"] = json!(["intent.report"]);
        setup["initial_files"]
            .as_object_mut()
            .unwrap()
            .remove("/code/browser-work/config.json");
        setup["initial_files"]["/code/face/work.json"] = json!(hex::encode(
            serde_json::to_vec(&json!({"browser":binding,"router_source":f.router.surface(),"speech_source":f.browser.surface(),"catalog_sha256":INTENT_PIN})).unwrap()
        ));
        setup["initial_actions"] = json!([
            {"id":request["request"],"coglet":owner,"capability":"intent.request","args":request,"deadline":1000,"correlation_id":"d".repeat(32)},
            {"id":"7".repeat(32),"coglet":owner,"capability":"speech.work_result","args":{"turn":request["turn"],"call":request["call"],"epoch":request["epoch"],"status":status,"value":value},"deadline":2000,"correlation_id":"d".repeat(32)}
        ]);
        setup["initial_effect_ids"]["actions"] = json!([request["request"], "7".repeat(32)]);
        let scope = crate::execution::ReceiptScope {
            actor: "local".into(),
            ticket: None,
            method: "hub.install".into(),
        };
        f.service = RuntimeService::open_for_install_with_catalog(
            &f.dir.path().join("face-wal"),
            &setup,
            128,
            f.catalog.clone(),
            (
                &json!({"live_commit":"0".repeat(40)}),
                &"f".repeat(32),
                &scope,
            ),
            None,
            &|| Ok(1),
        )
        .unwrap();
        f.service.managed_start().unwrap();
        let raw = include_bytes!("../../../spec/catalogs/intent.catalog.v2.json");
        let router = crate::surface::browser_test_session(
            f.router.surface(),
            &owner,
            raw,
            INTENT_PIN,
            &[("intent.request", "action"), ("intent.report", "event")],
        );
        let speech = crate::surface::browser_test_session(
            f.browser.surface(),
            &owner,
            raw,
            INTENT_PIN,
            &[
                ("speech.work_result", "action"),
                ("speech.start", "event"),
                ("speech.work_done", "event"),
                ("speech.work_intent", "event"),
            ],
        );
        f.service.record_surface_epoch(router.surface(), 1).unwrap();
        f.service.record_surface_epoch(speech.surface(), 1).unwrap();
        if prepared {
            f.service
                .prepare_dispatch(&router, request["request"].as_str().unwrap(), 110)
                .unwrap();
        }
        f.setup = setup;
        Self {
            fixture: f,
            router,
            speech,
            request,
        }
    }
    fn outcome(&mut self, status: &str, error: Value) {
        self.fixture.service.record_surface_accept(
            &self.router,
            &json!({"id":self.request["request"],"correlation_id":"d".repeat(32),"accepted":true}),
            119,
        ).unwrap();
        let e = event(
            self.router.surface(),
            "action.outcome",
            1,
            json!({"id":self.request["request"],"correlation_id":"d".repeat(32),"status":status,"error":error}),
        );
        self.fixture
            .service
            .record_surface_outcome(&self.router, &e, 120)
            .unwrap();
    }
    fn report(&mut self) {
        let mut report = self.request.clone();
        for k in ["app", "kind", "text"] {
            report.as_object_mut().unwrap().remove(k);
        }
        report["status"] = json!("succeeded");
        report["summary"] = json!(SUMMARY);
        let e = event(self.router.surface(), "intent.report", 1, report);
        self.fixture
            .service
            .admit_browser_report(&self.router, &e, 999)
            .unwrap();
        assert!(
            self.fixture
                .service
                .browser_report_receipt(self.request["request"].as_str().unwrap())
                .is_ok()
        );
    }
    fn prepare(&mut self, now: u64) -> Result<crate::browser_work::BrowserResultAttempt> {
        self.fixture.service.prepare_browser_result_dispatch(
            &self.speech,
            self.request["request"].as_str().unwrap(),
            &"7".repeat(32),
            now,
        )
    }
    fn send(&mut self, now: u64) -> Value {
        use std::task::Poll;
        let mut attempt = self.prepare(now).unwrap();
        let mut sent = Vec::new();
        let done = self
            .fixture
            .service
            .poll_browser_result_dispatch(&self.speech, &mut attempt, now, |bytes| {
                sent.extend_from_slice(bytes);
                Poll::Ready(Ok(bytes.len()))
            })
            .unwrap();
        assert!(matches!(done, Poll::Ready(Ok(true))));
        let message: Value = coglet_types::decode("surface-message", &sent[4..])
            .unwrap()
            .deserialized()
            .unwrap();
        assert_eq!(
            message["body"]["action"]["args"]["turn"],
            self.request["turn"]
        );
        assert_eq!(
            message["body"]["action"]["args"]["call"],
            self.request["call"]
        );
        assert_eq!(
            message["body"]["action"]["args"]["epoch"],
            self.request["epoch"]
        );
        assert!(
            self.prepare(now).is_err(),
            "no second original-call dispatch"
        );
        message
    }
}
fn fixed_timeout() -> Value {
    json!({"code":"deadline_exceeded","message":"work deadline elapsed; effect unknown","retryable":false,"details":{"effect":"unknown"}})
}
fn fixed_admission_failure() -> Value {
    json!({"code":"unavailable","message":"Browser work did not complete.","retryable":false,"details":{"effect":"unknown"}})
}
#[test]
fn browser_speech_fences_before_unresolved_observation_backpressure() {
    for kind in ["speech.start", "speech.work_done", "speech.work_intent"] {
        let mut f =
            ResultFixture::new("succeeded", json!({"status":"succeeded","summary":SUMMARY}));
        #[cfg(feature = "private-ownership-foundation")]
        f.fixture
            .service
            .private_provision_owner(
                f.speech.surface(),
                vec![
                    "speech.start".into(),
                    "speech.work_done".into(),
                    "speech.work_intent".into(),
                ],
                Default::default(),
            )
            .unwrap();
        f.report();
        let mut cursor = f.prepare(999).unwrap();
        let payload = match kind {
            "speech.start" => json!({"utterance":"a".repeat(32),"position_ms":0}),
            "speech.work_done" => {
                json!({"turn":f.request["turn"],"call":f.request["call"],"epoch":1,"status":"cancelled","value":{"code":"cancelled","message":"Cancelled.","retryable":false}})
            }
            _ => {
                json!({"turn":"4".repeat(32),"call":"5".repeat(32),"epoch":2,"name":"face.do","arguments":{"app":"browser","request":"open https://example.com/"}})
            }
        };
        let frame = event(f.speech.surface(), kind, 1, payload);
        let highwater = f.fixture.service.state.surface_sequences.clone();
        f.fixture.service.state.runtime.unresolved_attempt =
            Some(json!({"events":[],"boundary":[]}));
        assert!(
            f.fixture
                .service
                .record_surface_event(&f.speech, &frame, 999)
                .is_err()
        );
        assert!(
            f.fixture
                .service
                .state
                .browser_custody
                .retired_reports
                .contains(f.request["request"].as_str().unwrap()),
            "{kind} fences before backpressure"
        );
        assert_eq!(f.fixture.service.state.surface_sequences, highwater);
        assert!(
            f.fixture
                .service
                .poll_browser_result_dispatch(&f.speech, &mut cursor, 999, |_| panic!(
                    "lifecycle event must prevent publication before guest resolves"
                ))
                .is_err()
        );
        f.fixture.service.state.runtime.unresolved_attempt = None;
        f.fixture
            .service
            .record_surface_event(&f.speech, &frame, 999)
            .unwrap();
        assert_eq!(
            f.fixture.service.state.surface_sequences[f.speech.surface()].0,
            1
        );
    }
}
#[test]
fn browser_stop_fences_before_unresolved_observation_backpressure() {
    let mut f = Fixture::new();
    f.admit();
    f.open();
    let id = "1".repeat(32);
    let highwater = f.service.state.surface_sequences.clone();
    let queue = serde_json::to_value(&f.service.state.router).unwrap();
    // Model the durable unresolved boundary, not a compiled/native entry proof.
    f.service.state.runtime.unresolved_attempt = Some(json!({"events":[],"boundary":[]}));
    let stopped = event(
        f.browser.surface(),
        "browser.stopped",
        2,
        json!({"reason":"user_toolbar_stop"}),
    );
    assert!(
        f.service
            .record_surface_event(&f.browser, &stopped, 140)
            .is_err()
    );
    assert!(f.service.state.browser_custody.work[&id].fenced);
    assert_eq!(f.service.state.surface_sequences, highwater);
    assert_eq!(
        serde_json::to_value(&f.service.state.router).unwrap(),
        queue
    );
    assert!(f.service.state.runtime.unresolved_attempt.is_some());
    assert!(
        f.dispatch("5", 141).is_err(),
        "keep cannot begin while Stop awaits guest reconciliation"
    );
    f.service.state.runtime.unresolved_attempt = None;
    f.service
        .record_surface_event(&f.browser, &stopped, 142)
        .unwrap();
    assert_eq!(f.service.state.surface_sequences[f.browser.surface()].0, 2);
    assert!(f.service.state.browser_custody.work[&id].fenced);
}
#[test]
fn browser_origin_restart_retires_unprepared_and_prepared_requests_before_first_report() {
    for prepared in [false, true] {
        let f = ResultFixture::new_at_boundary(
            "succeeded",
            json!({"status":"succeeded","summary":SUMMARY}),
            prepared,
        );
        let wal = f.fixture.dir.path().join("face-wal");
        drop(f.fixture.service);
        let mut reopened =
            RuntimeService::open_with_catalog(&wal, &f.fixture.setup, 128, f.fixture.catalog)
                .unwrap();
        reopened.managed_start().unwrap();
        let id = f.request["request"].as_str().unwrap();
        assert!(reopened.state.browser_custody.retired_reports.contains(id));
        // Probe-only negotiated sessions retain the original epochs, unlike a
        // live attached reconnect (which independently requires a newer epoch).
        assert_eq!(f.router.grant_epoch(), 1);
        assert!(reopened.prepare_dispatch(&f.router, id, 130).is_err());
        let mut report = f.request.clone();
        for key in ["app", "kind", "text"] {
            report.as_object_mut().unwrap().remove(key);
        }
        report["status"] = json!("succeeded");
        report["summary"] = json!(SUMMARY);
        let event = event(f.router.surface(), "intent.report", 1, report);
        assert!(
            reopened
                .admit_browser_report(&f.router, &event, 130)
                .is_err()
        );
        assert!(reopened.browser_report_receipt(id).is_err());
    }
}
#[test]
fn browser_result_disclosure_refusal_is_before_reservation_only_and_burns_success() {
    let success = json!({"status":"succeeded","summary":SUMMARY});
    let mut f = ResultFixture::new("succeeded", success.clone());
    f.report();
    let request = f.request["request"].as_str().unwrap();
    let action = "7".repeat(32);
    let before = serde_json::to_value(&f.fixture.service.state).unwrap();
    f.fixture.service.store.before_commit = Some(Box::new(|| {
        panic!("injected public failure refusal WAL failure")
    }));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f
            .fixture
            .service
            .reject_browser_result_disclosure(&f.speech, request, &action, 999)))
        .is_err()
    );
    assert_eq!(
        serde_json::to_value(&f.fixture.service.state).unwrap(),
        before
    );
    f.fixture.service.store.before_commit = None;
    f.fixture
        .service
        .reject_browser_result_disclosure(&f.speech, request, &action, 999)
        .unwrap();
    assert!(
        f.fixture
            .service
            .reject_browser_result_disclosure(&f.speech, request, &action, 999)
            .is_err()
    );
    assert!(
        f.prepare(999).is_err(),
        "denied success cannot be resurrected"
    );
    let mut f = ResultFixture::new("succeeded", success);
    f.report();
    let mut attempt = f.prepare(999).unwrap();
    assert!(
        f.fixture
            .service
            .reject_browser_result_disclosure(
                &f.speech,
                f.request["request"].as_str().unwrap(),
                &action,
                999
            )
            .is_err(),
        "a reserved/possibly started frame cannot receive another result"
    );
    f.fixture
        .service
        .state
        .browser_custody
        .retired_reports
        .insert(f.request["request"].as_str().unwrap().into());
    assert!(
        f.fixture
            .service
            .poll_browser_result_dispatch(&f.speech, &mut attempt, 999, |_| panic!(
                "fenced original result"
            ))
            .is_err()
    );
}
#[test]
fn browser_result_failed_admission_releases_only_exact_sanitized_error() {
    let mut f = ResultFixture::new("failed", fixed_admission_failure());
    assert!(
        f.prepare(130).is_err(),
        "guest failure without authenticated outcome"
    );
    let private = json!({"code":"unavailable","message":"PRIVATE_CANARY https://example.com/private","retryable":true,"details":{"effect":"unknown"}});
    f.outcome("failed", private);
    let message = f.send(130);
    assert_eq!(
        message["body"]["action"]["args"]["value"],
        fixed_admission_failure()
    );
    assert!(!message.to_string().contains("PRIVATE_CANARY"));
    assert!(!message.to_string().contains("https://"));
}
#[test]
fn browser_result_failed_admission_without_unknown_details_preserves_code() {
    let value = json!({"code":"permission_denied","message":"Browser work did not complete.","retryable":false});
    let mut f = ResultFixture::new("failed", value.clone());
    f.outcome(
        "failed",
        json!({"code":"permission_denied","message":"PRIVATE_CANARY","retryable":true}),
    );
    assert_eq!(f.send(130)["body"]["action"]["args"]["value"], value);
}
#[test]
fn browser_result_failed_admission_refuses_error_injection() {
    let private = json!({"code":"unavailable","message":"PRIVATE_CANARY","retryable":true,"details":{"effect":"unknown"}});
    for (label, status, value) in [
        ("raw error", "failed", private.clone()),
        (
            "different code",
            "failed",
            json!({"code":"internal","message":"Browser work did not complete.","retryable":false,"details":{"effect":"unknown"}}),
        ),
        (
            "missing unknown effect",
            "failed",
            json!({"code":"unavailable","message":"Browser work did not complete.","retryable":false}),
        ),
        (
            "retryable",
            "failed",
            json!({"code":"unavailable","message":"Browser work did not complete.","retryable":true,"details":{"effect":"unknown"}}),
        ),
        (
            "success",
            "succeeded",
            json!({"status":"succeeded","summary":SUMMARY}),
        ),
    ] {
        let mut f = ResultFixture::new(status, value);
        f.outcome("failed", private.clone());
        assert!(f.prepare(130).is_err(), "{label}");
    }
}
#[test]
fn browser_result_failed_admission_cannot_export_arbitrary_error_details() {
    let private = json!({"code":"unavailable","message":"private","retryable":true,"details":{"url":"PRIVATE_CANARY"}});
    let mut redacted = private.clone();
    redacted["message"] = json!("Browser work did not complete.");
    redacted["retryable"] = json!(false);
    let mut f = ResultFixture::new("failed", redacted);
    f.outcome("failed", private);
    assert!(
        f.prepare(130).is_err(),
        "Face rejects details other than exact unknown effect"
    );
}
#[test]
fn browser_result_queued_report_at_deadline_allows_only_fixed_unknown_timeout() {
    for now in [1000, 1001] {
        let mut f = ResultFixture::new("failed", fixed_timeout());
        f.report();
        let message = f.send(now);
        assert_eq!(message["body"]["action"]["args"]["value"], fixed_timeout());
    }
    let mut early = ResultFixture::new("failed", fixed_timeout());
    assert!(
        early.prepare(999).is_err(),
        "timeout cannot renew original deadline"
    );
    let mut no_report = ResultFixture::new("failed", fixed_timeout());
    no_report.send(1000);
}
#[test]
fn browser_result_success_requires_exact_minimal_value_and_success_report_digest() {
    let success = json!({"status":"succeeded","summary":SUMMARY});
    let mut f = ResultFixture::new("succeeded", success.clone());
    f.report();
    let request = f.request["request"].as_str().unwrap();
    f.fixture
        .service
        .state
        .browser_custody
        .reports
        .get_mut(request)
        .unwrap()
        .report_sha256 = "0".repeat(64);
    assert!(
        f.prepare(999).is_err(),
        "a failed/different retained report cannot join success"
    );
    for value in [
        json!({"status":"succeeded","summary":"PRIVATE_CANARY"}),
        json!({"status":"succeeded","summary":SUMMARY,"url":"PRIVATE_CANARY"}),
    ] {
        let mut f = ResultFixture::new("succeeded", value);
        f.report();
        assert!(f.prepare(999).is_err());
    }
    let mut f = ResultFixture::new(
        "failed",
        json!({"code":"unavailable","message":"PRIVATE_CANARY","retryable":false}),
    );
    f.report();
    assert!(
        f.prepare(999).is_err(),
        "retained report does not permit raw failure export"
    );
}
#[test]
fn browser_result_queued_success_expires_at_original_deadline_and_each_poll() {
    let success = json!({"status":"succeeded","summary":SUMMARY});
    let mut f = ResultFixture::new("succeeded", success.clone());
    f.report();
    assert!(f.prepare(1000).is_err());
    assert!(f.prepare(1001).is_err());
    let mut f = ResultFixture::new("succeeded", success);
    f.report();
    let mut attempt = f.prepare(999).unwrap();
    assert!(
        f.fixture
            .service
            .poll_browser_result_dispatch(&f.speech, &mut attempt, 1000, |_| panic!(
                "late success cannot reach socket"
            ),)
            .is_err()
    );
}
#[test]
fn browser_result_failure_exceptions_preserve_current_authority_fences() {
    for report in [false, true] {
        for fence in [
            "stopped",
            "retired",
            "speech epoch",
            "router epoch",
            "config",
            "grant",
        ] {
            let mut f = ResultFixture::new(
                "failed",
                if report {
                    fixed_timeout()
                } else {
                    fixed_admission_failure()
                },
            );
            if report {
                f.report();
            } else {
                f.outcome("failed", json!({"code":"unavailable","message":"private","retryable":true,"details":{"effect":"unknown"}}));
            }
            let now = if report { 1000 } else { 130 };
            let mut attempt = f.prepare(now).unwrap();
            let id = f.request["request"].as_str().unwrap().to_owned();
            match fence {
                "stopped" => {
                    f.fixture
                        .service
                        .state
                        .dispatches
                        .get_mut(&id)
                        .unwrap()
                        .stopped = true
                }
                "retired" => {
                    f.fixture
                        .service
                        .state
                        .browser_custody
                        .retired_reports
                        .insert(id);
                }
                "speech epoch" => {
                    f.fixture
                        .service
                        .state
                        .surface_epochs
                        .insert(f.speech.surface().into(), 2);
                }
                "router epoch" => {
                    f.fixture
                        .service
                        .state
                        .surface_epochs
                        .insert(f.router.surface().into(), 2);
                }
                "config" => {
                    let mut files = f.fixture.service.state.runtime.files.files().clone();
                    files.remove("/code/face/work.json");
                    f.fixture.service.state.runtime.files =
                        crate::filesystem::Snapshot::new(files).unwrap();
                }
                "grant" => {
                    f.speech = crate::surface::browser_test_session(
                        f.speech.surface(),
                        f.fixture.setup["manifest"]["id"].as_str().unwrap(),
                        include_bytes!("../../../spec/catalogs/intent.catalog.v2.json"),
                        INTENT_PIN,
                        &[],
                    );
                }
                _ => unreachable!(),
            }
            assert!(
                f.fixture
                    .service
                    .poll_browser_result_dispatch(&f.speech, &mut attempt, now, |_| panic!(
                        "fence must precede socket poll"
                    ),)
                    .is_err(),
                "{report}/{fence}"
            );
        }
    }
}
#[test]
fn browser_assignment_receiver_queue_and_custody_are_one_commit() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let mut f = Fixture::new();
    f.service
        .install_browser_work_boundary(&f.registration)
        .unwrap();
    f.approve();
    let commits = Arc::new(AtomicUsize::new(0));
    let count = commits.clone();
    f.service.store.before_commit = Some(Box::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    }));
    f.service
        .admit_browser_work(&f.registration, &f.router, &f.browser, &f.assign, 110)
        .unwrap();
    assert_eq!(
        commits.load(Ordering::SeqCst),
        1,
        "queue and entry custody cannot have a crash gap"
    );
    let retained = f.service.store.state().unwrap();
    assert!(retained["browser_custody"]["work"]["1".repeat(32)].is_object());
    assert!(
        f.service
            .state
            .router
            .entries()
            .any(|(_, event)| event == &f.assign)
    );
    assert_eq!(
        f.service.state.surface_sequences.get(f.router.surface()),
        Some(&(1, 101))
    );
    f.service.store.before_commit = None;
    let wal = f.dir.path().join("wal");
    drop(f.service);
    let reopened = RuntimeService::open_with_catalog(&wal, &f.setup, 128, f.catalog).unwrap();
    assert!(
        reopened
            .state
            .browser_custody
            .work
            .contains_key(&"1".repeat(32))
    );
    let ack = reopened
        .browser_assignment_receipt(&"1".repeat(32))
        .unwrap();
    assert_eq!(ack.event_sha256(), digest(&cbor(&f.assign).unwrap()));
    assert_eq!(ack.binding(), f.registration.binding());
    assert!(
        reopened.state.router.entries().next().is_none(),
        "restart purges old-epoch delivery rather than resurrecting it"
    );
    assert!(
        reopened
            .browser_work_readiness(&f.registration, &f.router, &f.browser, &"1".repeat(32), 120)
            .is_err(),
        "retained custody is not a new execution permit"
    );
}
#[test]
fn browser_report_before_commit_failure_keeps_queue_highwater_and_ack_atomic() {
    // Component WAL fault control ONLY. No executor outcome is injected and no
    // compiled/provider qualification is claimed by these initial fixture intents.
    let f = Fixture::new();
    let mut setup = f.setup.clone();
    let owner = setup["manifest"]["id"].as_str().unwrap().to_owned();
    let router_id = f.router.surface();
    let speech_id = f.browser.surface();
    let mut binding = f.registration.binding().clone();
    binding.browser_executor = format!("coglet:{}", "e".repeat(64));
    let mut request = f.assign["payload"].clone();
    request["owner"] = json!(owner);
    request["executor"] = json!(binding.browser_executor);
    let id = request["request"].as_str().unwrap();
    let intent = json!({"id":id,"coglet":owner,"capability":"intent.request","args":request,"deadline":1_000_000,"correlation_id":"d".repeat(32)});
    setup["manifest"]["subscriptions"] = json!(["intent.report"]);
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .remove("/code/browser-work/config.json");
    setup["initial_files"]["/code/face/work.json"] = json!(hex::encode(serde_json::to_vec(&json!({"browser":binding,"router_source":router_id,"speech_source":speech_id,"catalog_sha256":INTENT_PIN})).unwrap()));
    setup["initial_actions"] = json!([intent]);
    setup["initial_effect_ids"]["actions"] = json!([id]);
    let dir = tempfile::tempdir().unwrap();
    let scope = crate::execution::ReceiptScope {
        actor: "local".into(),
        ticket: None,
        method: "hub.install".into(),
    };
    let mut service = RuntimeService::open_for_install_with_catalog(
        &dir.path().join("wal"),
        &setup,
        128,
        f.catalog.clone(),
        (
            &json!({"live_commit":"0".repeat(40)}),
            &"f".repeat(32),
            &scope,
        ),
        None,
        &|| Ok(1),
    )
    .unwrap();
    service.managed_start().unwrap();
    let router = crate::surface::browser_test_session(
        router_id,
        &owner,
        include_bytes!("../../../spec/catalogs/intent.catalog.v2.json"),
        INTENT_PIN,
        &[("intent.request", "action"), ("intent.report", "event")],
    );
    service.record_surface_epoch(router_id, 1).unwrap();
    service.record_surface_epoch(speech_id, 1).unwrap();
    service.prepare_dispatch(&router, id, 110).unwrap();
    let mut report = request.clone();
    for k in ["app", "kind", "text"] {
        report.as_object_mut().unwrap().remove(k);
    }
    report["status"] = json!("failed");
    report["summary"] = json!("");
    report["error"] = json!({"code":"unavailable","message":"Unavailable.","retryable":false});
    let event = event(router_id, "intent.report", 1, report);
    let before = serde_json::to_value(&service.state).unwrap();
    service.store.before_commit = Some(Box::new(|| panic!("injected report receiver WAL failure")));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || service.admit_browser_report(&router, &event, 120)
        ))
        .is_err()
    );
    assert_eq!(serde_json::to_value(&service.state).unwrap(), before);
    assert_eq!(service.store.state().unwrap(), &before);
    assert!(service.browser_report_receipt(id).is_err());
    service.store.before_commit = None;
    service.admit_browser_report(&router, &event, 120).unwrap();
    assert!(service.browser_report_receipt(id).is_ok());
    assert_eq!(
        service
            .state
            .router
            .entries()
            .filter(|(_, e)| *e == event)
            .count(),
        1
    );
    service.admit_browser_report(&router, &event, 121).unwrap();
    assert_eq!(
        service
            .state
            .router
            .entries()
            .filter(|(_, e)| *e == event)
            .count(),
        1
    );
}
#[test]
fn browser_assignment_before_commit_failure_leaves_no_receiver_admission() {
    let mut f = Fixture::new();
    f.service
        .install_browser_work_boundary(&f.registration)
        .unwrap();
    f.approve();
    let before = serde_json::to_value(&f.service.state).unwrap();
    f.service.store.before_commit =
        Some(Box::new(|| panic!("injected before receiver WAL commit")));
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        f.service
            .admit_browser_work(&f.registration, &f.router, &f.browser, &f.assign, 110)
    }));
    assert!(failed.is_err());
    assert_eq!(serde_json::to_value(&f.service.state).unwrap(), before);
    assert_eq!(f.service.store.state().unwrap(), &before);
    f.service.store.before_commit = None;
    // The identical source sequence remains admissible: no stranded high-water.
    f.service
        .admit_browser_work(&f.registration, &f.router, &f.browser, &f.assign, 110)
        .unwrap();
    assert!(
        f.service
            .state
            .browser_custody
            .work
            .contains_key(&"1".repeat(32))
    );
}
#[test]
fn browser_assignment_historical_custody_without_tombstone_is_not_an_ack() {
    let mut f = Fixture::new();
    f.admit();
    f.service
        .state
        .browser_custody
        .work
        .get_mut(&"1".repeat(32))
        .unwrap()
        .assignment_receipt = None;
    assert!(
        f.service
            .browser_assignment_receipt(&"1".repeat(32))
            .is_err()
    );
}
#[test]
fn browser_assignment_without_receiver_subscription_is_not_acknowledged() {
    let mut f = Fixture::new();
    f.service
        .install_browser_work_boundary(&f.registration)
        .unwrap();
    f.service.state.runtime.manifest["subscriptions"] = json!([]);
    let before = serde_json::to_value(&f.service.state).unwrap();
    assert!(
        f.service
            .admit_browser_work(&f.registration, &f.router, &f.browser, &f.assign, 110)
            .is_err()
    );
    assert_eq!(serde_json::to_value(&f.service.state).unwrap(), before);
    assert!(
        !f.service
            .state
            .browser_custody
            .work
            .contains_key(&"1".repeat(32))
    );
}
#[test]
fn browser_custody_sticky_export_refusal_covers_consumed_history_and_reopen() {
    let mut f = Fixture::new();
    // Control: the native journal API accepts an ordinary service before containment.
    #[cfg(feature = "native-engine")]
    {
        let mut ordinary = Vec::new();
        f.service.export_journal(&mut ordinary).unwrap();
    }
    f.admit();
    f.open();
    f.consume();
    assert_exports_refused(&f.service);
    let wal = f.dir.path().join("wal");
    drop(f.service);
    let reopened = RuntimeService::open_with_catalog(&wal, &f.setup, 128, f.catalog).unwrap();
    assert_exports_refused(&reopened);
}
#[test]
fn browser_custody_fenced_work_has_audit_but_no_current_publication_authority() {
    let mut f = Fixture::new();
    f.admit();
    f.open();
    f.dispatch("5", 140).unwrap();
    f.receipt("5", 2, json!({}), 150);
    let id = "1".repeat(32);
    assert_eq!(
        f.service
            .browser_work_readiness(&f.registration, &f.router, &f.browser, &id, 160)
            .unwrap()
            .request(),
        Some(id.as_str())
    );
    assert_eq!(
        f.service
            .browser_execution_readiness(&f.registration, &f.router, &f.browser, 160)
            .unwrap()
            .request(),
        None
    );
    f.service.fence_browser_work(&id).unwrap();
    assert!(
        f.service
            .browser_execution_readiness(&f.registration, &f.router, &f.browser, 160)
            .is_ok()
    );
    assert!(
        f.service
            .browser_work_readiness(&f.registration, &f.router, &f.browser, &id, 160)
            .is_err()
    );
    assert!(
        f.service
            .browser_joined_evidence(&f.registration, &id, 160)
            .is_ok(),
        "audit remains available without a publication lease"
    );
    assert!(f.dispatch("6", 160).is_err());
}
#[test]
fn browser_custody_poll_attempt_is_monotone_fenced_and_cannot_survive_reopen() {
    use std::task::Poll;
    let mut f = Fixture::new();
    f.admit();
    let mut attempt = f.dispatch("4", 120).unwrap();
    let original = attempt.bytes.clone(); // trusted-test-only oracle, not public API
    let mut sent = Vec::new();
    let mut poll =
        |s: &RuntimeService, a: &mut crate::browser_work::BrowserDispatchAttempt, n: usize| {
            s.poll_browser_work_dispatch(&f.registration, &f.router, &f.browser, a, 125, |bytes| {
                let n = n.min(bytes.len());
                sent.extend_from_slice(&bytes[..n]);
                Poll::Ready(Ok(n))
            })
        };
    assert!(matches!(
        poll(&f.service, &mut attempt, 7).unwrap(),
        Poll::Ready(Ok(false))
    ));
    assert!(matches!(
        poll(&f.service, &mut attempt, usize::MAX).unwrap(),
        Poll::Ready(Ok(true))
    ));
    assert_eq!(sent, original);
    assert!(
        f.service
            .poll_browser_work_dispatch(
                &f.registration,
                &f.router,
                &f.browser,
                &mut attempt,
                126,
                |_| panic!("finished attempt cannot poll")
            )
            .is_err()
    );
    assert!(f.dispatch("4", 126).is_err());

    let mut f = Fixture::new();
    f.admit();
    let mut attempt = f.dispatch("4", 120).unwrap();
    assert!(matches!(
        f.service
            .poll_browser_work_dispatch(
                &f.registration,
                &f.router,
                &f.browser,
                &mut attempt,
                125,
                |_| Poll::Pending
            )
            .unwrap(),
        Poll::Pending
    ));
    let wal = f.dir.path().join("wal");
    drop(f.service);
    let reopened = RuntimeService::open_with_catalog(&wal, &f.setup, 128, f.catalog).unwrap();
    assert!(
        reopened
            .poll_browser_work_dispatch(
                &f.registration,
                &f.router,
                &f.browser,
                &mut attempt,
                126,
                |_| panic!("reopen cannot resume unknown attempt")
            )
            .is_err()
    );
}
#[test]
fn browser_custody_pending_poll_rechecks_fence_before_transport() {
    use std::task::Poll;
    let mut f = Fixture::new();
    f.admit();
    let mut attempt = f.dispatch("4", 120).unwrap();
    assert!(matches!(
        f.service
            .poll_browser_work_dispatch(
                &f.registration,
                &f.router,
                &f.browser,
                &mut attempt,
                125,
                |_| Poll::Ready(Ok(7))
            )
            .unwrap(),
        Poll::Ready(Ok(false))
    ));
    f.service.fence_browser_work(&"1".repeat(32)).unwrap();
    assert!(
        f.service
            .poll_browser_work_dispatch(
                &f.registration,
                &f.router,
                &f.browser,
                &mut attempt,
                126,
                |_| panic!("fence precedes next socket poll")
            )
            .is_err()
    );
    assert!(
        attempt.finished(),
        "a refused continuation cannot be revived"
    );
}
/// Actual framed socket/cursor probe with trusted-host fixture authority; not
/// an installed adapter, signed registration or native enrollment proof.
#[cfg(unix)]
#[test]
fn browser_custody_framed_socket_decodes_one_original_action() {
    use std::{
        io::{Read, Write},
        task::Poll,
    };
    let mut f = Fixture::new();
    f.admit();
    let mut attempt = f.dispatch("4", 120).unwrap();
    let (mut sender, mut receiver) = std::os::unix::net::UnixStream::pair().unwrap();
    sender.set_nonblocking(true).unwrap();
    // Deliberately split every header byte and the body. Both are protected by
    // the same cursor and fresh authority check, not a separate buffered send.
    while !attempt.finished() {
        assert!(matches!(
            f.service
                .poll_browser_work_dispatch(
                    &f.registration,
                    &f.router,
                    &f.browser,
                    &mut attempt,
                    125,
                    |bytes| Poll::Ready(sender.write(&bytes[..bytes.len().min(3)]))
                )
                .unwrap(),
            Poll::Ready(Ok(_))
        ));
    }
    let mut header = [0; 4];
    receiver.read_exact(&mut header).unwrap();
    let mut body = vec![0; u32::from_be_bytes(header) as usize];
    receiver.read_exact(&mut body).unwrap();
    let message: Value = coglet_types::decode("surface-message", &body)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(message["type"], "act");
    assert_eq!(message["body"]["action"]["id"], "4".repeat(32));
    assert_eq!(message["body"]["grant_epoch"], 1);
    assert_eq!(
        message["body"]["action"]["args"],
        json!({"url":"https://example.com/","task_label":TASK_LABEL})
    );
    receiver.set_nonblocking(true).unwrap();
    assert_eq!(
        receiver.read(&mut header).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
#[test]
fn browser_custody_corrupt_frame_header_refuses_before_write() {
    let mut f = Fixture::new();
    f.admit();
    let mut attempt = f.dispatch("4", 120).unwrap();
    attempt.bytes[0] ^= 1;
    assert!(
        f.service
            .poll_browser_work_dispatch(
                &f.registration,
                &f.router,
                &f.browser,
                &mut attempt,
                125,
                |_| panic!("corrupt framing must never reach transport")
            )
            .is_err()
    );
    assert!(attempt.finished());
}
#[test]
fn browser_custody_real_socket_partial_write_fences_before_next_poll() {
    use std::{
        io::{Read, Write},
        task::Poll,
    };
    let mut f = Fixture::new();
    f.admit();
    let mut attempt = f.dispatch("4", 120).unwrap();
    let original = attempt.bytes.clone(); // test-only oracle
    let (mut sender, mut receiver) = std::os::unix::net::UnixStream::pair().unwrap();
    sender.set_nonblocking(true).unwrap();
    receiver.set_nonblocking(true).unwrap();
    assert!(matches!(
        f.service
            .poll_browser_work_dispatch(
                &f.registration,
                &f.router,
                &f.browser,
                &mut attempt,
                125,
                |bytes| Poll::Ready(sender.write(&bytes[..7]))
            )
            .unwrap(),
        Poll::Ready(Ok(false))
    ));
    let mut got = [0; 7];
    receiver.read_exact(&mut got).unwrap();
    assert_eq!(got.as_slice(), &original[..7]);
    f.service.fence_browser_work(&"1".repeat(32)).unwrap();
    assert!(
        f.service
            .poll_browser_work_dispatch(
                &f.registration,
                &f.router,
                &f.browser,
                &mut attempt,
                126,
                |_| panic!("fence must precede continuation socket write")
            )
            .is_err()
    );
    assert_eq!(
        receiver.read(&mut got).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
#[test]
fn browser_custody_real_receipts_join_original_operations_and_redact_projection() {
    let mut f = Fixture::new();
    assert!(f.dispatch("4", 110).is_err());
    f.admit();
    assert!(f.dispatch("5", 115).is_err());
    assert!(
        f.service
            .prepare_dispatch(&f.browser, &"4".repeat(32), 120)
            .is_err()
    );
    f.open();
    assert!(
        f.dispatch("4", 140).is_err(),
        "original entered ID must not redispatch"
    );
    assert!(f.dispatch("6", 140).is_err(), "open alone is not success");
    f.dispatch("5", 140).unwrap();
    f.receipt("5", 2, json!({}), 150);
    let evidence = f
        .service
        .browser_joined_evidence(&f.registration, &"1".repeat(32), 160)
        .unwrap();
    assert!(evidence.open().permits_success());
    assert!(evidence.keep().permits_success());
    assert_eq!(evidence.open().tab_id(), Some(9));
    assert_eq!(evidence.keep().tab_id(), Some(9));
    let encoded = serde_json::to_string(&evidence).unwrap();
    for forbidden in ["CANARY", "https://", "nodes", "title"] {
        assert!(!encoded.contains(forbidden), "{forbidden}");
    }
    let completion = serde_json::to_value(evidence.completion_evidence().unwrap()).unwrap();
    let projection =
        crate::browser_work::BrowserCompletionEvidence::decode(completion.clone()).unwrap();
    assert_eq!(projection.request_digest, evidence.request_digest());
    assert_eq!(projection.correlation_id, evidence.correlation_id());
    assert_eq!(projection.binding, *evidence.binding());
    assert_eq!(projection.open.action_id, evidence.open().action_id());
    assert_eq!(projection.keep.action_id, evidence.keep().action_id());
    assert_eq!(
        projection.open_arguments_sha256,
        evidence.open().arguments_sha256()
    );
    assert!(completion["keep"].get("arguments_sha256").is_none());
    let completion = completion.to_string();
    for forbidden in ["CANARY", "https://", "nodes", "title", "tab_id", "nav_seq"] {
        assert!(!completion.contains(forbidden), "{forbidden}");
    }
    f.dispatch("6", 160).unwrap();
    assert!(
        f.service
            .receiver_read_for("local", "/data/inbox.jsonl", 0, 100)
            .is_err()
    );
    assert!(f.service.read_log(0, 100).is_err());
    assert!(f.service.export_trace(&json!("7".repeat(32)), 170).is_err());
    let wal = f.dir.path().join("wal");
    drop(f.service);
    let reopened = RuntimeService::open_with_catalog(&wal, &f.setup, 128, f.catalog).unwrap();
    reopened
        .check_browser_registration(&f.registration)
        .unwrap();
    assert!(
        reopened
            .browser_joined_evidence(&f.registration, &"1".repeat(32), 180)
            .is_ok()
    );
    assert!(
        reopened
            .receiver_read_for("local", "/data/inbox.jsonl", 0, 100)
            .is_err()
    );
}
#[test]
fn browser_custody_stop_fences_before_late_receipt_and_preserves_audit() {
    let mut f = Fixture::new();
    f.admit();
    f.dispatch("4", 120).unwrap();
    let stopped = event(
        &f.registration.binding().browser_adapter,
        "browser.stopped",
        1,
        json!({"reason":"user_toolbar_stop"}),
    );
    f.service
        .record_surface_event(&f.browser, &stopped, 125)
        .unwrap();
    f.receipt("4",2,json!({"tab_id":9,"nav_seq":1,"url":"https://example.com/","title":"","nodes":[],"truncated":false}),130);
    assert!(f.dispatch("5", 140).is_err());
    assert!(
        f.service
            .browser_joined_evidence(&f.registration, &"1".repeat(32), 140)
            .is_err()
    );
    assert!(
        f.service
            .browser_operation_evidence(&f.registration, &"4".repeat(32))
            .unwrap()
            .permits_success(),
        "historical successful operation remains audit, not joined work success"
    );
    assert!(
        f.service.state.staged_boundary.is_none(),
        "late snapshot cannot reach guest inbox"
    );
}
#[test]
fn browser_custody_binding_replacement_and_epoch_removal_cannot_retarget() {
    let mut f = Fixture::new();
    f.admit();
    let original = f.registration.binding.clone();
    f.registration.binding.generation += 1;
    assert!(f.dispatch("4", 120).is_err());
    f.registration.binding = original;
    f.service
        .purge_surface_events(f.router.surface(), 1)
        .unwrap();
    assert!(f.dispatch("4", 120).is_err());
}
