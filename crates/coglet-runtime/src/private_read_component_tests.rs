// Included into `private_admission_tests` (shares its Node fixture).
include!("private_status_component_tests.rs");
include!("private_tail_component_tests.rs");
// Receiver read classification from retained provenance (ADR-0038). Component
// tests: the authenticated iroh path lives in `private_read_tests.rs`.

/// Drive one real committed step over the owner's admitted private speech and
/// consumed heard change; returns its journal step number.
fn commit_private_step(node: &Node) -> u64 {
    let mut context = node.setup["inputs"].clone();
    context["budgets"] = node.setup["manifest"]["budgets"].clone();
    if let Some(trace_id) = &node.lock().state.runtime.trace_id {
        context["trace_id"] = trace_id.clone();
    }
    let record = node
        .lock()
        .run_next(
            &context,
            &mut MockEngine::new(node.setup["guest_script"].clone()),
        )
        .unwrap()
        .unwrap();
    record["journal"]["step"].as_u64().unwrap()
}

/// Seed an installed target WAL with a REAL classified private history
/// (admitted through `record_surface_event` + `record_heard_read`, then one
/// really committed step), owner of `speech.position` at epoch one. Returns
/// (source, step). The process owning the WAL is gone on return, so a device
/// handler can open it.
pub(crate) fn seed_classified_heard(
    wal: &std::path::Path,
    coglet: &str,
    install: impl FnOnce(&mut RuntimeService),
) -> (String, u64) {
    seed_classified_heard_operation(wal, coglet, install, None)
}

pub(crate) fn seed_classified_heard_operation(
    wal: &std::path::Path,
    coglet: &str,
    install: impl FnOnce(&mut RuntimeService),
    operation: Option<&Value>,
) -> (String, u64) {
    seed_classified_history(wal, coglet, install, operation, None)
}

pub(crate) fn seed_classified_history(
    wal: &std::path::Path,
    coglet: &str,
    install: impl FnOnce(&mut RuntimeService),
    operation: Option<&Value>,
    script: Option<Value>,
) -> (String, u64) {
    let mut setup = setup(coglet);
    if let Some(script) = script {
        setup["guest_script"] = script;
    }
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| !p.starts_with("/data/"));
    let clock = Arc::new(AtomicU64::new(NOW));
    let mut service = RuntimeService::open(wal, &setup, 128).unwrap();
    install(&mut service);
    service
        .private_provision_owner(
            &src(),
            kinds(&["speech.position", "speech.start"]),
            Default::default(),
        )
        .unwrap();
    let sample = clock.clone();
    service.test_clock_sample = Some(Arc::new(move || {
        Ok(("test-boot".into(), sample.load(Ordering::SeqCst)))
    }));
    let node = Node {
        dir: tempfile::tempdir().unwrap(),
        coglet: coglet.into(),
        setup,
        clock,
        service: Some(Arc::new(Mutex::new(service))),
    };
    let session = node.connect(3, true);
    let heard = node.admit(&session, &position(1)).unwrap().unwrap();
    let read = json!({"item":ITEM,"played_ms":10,"text":"hello"});
    node.lock()
        .record_heard_read(&session, &heard, &read, 1, NOW)
        .unwrap();
    node.admit(&session, &start(2)).unwrap();
    if let Some(request) = operation {
        node.lock().test_private_step_admit(request);
    }
    let step = commit_private_step(&node);
    drop(session);
    (src(), step)
}

