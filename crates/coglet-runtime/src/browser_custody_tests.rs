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
        let owner = format!("coglet:{}", "a".repeat(64));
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
            router: "fixture".into(),
            device: "fixture".into(),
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
    fn dispatch(&mut self, id: &str, now: u64) -> Result<Vec<u8>> {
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
