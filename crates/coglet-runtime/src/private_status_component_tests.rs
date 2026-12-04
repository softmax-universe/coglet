// Included in private_admission_tests: retained current status custody controls.
#[test]
fn private_status_classification_rejects_unknown_stale_and_failed_custody() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("status.wal");
    let coglet = id("coglet", 10);
    let (source, step) = seed_classified_heard(&wal, &coglet, |service| {
        service
            .managed_install(&json!({"live_commit":"a".repeat(40)}), &"f".repeat(32))
            .unwrap();
        service.managed_start().unwrap();
    });
    let mut config = setup(&coglet);
    config["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| !p.starts_with("/data/"));
    let mut service = RuntimeService::open(&wal, &config, 128).unwrap();
    service.private_bind_actor(&source, 1, "alice").unwrap();
    assert!(!service.private_status_gate("alice").unwrap().is_empty());
    denied(service.private_status_gate("bob"));
    let before = service.store.records().to_vec();
    let retained = service.state.private_step_provenance.remove(&step).unwrap();
    denied(service.private_status_gate("alice"));
    service
        .state
        .private_step_provenance
        .insert(step, retained.clone());
    service
        .state
        .private_step_provenance
        .get_mut(&step)
        .unwrap()
        .tainted = true;
    denied(service.private_status_gate("alice"));
    service
        .state
        .private_step_provenance
        .insert(step, retained.clone());
    service
        .state
        .private_step_provenance
        .get_mut(&step)
        .unwrap()
        .sources[0]
        .ownership_epoch += 1;
    denied(service.private_status_gate("alice"));
    service.state.private_step_provenance.insert(step, retained);
    let managed = service.state.managed.clone();
    let mut failed = serde_json::to_value(&managed).unwrap();
    failed["recovery_fault"] =
        json!({"code":"unavailable","message":"private failure detail","retryable":false});
    service.state.managed = Some(serde_json::from_value(failed).unwrap());
    denied(service.private_status_gate("alice"));
    service.state.managed = managed;
    assert!(service.private_status_gate("alice").is_ok());
    assert_eq!(
        service.store.records(),
        before.as_slice(),
        "classification never rewrites history"
    );
    drop(service);
    let service = RuntimeService::open(&wal, &config, 128).unwrap();
    assert!(service.private_status_gate("alice").is_ok());
    denied(service.private_status_gate("bob"));
    assert_eq!(service.store.records(), before.as_slice());
}
