//! The gate's hold in the browser router's `next_act`, on a trusted-host
//! component fixture (initial ABI actions, no compiled or signed install).
use super::*;
use crate::browser_work::{
    BrowserBinding, BrowserRegistration, BrowserRouterRole, BrowserRouterSession,
};
use crate::session_taint::{Mode, POLICY_KIND};
use coglet_types::browser_work::{BROWSER_PIN, INTENT_PIN};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

const CATALOG: &[u8] = include_bytes!("../../../spec/catalogs/intent.catalog.v2.json");

struct Journal;
impl AuditJournal for Journal {
    type Error = String;
    fn append(&mut self, _: &AuditEvent) -> Result<()> {
        Ok(())
    }
}

fn capabilities(clock: u64) -> Value {
    let catalog: Value = serde_json::from_slice(CATALOG).unwrap();
    let mut entries = Vec::new();
    for (name, resources) in catalog["entries"].as_object().unwrap() {
        let mut entry = json!({"name":name,"events":[],"reads":[],"actions":[],
            "exclusive":resources,"schemas":{}});
        for (operation, spec) in catalog["operations"].as_object().unwrap() {
            if spec["entry"] != *name {
                continue;
            }
            let direction = format!("{}s", spec["direction"].as_str().unwrap());
            entry[direction]
                .as_array_mut()
                .unwrap()
                .push(json!(operation));
            entry["schemas"][operation] = spec["input"].clone();
        }
        entries.push(entry);
    }
    json!({"revision":1,"clock":clock,"entries":entries,"correlation_id":"b".repeat(32)})
}

#[test]
fn next_act_releases_a_held_call_at_its_deadline() {
    let owner = format!("coglet:{}", "a".repeat(64));
    let source = format!("surface:{}", "b".repeat(64));
    let binding = BrowserBinding {
        role: "browser-work/v1".into(),
        browser_executor: owner.clone(),
        wasm_sha256: "0".repeat(64),
        browser_adapter: format!("surface:{}", "c".repeat(64)),
        intent_catalog_sha256: INTENT_PIN.into(),
        browser_catalog_sha256: BROWSER_PIN.into(),
        generation: 1,
    };
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["id"] = json!(owner);
    let config = json!({"browser":binding,"catalog_sha256":INTENT_PIN,"router_source":source});
    setup["initial_files"]["/code/face/work.json"] =
        json!(hex::encode(serde_json::to_vec(&config).unwrap()));
    let (request, cancel) = ("1".repeat(32), "2".repeat(32));
    let action = |id: &str, op: &str, deadline: u64, extra: Value| {
        let mut args = json!({"request":"3".repeat(32),"owner":owner,"executor":owner,
            "turn":"4".repeat(32),"call":"5".repeat(32),"epoch":1,"deadline":deadline});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({"coglet":owner,"id":id,"capability":op,"args":args,"deadline":deadline,
            "correlation_id":"6".repeat(32)})
    };
    setup["initial_actions"] = json!([
        action(
            &request,
            "intent.request",
            1_000_000,
            json!({"kind":"remember","text":"synthetic"})
        ),
        action(&cancel, "intent.cancel", 5_000_000, json!({})),
    ]);
    setup["initial_effect_ids"]["actions"] = json!([request, cancel]);

    let dir = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open_with_catalog(
        &dir.path().join("wal"),
        &setup,
        128,
        TrustedExtensionCatalog::from_pinned_bytes(CATALOG, INTENT_PIN).unwrap(),
    )
    .unwrap();
    let clock = Arc::new(AtomicU64::new(100));
    let read = clock.clone();
    service.test_clock_sample = Some(Arc::new(move || {
        Ok(("taint-boot".into(), read.load(Ordering::SeqCst)))
    }));
    service.supervised_now().unwrap();
    let policy = SessionTaintPolicy {
        external_sinks: ["intent.request".into()].into(),
        ..Default::default()
    };
    let gate = SessionTaint::new("s".into(), POLICY_KIND, Mode::Enforce).unwrap();
    service
        .enable_session_taint(gate, policy, Box::new(Journal))
        .unwrap();
    service
        .session_taint()
        .unwrap()
        .record_sensitive_read("mail".into());

    let service = Arc::new(Mutex::new(service));
    let registration = BrowserRegistration {
        binding,
        revision: String::new(),
        code_generation: 1,
        delegation_generation: 1,
        history_digest: String::new(),
        router: String::new(),
        device: String::new(),
    };
    let mut router = BrowserRouterSession::attach(
        service.clone(),
        &owner,
        &registration,
        BrowserRouterRole::Origin,
        None,
    )
    .unwrap();
    for message in [
        json!({"type":"hello","body":{"surface":source,"offer":{"versions":["0.2","0.1"]},
            "clock":1000,"correlation_id":"a".repeat(32)}}),
        json!({"type":"capabilities","body":capabilities(1000)}),
        json!({"type":"grants","body":{"epoch":1,"entries":[{"coglet":owner,
            "operations":["intent.request","intent.cancel"],"resources":[],
            "expires":30_000_000}],"correlation_id":"c".repeat(32)}}),
    ] {
        router.send(&message).unwrap();
    }

    // Refused: the request holds the queue, and the cancel behind it waits.
    assert_eq!(router.next_act().unwrap(), None);
    clock.store(1_000_099, Ordering::SeqCst);
    assert_eq!(router.next_act().unwrap(), None);
    // Expired: the request is rejected and the next intent proceeds.
    clock.store(1_000_100, Ordering::SeqCst);
    let act = router.next_act().unwrap().unwrap();
    assert_eq!(act["action"]["id"], cancel);
    assert_eq!(router.next_act().unwrap(), None);
    let service = service.lock().unwrap();
    assert!(
        !service
            .dispatch_snapshot()
            .pending_actions
            .contains_key(&request)
    );
}
