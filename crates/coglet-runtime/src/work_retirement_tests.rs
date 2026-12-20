//! Trusted-host component qualification, not deployed original-WAL recovery.
use super::*;
#[path = "work_retirement_entry_tests.rs"]
mod entry_tests;

struct Fixture {
    dir: tempfile::TempDir,
    setup: Value,
    catalog: TrustedExtensionCatalog,
    service: RuntimeService,
    binding: WorkRetirementBinding,
}
impl Fixture {
    fn new() -> Self {
        let cases: Value =
            serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        setup["initial_actions"] = json!([]);
        setup["initial_files"]
            .as_object_mut()
            .unwrap()
            .retain(|p, _| p.starts_with("/code/"));
        let catalog = TrustedExtensionCatalog::from_pinned_bytes(
            include_bytes!("../../../spec/catalogs/intent.catalog.v2.json"),
            coglet_types::browser_work::INTENT_PIN,
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let identity = json!({"live_commit":"0".repeat(40)});
        let service = RuntimeService::open_for_install_with_catalog(
            &dir.path().join("state.wal"),
            &setup,
            8,
            catalog.clone(),
            (
                &identity,
                &"a".repeat(32),
                &ReceiptScope {
                    actor: "local".into(),
                    ticket: None,
                    method: "hub.install".into(),
                },
            ),
            None,
            &|| Ok(1),
        )
        .unwrap();
        let request = json!({"request":"1".repeat(32),"owner":format!("coglet:{}","e".repeat(64)),
            "executor":setup["manifest"]["id"],"turn":"2".repeat(32),"call":"3".repeat(32),
            "epoch":16,"deadline":378159776747_u64,"kind":"do","app":"browser","text":"open https://example.com/"});
        let link = json!({"fixture":"original-link"});
        let binding = WorkRetirementBinding {
            request_digest: digest(&cbor(&request).unwrap()),
            request,
            link_digest: digest(&cbor(&link).unwrap()),
            link,
            witness_digest: "b".repeat(64),
            local_deadline: 378159776747,
            native_identity: identity,
            native_install_binding: service
                .state
                .managed
                .as_ref()
                .unwrap()
                .work_install_binding(),
        };
        Self {
            dir,
            setup,
            catalog,
            service,
            binding,
        }
    }
    fn event(&self) -> Value {
        json!({"source":format!("surface:{}","c".repeat(64)),"kind":"intent.assign","seq":1,
            "logical_time":1,"payload":self.binding.request,"correlation_id":"d".repeat(32)})
    }
}

#[test]
fn original_work_barrier_is_durable_exact_idempotent_and_keeps_original_state() {
    let mut f = Fixture::new();
    let before = serde_json::to_value(&f.service.state).unwrap();
    assert!(f.service.work_retirement_receipt(&"1".repeat(32)).is_err());
    assert_eq!(
        f.service
            .retire_unentered_work(f.binding.clone())
            .unwrap()
            .binding(),
        &f.binding
    );
    let after = serde_json::to_value(&f.service.state).unwrap();
    let mut without = after.clone();
    without.as_object_mut().unwrap().remove("work_retirements");
    assert_eq!(before, without);
    assert!(f.service.store.records().is_empty());
    let bytes = std::fs::read(f.dir.path().join("state.wal")).unwrap();
    f.service.retire_unentered_work(f.binding.clone()).unwrap();
    assert_eq!(
        bytes,
        std::fs::read(f.dir.path().join("state.wal")).unwrap()
    );
    let mut changed = f.binding.clone();
    changed.local_deadline += 1;
    assert!(f.service.retire_unentered_work(changed).is_err());
    assert_eq!(
        bytes,
        std::fs::read(f.dir.path().join("state.wal")).unwrap()
    );
    let event = f.event();
    assert!(
        f.service
            .enqueue(event.clone())
            .unwrap_err()
            .contains("administratively retired")
    );
    drop(f.service);
    let service = RuntimeService::open_with_catalog_and_gateway_origin(
        &f.dir.path().join("state.wal"),
        &f.setup,
        8,
        f.catalog,
        None,
    )
    .unwrap();
    assert_eq!(
        service
            .work_retirement_receipt(&"1".repeat(32))
            .unwrap()
            .binding(),
        &f.binding
    );
    assert!(RuntimeService::check_work_event(&service.state, &event).is_err());
    let mut changed_body = event.clone();
    changed_body["payload"]["text"] = json!("changed original body");
    assert!(RuntimeService::check_work_event(&service.state, &changed_body).is_err());
    changed_body["payload"]["request"] = json!("9".repeat(32));
    RuntimeService::check_work_event(&service.state, &changed_body).unwrap();
    assert!(service.store.records().is_empty());
}

#[test]
fn original_work_barrier_refuses_foreign_binding_and_nonempty_runtime_without_writes() {
    for case in 0..6 {
        let mut f = Fixture::new();
        match case {
            0 => f.binding.request_digest = "0".repeat(64),
            1 => f.binding.native_identity = json!({"live_commit":"f".repeat(40)}),
            2 => f
                .service
                .state
                .router
                .enqueue(f.event())
                .map(|_| ())
                .unwrap(),
            3 => f.service.state.runtime.step = 1,
            4 => {
                f.service
                    .state
                    .runtime
                    .pending_actions
                    .insert("f".repeat(32), json!({}));
            }
            5 => {
                f.service.state.runtime.files = Snapshot::new(std::collections::BTreeMap::from([(
                    "/data/sentinel".into(),
                    "61".into(),
                )]))
                .unwrap()
            }
            _ => unreachable!(),
        }
        let bytes = std::fs::read(f.dir.path().join("state.wal")).unwrap();
        assert!(
            f.service.retire_unentered_work(f.binding).is_err(),
            "case {case}"
        );
        assert_eq!(
            bytes,
            std::fs::read(f.dir.path().join("state.wal")).unwrap(),
            "case {case}"
        );
    }
}

#[test]
fn original_work_barrier_fences_queued_and_boundary_inbox_inputs() {
    let mut f = Fixture::new();
    f.service.retire_unentered_work(f.binding.clone()).unwrap();
    let event = f.event();
    assert!(
        RuntimeService::check_work_inputs(
            &f.service.state,
            std::slice::from_ref(&event),
            &json!({"boundary":[]})
        )
        .is_err()
    );
    let message = json!({"id":"8".repeat(32),"index":0,"sender":event["source"],"event":event});
    let line = format!("{}\n", serde_json::to_string(&message).unwrap());
    // The internal final-input guard must also catch an inbox change from a
    // trusted coordinator; no public event queue alone can cover this route.
    let mut state = f.service.state.clone();
    state.runtime.files = Snapshot::new(std::collections::BTreeMap::from([(
        "/data/inbox.jsonl".into(),
        hex::encode(line),
    )]))
    .unwrap();
    assert!(RuntimeService::check_work_inputs(&state, &[], &json!({"boundary":[]})).is_err());
    #[cfg(feature = "device")]
    assert!(
        RuntimeService::receiver_stage(
            &mut f.service.state.clone(),
            &json!({"method":"hub.inbox","params":{"message":message}})
        )
        .is_err()
    );
}
