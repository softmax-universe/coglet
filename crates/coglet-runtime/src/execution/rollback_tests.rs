use super::*;

fn setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone()
}

struct FailsAfterEntry;
impl Engine for FailsAfterEntry {
    fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
        Err("injected post-entry failure".into())
    }
}

#[test]
fn post_entry_error_retains_durable_fence_and_unconsumed_inputs() {
    let setup = setup();
    let dir = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open(&dir.path().join("state.wal"), &setup, 32).unwrap();
    service
        .enqueue(setup["inputs"]["events"][0].clone())
        .unwrap();
    let step = service.state.runtime.step;
    assert_eq!(
        service.run_next(&setup["inputs"], &mut FailsAfterEntry),
        Err("injected post-entry failure".into())
    );
    assert_eq!(service.state.runtime.step, step);
    assert_eq!(service.state.router.events().count(), 1);
    assert!(service.state.runtime.unresolved_attempt.is_some());
    assert!(service.state.fenced_staged_prefix.is_some());
    assert_eq!(
        serde_json::to_value(&service.state).unwrap(),
        *service.store.state().unwrap()
    );
    assert!(
        service
            .run_next(&setup["inputs"], &mut FailsAfterEntry)
            .is_err()
    );
}

#[test]
fn rollback_uses_entry_prefix_even_after_store_has_published_next_state() {
    let setup = setup();
    let dir = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open(&dir.path().join("state.wal"), &setup, 32).unwrap();
    service
        .enqueue(setup["inputs"]["events"][0].clone())
        .unwrap();
    let (inputs, _, _) = service.begin_attempt(&setup["inputs"]).unwrap().unwrap();
    // Model durable entry, then a completion that publishes its state before
    // reporting an error (e.g. database mark_published/discard_prepared).
    let mut entry = service.state.clone();
    entry.runtime.unresolved_attempt = Some(inputs.clone());
    entry.fenced_staged_prefix = Some(0);
    service
        .store
        .commit(&serde_json::to_value(&entry).unwrap(), None)
        .unwrap();
    let saved = service.store.saved_state().unwrap();
    let mut published = serde_json::to_value(&entry).unwrap();
    published["runtime"]["step"] = json!(999);
    service.store.commit(&published, None).unwrap();
    service
        .restore_failed_attempt(Some(inputs), Some(&saved))
        .unwrap();
    assert_eq!(serde_json::to_value(&service.state).unwrap(), *saved);
    assert_eq!(service.store.state().unwrap()["runtime"]["step"], 999);
}
