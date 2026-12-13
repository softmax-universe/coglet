use super::*;

fn scope(start: bool) -> ReceiptScope {
    ReceiptScope {
        actor: "ledger-test".into(),
        ticket: None,
        method: if start { "hub.start" } else { "hub.stop" }.into(),
    }
}

fn setup() -> Value {
    fixture("no-effects")
}

pub(super) fn fixture(name: &str) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| !p.starts_with("/data/"));
    setup
}

fn fill_ledger_to(service: &mut RuntimeService, len: usize) {
    let operations = &mut service.state.managed.as_mut().unwrap().operations;
    for n in 0.. {
        if operations.len() >= len {
            break;
        }
        let id = format!("{n:032x}");
        let receipt = json!({"operation_id":id,"state":"applied","step":0,"error":null});
        operations.insert(
            id,
            OperationReceipt {
                intent: "b".repeat(64),
                receipt,
                scope: None,
            },
        );
    }
    assert_eq!(operations.len(), len);
}

#[test]
fn last_operation_ledger_slot_is_reserved_for_a_recorded_stop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let setup = setup();
    let mut service = RuntimeService::open(&path, &setup, 8).unwrap();
    let identity = json!({"initial":{"statement":{"new":"a".repeat(40)}}});
    service.managed_install(&identity, &"1".repeat(32)).unwrap();

    // The last start that fits leaves exactly the reserved slot.
    fill_ledger_to(&mut service, OPERATION_LEDGER - 2);
    let start_id = "2".repeat(32);
    let start = service
        .managed_operation(&start_id, &"a".repeat(64), true, 0, &scope(true))
        .unwrap();
    assert_eq!(start["state"], "applied");
    assert!(service.managed_running());
    let len = |s: &RuntimeService| s.state.managed.as_ref().unwrap().operations.len();
    assert_eq!(len(&service), OPERATION_LEDGER - 1);

    // The stop takes the reserved slot and is recorded like any other.
    let stop_id = "4".repeat(32);
    let stopped = service
        .managed_operation(&stop_id, &"d".repeat(64), false, 7, &scope(false))
        .unwrap();
    assert_eq!(
        stopped,
        json!({"operation_id":stop_id,"state":"applied","step":0,"error":null})
    );
    assert!(!service.managed_running());
    assert_eq!(len(&service), OPERATION_LEDGER);

    // No start of any kind is admitted any more, so nothing can run again
    // for a replayed stop to reverse. Nothing is evicted.
    let refused = service
        .managed_operation(&"3".repeat(32), &"c".repeat(64), true, 0, &scope(true))
        .unwrap_err();
    assert!(refused.starts_with("resource_exhausted:"), "{refused}");
    let refused = service.managed_start().unwrap_err();
    assert!(refused.starts_with("resource_exhausted:"), "{refused}");
    let refused = service
        .managed_operation(&"6".repeat(32), &"d".repeat(64), false, 8, &scope(false))
        .unwrap_err();
    assert!(refused.starts_with("resource_exhausted:"), "{refused}");
    assert!(!service.managed_running());
    assert_eq!(len(&service), OPERATION_LEDGER);

    // Recorded IDs keep original-receipt and conflict semantics when full,
    // across a real WAL reopen.
    drop(service);
    let mut service = RuntimeService::open(&path, &setup, 8).unwrap();
    assert_eq!(service.managed_status()["state"], "stopped");
    assert_eq!(
        service
            .managed_operation(&stop_id, &"d".repeat(64), false, 9, &scope(false))
            .unwrap(),
        stopped
    );
    assert_eq!(
        service
            .managed_operation(&start_id, &"a".repeat(64), true, 0, &scope(true))
            .unwrap(),
        start
    );
    for (id, intent) in [(&stop_id, "e"), (&start_id, "e"), (&"1".repeat(32), "e")] {
        let conflict = service
            .managed_operation(id, &intent.repeat(64), false, 0, &scope(false))
            .unwrap_err();
        assert!(conflict.starts_with("conflict:"), "{conflict}");
    }
    assert!(!service.managed_running());
}

#[test]
fn start_is_refused_once_only_the_reserved_stop_slot_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let mut service = RuntimeService::open(&path, &setup(), 8).unwrap();
    let identity = json!({"initial":{"statement":{"new":"a".repeat(40)}}});
    service.managed_install(&identity, &"1".repeat(32)).unwrap();
    fill_ledger_to(&mut service, OPERATION_LEDGER - 1);
    for refused in [
        service
            .managed_operation(&"3".repeat(32), &"c".repeat(64), true, 0, &scope(true))
            .unwrap_err(),
        service.managed_start().unwrap_err(),
    ] {
        assert!(refused.starts_with("resource_exhausted:"), "{refused}");
    }
    assert!(!service.managed_running());
    assert_eq!(
        service.state.managed.as_ref().unwrap().operations.len(),
        OPERATION_LEDGER - 1
    );
}

#[test]
fn failed_stop_is_fenced_recorded_and_replayed_as_the_original_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let setup = fixture("action");
    // A one-entry queue makes the stop's cancellation fail under pressure.
    let mut service = RuntimeService::open(&path, &setup, 1).unwrap();
    let identity = json!({"initial":{"statement":{"new":"a".repeat(40)}}});
    service.managed_install(&identity, &"1".repeat(32)).unwrap();
    service
        .managed_operation(&"2".repeat(32), &"a".repeat(64), true, 0, &scope(true))
        .unwrap();
    let event = setup["inputs"]["events"][0].clone();
    service.enqueue(event.clone()).unwrap();
    service
        .run_next(
            &setup["inputs"],
            &mut MockEngine::new(setup["guest_script"].clone()),
        )
        .unwrap()
        .unwrap();
    let mut later = event;
    later["seq"] = json!(later["seq"].as_u64().unwrap() + 1);
    service.enqueue(later).unwrap();

    let stop_id = "4".repeat(32);
    let failed = service
        .managed_operation(&stop_id, &"d".repeat(64), false, 100, &scope(false))
        .unwrap();
    validate("hub-mutation-receipt", &failed).unwrap();
    assert_eq!(failed["operation_id"], stop_id);
    assert_eq!(failed["state"], "failed");
    assert_eq!(failed["step"], Value::Null);
    assert_eq!(failed["error"]["code"], "unavailable");
    assert!(!service.managed_running());

    // The fence and the failed receipt are in the WAL: after a reopen the
    // retry is a replay of the original receipt, and changed intent on
    // the same ID conflicts.
    drop(service);
    let mut service = RuntimeService::open(&path, &setup, 1).unwrap();
    assert_eq!(service.managed_status()["state"], "stopped");
    assert_eq!(
        service.managed_receipt_for(&stop_id, "ledger-test", None),
        Some(("hub.stop".into(), failed.clone()))
    );
    assert_eq!(service.managed_receipt_for(&stop_id, "other", None), None);
    assert_eq!(
        service.managed_receipt_for(&stop_id, "ledger-test", Some("foreign")),
        None
    );
    assert_eq!(
        service
            .managed_operation(&stop_id, &"d".repeat(64), false, 200, &scope(false))
            .unwrap(),
        failed
    );
    let conflict = service
        .managed_operation(&stop_id, &"e".repeat(64), false, 200, &scope(false))
        .unwrap_err();
    assert!(conflict.starts_with("conflict:"), "{conflict}");
    assert!(!service.managed_running());
}
