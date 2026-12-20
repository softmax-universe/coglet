//! In-process attachment negative controls use the explicit trusted-host
//! component Fixture (initial ABI actions, NOT compiled or signed install proof).
use super::*;
use crate::browser_work::{BrowserRouterRole, BrowserRouterSession};
use BrowserRouterRole::Executor;
use std::sync::{Arc, Mutex};
type Service = Arc<Mutex<RuntimeService>>;
fn attach(
    service: &Service,
    owner: &str,
    reg: &BrowserRegistration,
) -> Result<BrowserRouterSession> {
    BrowserRouterSession::attach(service.clone(), owner, reg, Executor, None)
}
fn anchored(service: RuntimeService) -> Service {
    let service = Arc::new(Mutex::new(service));
    // Explicit component fixture native anchor, not inferred cross-runtime time.
    service.lock().unwrap().supervised_now().unwrap();
    service
}
fn logical(service: &Service) -> u64 {
    service
        .lock()
        .unwrap()
        .supervised_clock_mapping()
        .unwrap()
        .0
}

#[test]
fn browser_router_attachment_negotiates_actual_service_and_burns_new_source_epoch() {
    let f = Fixture::new();
    let owner = f.registration.binding().browser_executor.clone();
    let service = anchored(f.service);
    let mut attached = attach(&service, &owner, &f.registration).unwrap();
    let source = attached.session().surface().to_owned();
    attached
        .send(&json!({"type":"hello","body":{"surface":source,
        "offer":{"versions":["0.2","0.1"]},"clock":logical(&service),"correlation_id":"a".repeat(32)}}))
        .unwrap();
    let catalog: Value = serde_json::from_slice(include_bytes!(
        "../../../spec/catalogs/intent.catalog.v2.json"
    ))
    .unwrap();
    let mut entries = Vec::new();
    for (name, resources) in catalog["entries"].as_object().unwrap() {
        let mut entry = json!({"name":name,"events":[],"reads":[],"actions":[],"exclusive":resources,"schemas":{}});
        for (operation, spec) in catalog["operations"].as_object().unwrap() {
            if spec["entry"] != *name {
                continue;
            }
            let direction = if spec["direction"] == "event" {
                "events"
            } else {
                "actions"
            };
            entry[direction]
                .as_array_mut()
                .unwrap()
                .push(json!(operation));
            entry["schemas"][operation] = spec["input"].clone();
        }
        entries.push(entry);
    }
    attached
        .send(&json!({"type":"capabilities","body":{"revision":1,
        "clock":logical(&service),"entries":entries,"correlation_id":"b".repeat(32)}}))
        .unwrap();
    attached.send(&json!({"type":"grants","body":{"epoch":2,"entries":[{"coglet":owner,
        "operations":["intent.assign","intent.complete"],"resources":[],"expires":logical(&service)+30_000_000}],
        "correlation_id":"c".repeat(32)}})).unwrap();
    assert_eq!(attached.session().grant_epoch(), 2);
    assert_eq!(
        service.lock().unwrap().surface_epoch(&source),
        2,
        "actual receiver records epoch in its own durable WAL"
    );
    let authorize = |operation| {
        attached
            .session()
            .authorize(&owner, operation, "action", logical(&service))
    };
    authorize("intent.complete").unwrap();
    assert!(
        authorize("browser.open").is_err(),
        "router negotiation confers no browser grant"
    );
    assert!(
        authorize("speech.work_result").is_err(),
        "router negotiation confers no provider/speech authority"
    );
}

#[test]
fn browser_router_attachment_has_no_generic_private_pump_or_report_injection() {
    let mut f = Fixture::new();
    f.admit();
    let owner = f.registration.binding().browser_executor.clone();
    let service = anchored(f.service);
    let mut attached = attach(&service, &owner, &f.registration).unwrap();
    let request = f.assign["payload"]["request"].as_str().unwrap();
    assert_eq!(
        attached.pending_effect(request).unwrap(),
        Some("4".repeat(32)),
        "selector returns actual committed original action metadata only"
    );
    assert!(
        attached.next_act().is_err(),
        "consumer cannot take the Face route"
    );
    assert!(
        attached
            .next_completion(&f.registration, &f.browser)
            .is_err(),
        "pending success cannot bypass actual joined open/keep authority"
    );
    let mut send = |kind, body| attached.send(&json!({"type":kind,"body":body}));
    assert!(
        send("event", f.assign.clone()).is_err(),
        "assignment is admitted only by retained Store receiver join"
    );
    assert!(
        send("act", json!({})).is_err(),
        "cannot inject an action into the installed runtime"
    );
    assert!(
        send("event", json!({"kind":"intent.report"})).is_err(),
        "cannot inject a report or arbitrary completion"
    );
    attached.close();
    assert!(attached.pending_effect(request).is_err());
    assert!(attached.run_guest().is_err());
    assert!(attached.send(&json!({"type":"health","body":{}})).is_err());
}

#[test]
fn browser_router_attachment_uses_exact_installed_binding_and_owner() {
    let f = Fixture::new();
    let owner = f.registration.binding().browser_executor.clone();
    let service = Arc::new(Mutex::new(f.service));
    assert!(
        attach(
            &service,
            &format!("coglet:{}", "0".repeat(64)),
            &f.registration
        )
        .is_err()
    );
    assert!(
        BrowserRouterSession::attach(
            service.clone(),
            &owner,
            &f.registration,
            BrowserRouterRole::Origin,
            None
        )
        .is_err(),
        "no Face installation/config exists"
    );
    let mut stale = f.registration;
    stale.binding.generation += 1;
    assert!(
        attach(&service, &owner, &stale).is_err(),
        "same artifact is not a replacement config"
    );
}
