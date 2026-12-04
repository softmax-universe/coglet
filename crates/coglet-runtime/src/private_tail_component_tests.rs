// Component append-stream classification, NOT transport or ADR aggregate proof.
fn private_tail_fixture(wal: &std::path::Path, coglet: &str) -> (Value, u64) {
    let mut config = setup(coglet);
    config["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| p.starts_with("/code/"));
    let mut script = config["guest_script"].clone();
    script["writes"] = json!({"/logs/private":hex::encode("secret")});
    let (_, step) = seed_classified_history(wal, coglet, |_| {}, None, Some(script));
    (config, step)
}

#[test]
fn private_tail_classifies_ordered_wal_appends_owner_only_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("runtime.wal");
    let coglet = id("coglet", 10);
    let (config, _) = private_tail_fixture(&wal, &coglet);
    let mut service = RuntimeService::open(&wal, &config, 128).unwrap();
    service.private_bind_actor(&src(), 1, "alice").unwrap();
    let records = service.store.records().to_vec();
    let bytes = service.read_log(0, usize::MAX / 2).unwrap();
    assert!(!bytes.is_empty());
    assert!(!service.private_tail_gate("alice").unwrap().is_empty());
    denied(service.private_tail_gate("bob"));
    service.private_unbind_actor(&src(), "alice").unwrap();
    denied(service.private_tail_gate("alice"));
    service.private_bind_actor(&src(), 1, "alice").unwrap();
    assert!(service.private_tail_gate("alice").is_ok());
    assert_eq!(service.store.records(), records);
    drop(service);
    let service = RuntimeService::open(&wal, &config, 128).unwrap();
    assert!(!service.private_tail_gate("alice").unwrap().is_empty());
    denied(service.private_tail_gate("bob"));
    assert_eq!(service.read_log(0, usize::MAX / 2).unwrap(), bytes);
    assert_eq!(service.store.records(), records);
}
#[test]
fn private_tail_rejects_old_append_provenance_even_when_latest_step_is_classified() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("runtime.wal");
    let coglet = id("coglet", 10);
    let (config, first) = private_tail_fixture(&wal, &coglet);
    let mut service = RuntimeService::open(&wal, &config, 128).unwrap();
    service.private_bind_actor(&src(), 1, "alice").unwrap();
    let first_end = service.log_highwater();
    let mut context = config["inputs"].clone();
    context["budgets"] = config["manifest"]["budgets"].clone();
    context["trace_id"] = service.state.runtime.trace_id.clone().unwrap();
    let mut script = config["guest_script"].clone();
    script["writes"] = json!({"/logs/private":hex::encode("secret-later")});
    service
        .enqueue(json!({"source":id("hub",90),"seq":1,"logical_time":2001,
        "kind":"sensor.tick","payload":{},"correlation_id":"8".repeat(32)}))
        .unwrap();
    let result = service
        .run_next(&context, &mut MockEngine::new(script))
        .unwrap()
        .unwrap();
    let second = result["journal"]["step"].as_u64().unwrap();
    assert_ne!(first, second);
    assert!(service.log_highwater() > first_end);
    let ranges = service.store.private_log_records().to_vec();
    assert_eq!(ranges.len(), 2);
    assert_eq!(ranges[0].0, first_end);
    assert_eq!(ranges[1].0, service.log_highwater());
    let original = service.state.private_step_provenance[&first].clone();
    assert!(service.private_tail_gate("alice").is_ok());
    service
        .state
        .private_step_provenance
        .get_mut(&first)
        .unwrap()
        .tainted = true;
    assert!(
        service.private_status_gate("alice").is_ok(),
        "latest status alone is insufficient"
    );
    denied(service.private_tail_gate("alice"));
    service
        .state
        .private_step_provenance
        .insert(first, original.clone());
    service.state.private_step_provenance.remove(&first);
    denied(service.private_tail_gate("alice"));
    let mut stale = original.clone();
    stale.sources[0].ownership_epoch += 1;
    service.state.private_step_provenance.insert(first, stale);
    denied(service.private_tail_gate("alice"));
    service
        .state
        .private_step_provenance
        .insert(first, original);
    assert!(service.private_tail_gate("alice").is_ok());
    service
        .state
        .private_bindings
        .get_mut(&src())
        .unwrap()
        .epoch = 2;
    denied(service.private_tail_gate("alice"));
    service
        .state
        .private_bindings
        .get_mut(&src())
        .unwrap()
        .epoch = 1;
    drop(service);
    let service = RuntimeService::open(&wal, &config, 128).unwrap();
    assert_eq!(service.store.private_log_records(), ranges);
    assert!(service.private_tail_gate("alice").is_ok());
    denied(service.private_tail_gate("bob"));
}

#[test]
fn private_tail_initial_public_stream_never_upgrades_to_private_owner_authority() {
    let dir = tempfile::tempdir().unwrap();
    let coglet = id("coglet", 10);
    let mut config = setup(&coglet);
    config["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| p.starts_with("/code/"));
    config["guest_script"]["writes"] =
        json!({"/logs/private":hex::encode("private-after-admission")});
    let clock = Arc::new(AtomicU64::new(NOW));
    let service = Node::open(&dir, &config, &clock);
    let mut node = Node {
        dir,
        coglet,
        setup: config,
        clock,
        service: Some(service),
    };
    assert!(
        node.lock()
            .private_tail_sample_gate("alice", false)
            .unwrap()
            .is_empty()
    );
    node.lock()
        .private_provision_owner(
            &src(),
            kinds(&["speech.position", "speech.start"]),
            Default::default(),
        )
        .unwrap();
    node.lock().private_bind_actor(&src(), 1, "alice").unwrap();
    let session = node.connect(3, true);
    node.admit(&session, &start(1)).unwrap();
    commit_private_step(&node);
    assert!(node.lock().log_highwater() > 0);
    // Same actual classifier used by manage_tail's sample callback: a current
    // owner can open a NEW guarded stream, never upgrade an old public one.
    assert!(
        !node
            .lock()
            .private_tail_sample_gate("alice", true)
            .unwrap()
            .is_empty()
    );
    denied(node.lock().private_tail_sample_gate("alice", false));
    denied(node.lock().private_tail_sample_gate("bob", true));
    drop(session);
    node.reopen();
    assert!(node.lock().private_tail_sample_gate("alice", true).is_ok());
    denied(node.lock().private_tail_sample_gate("alice", false));
}