#[test]
fn receiver_read_classifies_private_artifacts_from_retained_provenance_only() {
    let coglet = id("coglet", 10);
    let dir = tempfile::tempdir().unwrap();
    let mut setup = setup(&coglet);
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| p.starts_with("/code/"));
    setup["manifest"]["subscriptions"] = json!(["speech.position", "speech.start", "sensor.tick"]);
    let clock = Arc::new(AtomicU64::new(NOW));
    let service = Node::open(&dir, &setup, &clock);
    let node = Node {
        dir,
        coglet: coglet.clone(),
        setup,
        clock,
        service: Some(service),
    };
    node.lock()
        .private_provision_owner(
            &src(),
            kinds(&["speech.position", "speech.start"]),
            Default::default(),
        )
        .unwrap();
    let session = node.connect(3, true);
    let heard = node.admit(&session, &position(1)).unwrap().unwrap();
    let read = json!({"item":ITEM,"played_ms":10,"text":"hello"});
    node.lock()
        .record_heard_read(&session, &heard, &read, 1, NOW)
        .unwrap();
    let heard_path = crate::heard::PATH;
    {
        // The heard archive is classified by accumulated file provenance.
        let guard = node.lock();
        let entry = &guard.state.private_file_provenance[heard_path];
        assert!(!entry.tainted && entry.sources.len() == 1 && !entry.hashes.is_empty());
    }
    node.admit(&session, &start(2)).unwrap();
    let step = commit_private_step(&node);
    let path = format!("@step/{step}");
    let mut guard = node.lock();
    let record = guard
        .store
        .records()
        .iter()
        .find(|r| r["step"] == step)
        .unwrap()
        .clone();
    assert!(RuntimeService::record_has_private_content(&record));
    assert_eq!(guard.state.private_step_provenance[&step].sources.len(), 2);

    // Unbound actor: refused uniformly, before existence/range checks, for the
    // private step record and the heard archive alike.
    for p in [path.as_str(), heard_path] {
        denied(guard.receiver_read_for("alice", p, 0, 1));
        denied(guard.receiver_read_for("alice", p, u64::MAX, 0));
    }
    guard.private_bind_actor(&src(), 1, "alice").unwrap();
    let ok = guard.receiver_read_for("alice", &path, 0, 65536).unwrap();
    assert!(
        ok["text"]
            .as_str()
            .is_some_and(|t| t.contains("speech.start"))
    );
    denied(guard.receiver_read_for("bob", &path, 0, 4096));
    // Revocation is immediate and exact.
    guard.private_unbind_actor(&src(), "alice").unwrap();
    denied(guard.receiver_read_for("alice", &path, 0, 4096));
    guard.private_bind_actor(&src(), 1, "alice").unwrap();
    guard.receiver_read_for("alice", &path, 0, 65536).unwrap();

    // The step carries the complete archive snapshot. A later non-speech
    // turn must preserve that dependency, not silently classify itself public.
    guard
        .enqueue(json!({"source":id("hub", 90),"seq":1,"logical_time":2000,
        "kind":"sensor.tick","payload":{},"correlation_id":"8".repeat(32)}))
        .unwrap();
    drop(guard);
    let later = commit_private_step(&node);
    let later_path = format!("@step/{later}");
    let mut guard = node.lock();
    let later_record = guard
        .store
        .records()
        .iter()
        .find(|r| r["step"] == later)
        .unwrap();
    assert!(
        !RuntimeService::record_has_private_content(later_record),
        "no private event or boundary this turn"
    );
    assert!(
        later_record["input_files"].get(heard_path).is_some(),
        "actual archive snapshot is retained"
    );
    denied(guard.receiver_read_for("bob", &later_path, 0, 4096));
    guard
        .receiver_read_for("alice", &later_path, 0, 65536)
        .unwrap();
    assert_eq!(
        guard.state.private_step_provenance[&later].sources,
        guard.state.private_step_provenance[&step].sources
    );
    // Unknown IDs within the SAME authorized prefix cannot reveal existence.
    for actor in ["alice", "bob"] {
        denied(guard.receiver_read_for(actor, "@step/999999", 0, 4096));
    }
    // Unknown arbitrary derived data/log exports are denied as a whole,
    // including to a current owner. Missing paths do not reveal existence.
    for path in ["/data/copied", "/logs/private", "/data/missing"] {
        denied(guard.receiver_read_for("alice", path, 0, 4096));
        denied(guard.receiver_read_for("bob", path, 0, 4096));
    }
    denied(guard.private_unclassified_export_gate());

    // The contribution keeps its OWN epoch: a newer ownership epoch never
    // inherits older bytes.
    guard.state.private_bindings.get_mut(&src()).unwrap().epoch = 2;
    denied(guard.receiver_read_for("alice", &path, 0, 4096));
    denied(guard.receiver_read_for("alice", &later_path, 0, 4096));
    guard.state.private_bindings.get_mut(&src()).unwrap().epoch = 1;
    guard.receiver_read_for("alice", &path, 0, 65536).unwrap();

    // Actual materialized bytes, not just an asserted taint bit: even the
    // bound owner cannot read a heard file whose bytes do not match provenance.
    let files = guard.state.runtime.files.clone();
    let mut replaced = files.files().clone();
    let altered = crate::heard::collect(
        None,
        &src(),
        &json!({"item":ITEM,"played_ms":10,"text":"different bytes"}),
        false,
    )
    .unwrap();
    replaced.insert(heard_path.into(), altered);
    guard.state.runtime.files = crate::Snapshot::new(replaced).unwrap();
    denied(guard.receiver_read_for("alice", heard_path, 0, 4096));
    guard.state.runtime.files = files;

    // Legacy/unknown: dropping the retained classification never makes it public.
    let kept = guard.state.private_step_provenance.clone();
    guard.state.private_step_provenance.clear();
    denied(guard.receiver_read_for("alice", &path, 0, 4096));
    // Tainted/mixed with an unclassified contribution is refused.
    let mut tainted = kept;
    tainted.get_mut(&step).unwrap().tainted = true;
    guard.state.private_step_provenance = tainted;
    denied(guard.receiver_read_for("alice", &path, 0, 4096));

    // Heard archive: an absent/legacy classification is refused for everyone.
    let kept = guard.state.private_file_provenance.clone();
    guard.state.private_file_provenance.clear();
    denied(guard.receiver_read_for("alice", heard_path, 0, 4096));
    guard.state.private_file_provenance = kept;

    // Legacy bytes already present before the first accumulation taint forever.
    let prov = guard.state.private_step_provenance[&step].sources[0].clone();
    let mut fresh = BTreeMap::new();
    let staged = StagedBoundary {
        changes: vec![],
        runtime: guard.state.runtime.clone(),
    };
    RuntimeService::private_file_note(
        &mut fresh,
        &guard.state.runtime,
        &staged,
        Some("00"),
        "01",
        &prov,
    );
    assert!(fresh[heard_path].tainted);

    // Missing predecessor provenance is sticky across a later public turn.
    guard.state.private_step_provenance.clear();
    guard
        .enqueue(json!({"source":id("hub", 90),"seq":2,"logical_time":3000,
        "kind":"sensor.tick","payload":{},"correlation_id":"9".repeat(32)}))
        .unwrap();
    drop(guard);
    let legacy_successor = commit_private_step(&node);
    let guard = node.lock();
    assert!(guard.state.private_step_provenance[&legacy_successor].tainted);
    denied(guard.receiver_read_for("alice", &format!("@step/{legacy_successor}"), 0, 4096));
}

