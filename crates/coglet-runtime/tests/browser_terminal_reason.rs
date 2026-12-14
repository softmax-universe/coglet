use coglet_runtime::{
    BrowserProviderRoute as Route, BrowserTerminal, BrowserTerminalReason as Reason,
};
use serde_json::{Value, json};

#[test]
fn each_terminal_reason_is_reachable_without_an_operation() {
    for (status, code, reason) in [
        ("succeeded", "", Reason::Completed),
        ("cancelled", "cancelled", Reason::StoppedByUser),
        ("failed", "permission_denied", Reason::Refused),
        ("failed", "unavailable", Reason::InferenceUnavailable),
        ("failed", "unauthenticated", Reason::CredentialRejected),
        ("failed", "resource_exhausted", Reason::BudgetExhausted),
        ("failed", "internal", Reason::NoProgress),
    ] {
        let terminal =
            BrowserTerminal::from_status(status, &json!({"code":code}), Some(Route::Openai))
                .expect("terminal status cannot silently disappear");
        assert_eq!(terminal.reason, reason);
        let encoded = serde_json::to_value(&terminal).unwrap();
        assert_eq!(
            serde_json::from_value::<BrowserTerminal>(encoded).unwrap(),
            terminal
        );
    }
    assert!(BrowserTerminal::from_status("working", &Value::Null, Some(Route::Openai)).is_none());
}

#[test]
fn provider_failures_name_only_a_closed_route_never_the_secret() {
    let secret = "SECRET_CANARY_BEARER_DO_NOT_EXPORT";
    for route in [Route::Openai, Route::Gemini, Route::Unconfigured] {
        for code in ["unauthenticated", "unavailable"] {
            let error = json!({"code":code,"message":secret,"details":{"token":secret,"url":format!("https://{secret}/")}});
            let terminal = BrowserTerminal::from_status("failed", &error, Some(route)).unwrap();
            assert_eq!(terminal.provider_route, Some(route));
            assert!(!serde_json::to_string(&terminal).unwrap().contains(secret));
            assert!(!format!("{terminal:?}").contains(secret));
        }
    }
    assert!(serde_json::from_value::<Reason>(json!(secret)).is_err());
    assert!(serde_json::from_value::<Route>(json!(secret)).is_err());
}

#[cfg(feature = "device")]
mod runtime {
    use super::*;
    use coglet_runtime::{
        RuntimeService, SurfaceBinding, SurfaceSession, TrustedExtensionCatalog, cbor, digest,
    };
    use coglet_types::browser_work::{BROWSER_PIN, BrowserBinding, INTENT_PIN};
    use std::sync::{Arc, Mutex};

