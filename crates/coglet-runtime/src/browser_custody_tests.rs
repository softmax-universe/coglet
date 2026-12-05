//! Trusted-host component fixtures, not signing, compiled-consumer, native
//! enrollment, provider disclosure or portable crash-matrix qualification.
use super::*;
use crate::browser_work::BrowserBinding;
use coglet_types::browser_work::{BROWSER_PIN, INTENT_PIN};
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
    fn admit(&mut self) {
        self.service
            .install_browser_work_boundary(&self.registration)
            .unwrap();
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
        f.service
            .state
            .surface_sequences
            .get(&f.router.surface().to_owned()),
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