#[test]
fn private_step_code_cut_numeric_collision_refuses_retained_exports() {
    let coglet = id("coglet", 10);
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("runtime.wal");
    let actor = id("hub", 80);
    let request = json!({"method":"manage.step","target":coglet,
        "correlation_id":"ab".repeat(16),"params":{},
        "context":{"actor":actor},"timeout_ms":10000});
    let mut derived_script = setup(&coglet)["guest_script"].clone();
    derived_script["writes"] = json!({"/data/derived-private":hex::encode("private-derived"),
        "/logs/private":hex::encode("private-log")});
    let (source, step) = seed_classified_history(
        &wal,
        &coglet,
        |service| {
            service
                .managed_install(&json!({"live_commit":"a".repeat(40)}), &"f".repeat(32))
                .unwrap();
            service.managed_start().unwrap();
        },
        Some(&request),
        Some(derived_script),
    );
    let mut config = setup(&coglet);
    config["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| !p.starts_with("/data/"));
    let mut service = RuntimeService::open(&wal, &config, 128).unwrap();
    service.private_bind_actor(&source, 1, &actor).unwrap();
    let op_id = request["correlation_id"].as_str().unwrap();
    let before = service.receiver_step_result(op_id).unwrap();
    assert!(
        service
            .private_step_export_gate(&actor, None, op_id)
            .is_ok()
    );
    assert!(
        service
            .receiver_read_for(&actor, &format!("@step/{step}"), 0, 65536)
            .is_ok()
    );
    assert_eq!(
        service
            .receiver_read_for(&actor, "/data/derived-private", 0, 65536)
            .unwrap()["text"],
        "private-derived"
    );
    let old_records = service.store.records().to_vec();
    assert!(service.private_status_gate(&actor).is_ok());
    assert!(service.private_tail_gate(&actor).is_ok());

    // A real signed, installed-code cut resets the ABI-local step counter but
    // leaves all prior journals and private source/epoch custody intact.
    let (mut files, base, _) = service.managed_patch_basis().unwrap();
    files.insert("revision.txt".into(), hex::encode("next"));
    let router = key(37);
    let mut patch = json!({"base":base,
        "revision":coglet_proto::manage_patch::code_tree_hash(&files).unwrap(),
        "generation":1,"files":[{"path":"revision.txt","bytes":hex::encode("next")}],
        "signature":"0".repeat(128)});
    let preimage = coglet_proto::manage_patch::Patch::from_value(patch.clone())
        .unwrap()
        .preimage(&router.public().to_string(), &coglet)
        .unwrap();
    patch["signature"] = json!(hex::encode(router.sign(&preimage).to_bytes()));
    let code: serde_json::Map<String, Value> = files
        .into_iter()
        .map(|(p, b)| (format!("/code/{p}"), json!(b)))
        .collect();
    let revision = CodeRevision::from_patch(
        json!({"manifest":config["manifest"],"initial_files":code}),
        patch,
        router.public().to_string(),
        "cd".repeat(16),
        "ef".repeat(32),
        ReceiptScope {
            actor: actor.clone(),
            ticket: None,
            method: "manage.patch".into(),
        },
    );
    service
        .complete_code_revision(&revision, &|| Ok(0))
        .unwrap();
    denied(service.receiver_read_for(&actor, "/data/derived-private", 0, 65536));
    denied(service.private_status_gate(&actor));
    denied(service.private_tail_gate(&actor));
    service.managed_start().unwrap();
    // The fresh segment delivers another truly admitted speech event.
    service.test_clock_sample = Some(Arc::new(|| Ok(("test-boot".into(), NOW))));
    let node = Node {
        dir,
        coglet: coglet.clone(),
        setup: config.clone(),
        clock: Arc::new(AtomicU64::new(NOW)),
        service: Some(Arc::new(Mutex::new(service))),
    };
    let session = node.connect(4, true);
    node.admit(&session, &start(3)).unwrap();
    let repeated = commit_private_step(&node);
    assert_eq!(
        repeated, step,
        "ABI step numbers really repeat across the cut"
    );
    let service = node.lock();
    assert_eq!(
        &service.store.records()[..old_records.len()],
        old_records.as_slice(),
        "historical journals unchanged"
    );
    assert_eq!(
        service
            .store
            .records()
            .iter()
            .filter(|r| r["step"] == step)
            .count(),
        2
    );
    // Neither old operation nor numeric path may use overwritten provenance.
    denied(service.private_step_export_gate(&actor, None, op_id));
    denied(service.private_status_gate(&actor));
    denied(service.private_tail_gate(&actor));
    denied(service.receiver_read_for(&actor, "/data/derived-private", 0, 65536));
    denied(service.receiver_read_for(&actor, &format!("@step/{step}"), 0, 65536));
    assert_eq!(
        service.receiver_step_result(op_id).unwrap(),
        before,
        "export refusal never rewrites original receipt"
    );
    drop(service);
    drop(session);
    // WAL reopen preserves the same refusal, not just an in-memory guard.
    let mut node = node;
    node.reopen();
    denied(node.lock().private_step_export_gate(&actor, None, op_id));
    denied(node.lock().private_status_gate(&actor));
    denied(node.lock().private_tail_gate(&actor));
    denied(
        node.lock()
            .receiver_read_for(&actor, "/data/derived-private", 0, 65536),
    );
    denied(
        node.lock()
            .receiver_read_for(&actor, &format!("@step/{step}"), 0, 65536),
    );
}

#[test]
fn private_derived_files_owner_only_exact_committed_output_and_restart() {
    let coglet = id("coglet", 10);
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("runtime.wal");
    let mut config = setup(&coglet);
    config["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| p.starts_with("/code/"));
    let mut script = config["guest_script"].clone();
    script["writes"] = json!({"/data/derived-private":hex::encode("private-derived"),
        "/logs/derived-private":hex::encode("private-log")});
    let (_, step) = seed_classified_history(&wal, &coglet, |_| {}, None, Some(script));
    let mut service = RuntimeService::open(&wal, &config, 128).unwrap();
    service.private_bind_actor(&src(), 1, "alice").unwrap();
    let records = service.store.records().to_vec();
    for (path, text) in [
        ("/data/derived-private", "private-derived"),
        ("/logs/derived-private", "private-log"),
    ] {
        assert_eq!(
            service.receiver_read_for("alice", path, 0, 65536).unwrap()["text"],
            text
        );
        denied(service.receiver_read_for("bob", path, 0, 65536));
        denied(service.receiver_read_for("bob", path, u64::MAX, 0));
        denied(service.receiver_read_for("alice", "/data/missing", 0, 1));
        // Whole-file custody, not just the requested page.
        let original = service.state.runtime.files.clone();
        let mut files = original.files().clone();
        files.insert(path.into(), hex::encode(format!("{text}-unclassified")));
        service.state.runtime.files = crate::Snapshot::new(files).unwrap();
        denied(service.receiver_read_for("alice", path, 0, 1));
        service.state.runtime.files = original;
    }
    let path = "/data/derived-private";
    service.private_unbind_actor(&src(), "alice").unwrap();
    denied(service.receiver_read_for("alice", path, 0, 1));
    service.private_bind_actor(&src(), 1, "alice").unwrap();
    let prov = service.state.private_step_provenance[&step].clone();
    service
        .state
        .private_step_provenance
        .get_mut(&step)
        .unwrap()
        .tainted = true;
    denied(service.receiver_read_for("alice", path, 0, 1));
    service
        .state
        .private_step_provenance
        .insert(step, prov.clone());
    service.state.private_step_provenance.clear();
    denied(service.receiver_read_for("alice", path, 0, 1));
    service.state.private_step_provenance.insert(step, prov);
    // A new epoch cannot inherit old guest output, even if ownership returns.
    service
        .state
        .private_bindings
        .get_mut(&src())
        .unwrap()
        .epoch = 2;
    denied(service.receiver_read_for("alice", path, 0, 1));
    service
        .state
        .private_bindings
        .get_mut(&src())
        .unwrap()
        .epoch = 1;
    assert_eq!(service.store.records(), records);
    drop(service);
    let service = RuntimeService::open(&wal, &config, 128).unwrap();
    assert_eq!(
        service.receiver_read_for("alice", path, 0, 65536).unwrap()["text"],
        "private-derived"
    );
    denied(service.receiver_read_for("bob", path, 0, 1));
    assert_eq!(service.store.records(), records);
}

#[test]
fn private_derived_files_unclassified_boundary_is_sticky_after_consumption() {
    let coglet = id("coglet", 10);
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("runtime.wal");
    let mut config = setup(&coglet);
    config["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| p.starts_with("/code/"));
    let mut script = config["guest_script"].clone();
    script["writes"] = json!({"/data/derived-private":hex::encode("private-derived")});
    seed_classified_history(&wal, &coglet, |_| {}, None, Some(script.clone()));
    let mut service = RuntimeService::open(&wal, &config, 128).unwrap();
    service.private_bind_actor(&src(), 1, "alice").unwrap();
    let path = "/data/derived-private";
    assert_eq!(
        service.receiver_read_for("alice", path, 0, 65536).unwrap()["text"],
        "private-derived"
    );
    let request = json!({"method":"manage.write","target":coglet,"correlation_id":"cd".repeat(16),
        "params":{"actor":id("hub",80),"path":"/data/unclassified", "text":"unknown origin",
        "expected_hash":service.receiver_snapshot().files.tree_hash().unwrap()},"timeout_ms":1000});
    service.receiver_admit(&request).unwrap();
    service
        .receiver_apply(request["correlation_id"].as_str().unwrap(), &|| Ok(()))
        .unwrap();
    assert!(service.state.staged_boundary.is_some());
    // Conservative target dependency tracking denies while any unclassified
    // boundary input is pending, even if another path's bytes are unchanged.
    denied(service.receiver_read_for("alice", path, 0, 1));
    let mut context = config["inputs"].clone();
    context["budgets"] = config["manifest"]["budgets"].clone();
    context["trace_id"] = service.state.runtime.trace_id.clone().unwrap();
    for n in 1..=2 {
        service
            .enqueue(json!({"source":id("hub",90),"seq":n,"logical_time":2000+n,
            "kind":"sensor.tick","payload":{},"correlation_id":"8".repeat(32)}))
            .unwrap();
        let record = service
            .run_next(&context, &mut MockEngine::new(script.clone()))
            .unwrap()
            .unwrap();
        let step = record["journal"]["step"].as_u64().unwrap();
        assert!(service.state.private_step_provenance[&step].tainted);
        assert!(service.state.staged_boundary.is_none());
        denied(service.receiver_read_for("alice", path, 0, 1));
        denied(service.receiver_read_for("alice", &format!("@step/{step}"), 0, 1));
    }
    drop(service);
    let service = RuntimeService::open(&wal, &config, 128).unwrap();
    denied(service.receiver_read_for("alice", path, 0, 1));
}