    const OWNER: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const ROUTER: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const SPEECH: &str = "surface:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    fn send(s: &mut SurfaceSession, kind: &str, body: Value, now: u64) {
        assert_eq!(
            s.send(&cbor(&json!({"type":kind,"body":body})).unwrap(), now),
            0,
            "{kind}"
        );
        while s.pop().is_some() {}
    }
    struct Fixture {
        _dir: tempfile::TempDir,
        service: Arc<Mutex<RuntimeService>>,
        router: SurfaceSession,
        request: Value,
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
            setup["initial_files"]
                .as_object_mut()
                .unwrap()
                .retain(|p, _| !p.starts_with("/data/"));
            setup["manifest"]["id"] = json!(OWNER);
            setup["manifest"]["subscriptions"] = json!(["intent.report"]);
            let wasm = hex::decode(
                setup["initial_files"]["/code/bin/step.wasm"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            let binding = BrowserBinding {
                role: "browser-work/v1".into(),
                browser_executor: format!("coglet:{}", "e".repeat(64)),
                wasm_sha256: digest(&wasm),
                browser_adapter: SPEECH.into(),
                intent_catalog_sha256: INTENT_PIN.into(),
                browser_catalog_sha256: BROWSER_PIN.into(),
                generation: 1,
            };
            setup["initial_files"]["/code/face/work.json"] = json!(hex::encode(serde_json::to_vec(&json!({"browser":binding,"router_source":ROUTER,"speech_source":SPEECH,"catalog_sha256":INTENT_PIN})).unwrap()));
            let request = json!({"request":"1".repeat(32),"owner":OWNER,"executor":binding.browser_executor,"turn":"2".repeat(32),"call":"3".repeat(32),"epoch":1,"deadline":10000,"kind":"do","app":"browser","text":"open https://example.com/"});
            setup["initial_actions"] = json!([{"id":request["request"],"coglet":OWNER,"capability":"intent.request","args":request,"deadline":10000,"correlation_id":"d".repeat(32)}]);
            setup["initial_effect_ids"]["actions"] = json!([request["request"]]);
            let catalog = TrustedExtensionCatalog::from_pinned_bytes(
                include_bytes!("../../../spec/catalogs/intent.catalog.v2.json"),
                INTENT_PIN,
            )
            .unwrap();
            let service = Arc::new(Mutex::new(
                RuntimeService::open_with_catalog(
                    &dir.path().join("wal"),
                    &setup,
                    128,
                    catalog.clone(),
                )
                .unwrap(),
            ));
            service.lock().unwrap().managed_install(
                &json!({"initial":{"statement":{"new":"a".repeat(40)},"signature":"b".repeat(128)},"delegation":{"signature":"c".repeat(128)},"config":{"artifact":"d".repeat(64)}}),
                &"f".repeat(32),
            ).unwrap();
            service.lock().unwrap().managed_start().unwrap();
            let mut router = SurfaceSession::with_service(
                SurfaceBinding::new(ROUTER.into(), vec![OWNER.into()]).unwrap(),
                service.clone(),
            )
            .unwrap();
            send(
                &mut router,
                "hello",
                json!({"surface":ROUTER,"offer":{"versions":["0.1"]},"clock":0,"correlation_id":"4".repeat(32)}),
                0,
            );
            send(
                &mut router,
                "capabilities",
                json!({"revision":1,"clock":1,"entries":[{"name":"intent.work","events":["intent.report"],"reads":[],"actions":["intent.request"],"exclusive":[],"schemas":{"intent.report":"https://softmax.com/schemas/intent/v1#intent-report","intent.request":"https://softmax.com/schemas/intent/v1#intent-request"}}],"correlation_id":"5".repeat(32)}),
                1,
            );
            send(
                &mut router,
                "grants",
                json!({"epoch":1,"entries":[{"coglet":OWNER,"operations":["intent.request","intent.report"],"resources":[],"expires":20000}],"correlation_id":"6".repeat(32)}),
                2,
            );
            let mut speech = SurfaceSession::with_service(
                SurfaceBinding::new(SPEECH.into(), vec![OWNER.into()]).unwrap(),
                service.clone(),
            )
            .unwrap();
            send(
                &mut speech,
                "hello",
                json!({"surface":SPEECH,"offer":{"versions":["0.1"]},"clock":0,"correlation_id":"7".repeat(32)}),
                0,
            );
            send(
                &mut speech,
                "capabilities",
                json!({"revision":1,"clock":1,"entries":[],"correlation_id":"8".repeat(32)}),
                1,
            );
            send(
                &mut speech,
                "grants",
                json!({"epoch":1,"entries":[],"correlation_id":"9".repeat(32)}),
                2,
            );
            service
                .lock()
                .unwrap()
                .prepare_dispatch(&router, request["request"].as_str().unwrap(), 10)
                .unwrap();
            Self {
                _dir: dir,
                service,
                router,
                request,
            }
        }
        fn terminal(&self, now: u64) -> Option<BrowserTerminal> {
            self.service
                .lock()
                .unwrap()
                .browser_terminal(self.request["request"].as_str().unwrap(), now)
                .unwrap()
        }
    }
    #[test]
    fn zero_step_failed_admission_has_a_typed_reason_and_survives_restart() {
        for (code, expected) in [
            ("unauthenticated", Reason::NoProgress),
            ("unavailable", Reason::NoProgress),
            ("permission_denied", Reason::Refused),
            ("resource_exhausted", Reason::BudgetExhausted),
            ("internal", Reason::NoProgress),
            ("cancelled", Reason::StoppedByUser),
        ] {
            let f = Fixture::new();
            assert!(f.terminal(11).is_none());
            let mut s = f.service.lock().unwrap();
            s.record_surface_accept(
                &f.router,
                &json!({"id":f.request["request"],"correlation_id":"d".repeat(32),"accepted":true}),
                11,
            )
            .unwrap();
            let event = json!({"source":ROUTER,"kind":"action.outcome","seq":1,"logical_time":12,"correlation_id":"d".repeat(32),"payload":{"id":f.request["request"],"correlation_id":"d".repeat(32),"status":"failed","error":{"code":code,"message":"SECRET_CANARY","retryable":false}}});
            s.record_surface_outcome(&f.router, &event, 12).unwrap();
            let terminal = s
                .browser_terminal(f.request["request"].as_str().unwrap(), 13)
                .unwrap()
                .unwrap();
            assert_eq!(terminal.reason, expected);
            assert!(
                !serde_json::to_string(&terminal)
                    .unwrap()
                    .contains("SECRET_CANARY")
            );
            drop(s);
            assert_eq!(f.terminal(13), Some(terminal));
            // Authority retirement is not user cancellation and cannot overwrite
            // this historical failure.
            f.service.lock().unwrap().managed_stop(13).unwrap();
            assert_eq!(f.terminal(13).unwrap().reason, expected);
            // Open an offline reader on the same durable outcome; no browser.*
            // operation was ever created or admitted in this fixture.
            let path = f._dir.path().join("wal");
            drop(f.router);
            drop(f.service);
            let reopened = coglet_runtime::DurableStore::open_completed(&path).unwrap();
            let state = reopened.state().unwrap();
            let outcome = &state["dispatches"][f.request["request"].as_str().unwrap()]["outcome"];
            assert_eq!(
                BrowserTerminal::from_status(
                    outcome["status"].as_str().unwrap(),
                    &outcome["error"],
                    None
                )
                .unwrap()
                .reason,
                expected
            );
        }
    }
    #[cfg(feature = "private-ownership-foundation")]
    #[test]
    fn report_receipt_preserves_terminal_metadata_without_changing_wire_schema() {
        for (status, code, expected) in [
            ("succeeded", "", Reason::Completed),
            ("failed", "unauthenticated", Reason::NoProgress),
            ("cancelled", "cancelled", Reason::StoppedByUser),
        ] {
            let f = Fixture::new();
            let mut report = f.request.clone();
            for key in ["app", "kind", "text"] {
                report.as_object_mut().unwrap().remove(key);
            }
            report["status"] = json!(status);
            report["summary"] = json!(if status == "succeeded" {
                coglet_types::browser_work::SUMMARY
            } else {
                ""
            });
            if status != "succeeded" {
                report["error"] = json!({"code":code,"message":"SECRET_CANARY","retryable":false});
            }
            let event = json!({"source":ROUTER,"kind":"intent.report","seq":1,"logical_time":12,"correlation_id":"d".repeat(32),"payload":report});
            let mut s = f.service.lock().unwrap();
            let receipt = s.admit_browser_report(&f.router, &event, 12).unwrap();
            assert_eq!(receipt.terminal().unwrap().reason, expected);
            assert!(
                !serde_json::to_string(&receipt)
                    .unwrap()
                    .contains("SECRET_CANARY")
            );
            assert_eq!(
                s.browser_terminal(f.request["request"].as_str().unwrap(), 13)
                    .unwrap()
                    .unwrap()
                    .reason,
                expected
            );
            s.managed_stop(13).unwrap();
            assert_eq!(
                s.browser_terminal(f.request["request"].as_str().unwrap(), 13)
                    .unwrap()
                    .unwrap()
                    .reason,
                expected
            );
        }
    }
    #[test]
    fn provider_boundary_records_zero_step_failure_without_raw_errors() {
        for reason in [Reason::CredentialRejected, Reason::InferenceUnavailable] {
            let f = Fixture::new();
            let id = f.request["request"].as_str().unwrap();
            let terminal = f
                .service
                .lock()
                .unwrap()
                .record_browser_provider_failure(id, reason, 11)
                .unwrap();
            assert_eq!(terminal.reason, reason);
            assert_eq!(terminal.provider_route, Some(Route::Unconfigured));
            f.service.lock().unwrap().managed_stop(13).unwrap();
            assert_eq!(f.terminal(12), Some(terminal.clone()));
            let path = f._dir.path().join("wal");
            drop(f.router);
            drop(f.service);
            let store = coglet_runtime::DurableStore::open_completed(&path).unwrap();
            let state = store.state().unwrap();
            let saved: BrowserTerminal =
                serde_json::from_value(state["browser_custody"]["terminal_failures"][id].clone())
                    .unwrap();
            assert_eq!(saved, terminal);
        }
    }
    #[test]
    fn adapter_failure_does_not_blame_inference() {
        for code in ["unavailable", "unauthenticated"] {
            let terminal =
                BrowserTerminal::from_status("failed", &json!({"code":code}), None).unwrap();
            assert_eq!(terminal.reason, Reason::NoProgress);
            assert_eq!(terminal.provider_route, None);
        }
    }
    #[test]
    fn explicit_stop_is_not_generic_authority_retirement() {
        let f = Fixture::new();
        f.service.lock().unwrap().managed_stop(13).unwrap();
        assert_eq!(f.terminal(13).unwrap().reason, Reason::StoppedByUser);
    }
    #[test]
    fn zero_step_rejected_accept_is_not_silent() {
        let f = Fixture::new();
        f.service.lock().unwrap().record_surface_accept(&f.router,&json!({"id":f.request["request"],"correlation_id":"d".repeat(32),"accepted":false,"error":{"code":"permission_denied","message":"SECRET_CANARY","retryable":false}}),11).unwrap();
        assert_eq!(f.terminal(12).unwrap().reason, Reason::Refused);
    }
    #[test]
    fn zero_step_original_deadline_is_not_silent() {
        let f = Fixture::new();
        assert!(f.terminal(9999).is_none());
        assert_eq!(f.terminal(10000).unwrap().reason, Reason::BudgetExhausted);
        assert!(
            f.service
                .lock()
                .unwrap()
                .browser_terminal(&"9".repeat(32), 10000)
                .is_err()
        );
    }
}
