// Included into `private_admission_tests` (shares its Node fixture).
// Receiver read classification from retained provenance (ADR-0038). Component
// tests: the authenticated iroh path lives in `private_read_tests.rs`.

/// Drive one real committed step over the owner's admitted private speech and
/// consumed heard change; returns its journal step number.
fn commit_private_step(node: &Node) -> u64 {
    let mut context = node.setup["inputs"].clone();
    context["budgets"] = node.setup["manifest"]["budgets"].clone();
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
    let mut setup = setup(coglet);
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
