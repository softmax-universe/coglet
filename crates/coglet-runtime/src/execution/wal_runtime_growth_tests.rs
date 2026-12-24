use super::*;

fn large_code_setup(code_bytes: usize) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["initial_files"]["/code/bin/step.wasm"] = json!("ab".repeat(code_bytes));
    let mut provenance = crate::profile_codec::decode_build_record(
        &hex::decode(
            setup["initial_files"]["/code/build/provenance.cbor"]
                .as_str()
                .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    provenance["rewritten_sha256"] = json!(digest(
        &hex::decode(
            setup["initial_files"]["/code/bin/step.wasm"]
                .as_str()
                .unwrap()
        )
        .unwrap()
    ));
    setup["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(cbor(&provenance).unwrap()));
    setup
}

#[test]
fn receiver_runtime_250_steps_with_multimegabyte_code() {
    let setup = large_code_setup(2 * 1024 * 1024);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let mut service = RuntimeService::open(&path, &setup, 512).unwrap();
    let mut early = std::time::Duration::ZERO;
    let mut late = early;
    for step in 0..250u64 {
        let started = std::time::Instant::now();
        let event = json!({"source":format!("hub:{}", "1".repeat(64)),"kind":"test.message","seq":step,"logical_time":setup["inputs"]["logical_time"],"payload":{},"correlation_id":format!("{step:032x}")});
        RuntimeService::stage_inbox(
            &mut service.state,
            event,
            setup["inputs"]["logical_time"].as_u64().unwrap(),
            "hub.inbox",
            &format!("hub:{}", "1".repeat(64)),
            &json!(format!("{step:032x}")),
        )
        .unwrap();
        service
            .store
            .commit(&serde_json::to_value(&service.state).unwrap(), None)
            .unwrap();
        let result = service
            .run_next(
                &setup["inputs"],
                &mut MockEngine::new(setup["guest_script"].clone()),
            )
            .unwrap()
            .unwrap();
        assert_eq!(result["journal"]["status"], "committed");
        let elapsed = started.elapsed();
        if step < 50 {
            early += elapsed;
        }
        if step >= 200 {
            late += elapsed;
        }
        assert!(std::fs::metadata(&path).unwrap().len() < 20 * 1024 * 1024);
    }
    assert!(
        late < early * 4 + std::time::Duration::from_millis(100),
        "history-dependent latency: first50={early:?}, last50={late:?}"
    );
    let bytes = std::fs::metadata(&path).unwrap().len();
    println!("real service 250 steps WAL={bytes}; first50={early:?}, last50={late:?}");
    assert!(bytes < 20 * 1024 * 1024, "WAL grew to {bytes}");
    drop(service);
    let reopened = RuntimeService::open(&path, &setup, 512).unwrap();
    assert_eq!(reopened.records().len(), 250);
}

/// Issue #1231: every record names the whole file tree twice. Retained
/// history must hold each distinct file once, never rebuild whole records on
/// the live step paths, and still serve exactly the records the WAL holds.
#[test]
fn live_steps_retain_each_distinct_file_once_and_never_rebuild_history() {
    let rebuilds = || crate::journal::records::REBUILDS.with(|count| count.get());
    let setup = large_code_setup(1024 * 1024);
    let code = setup["initial_files"]["/code/bin/step.wasm"]
        .as_str()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let mut service = RuntimeService::open(&path, &setup, 512).unwrap();
    let event = |step: u64| {
        let mut event = setup["inputs"]["events"][0].clone();
        event["seq"] = json!(step);
        event["correlation_id"] = json!(format!("{step:032x}"));
        event
    };
    let compact = |service: &RuntimeService, step: u64| {
        assert!(!service.store.records_rebuilt(), "store, step {step}");
        assert_eq!(service.store.record_count() as u64, step + 1);
    };
    let mut results = Vec::new();
    let before = rebuilds();
    for step in 0..8 {
        service.enqueue(event(step)).unwrap();
        let engine = &mut MockEngine::new(setup["guest_script"].clone());
        let result = service.run_next(&setup["inputs"], engine).unwrap().unwrap();
        results.push(result["journal"].clone());
        compact(&service, step);
    }
    // The detached worker reconciles on its validated live prefix.
    #[cfg(feature = "native-engine")]
    let mut service = {
        let shared = std::sync::Arc::new(std::sync::Mutex::new(service));
        for step in 8..16 {
            let mut locked = shared.lock().unwrap();
            locked.enqueue(event(step)).unwrap();
            let run = locked.prepare_detached(&setup["inputs"]).unwrap().unwrap();
            drop(locked);
            let engine = &mut MockEngine::new(setup["guest_script"].clone());
            RuntimeService::execute_detached(&shared, run, engine, &|f| f(), &|_, _| Ok(()))
                .unwrap();
            let mut locked = shared.lock().unwrap();
            locked.detached_execution = false; // the scheduler's own release
            results.push(locked.store.record(step as usize).unwrap());
            compact(&locked, step);
            assert_eq!(locked.state.runtime.records.resident_rows(), 1);
        }
        let Ok(service) = std::sync::Arc::try_unwrap(shared) else {
            panic!("detached worker kept the service");
        };
        service.into_inner().unwrap()
    };
    let steps = results.len();
    // Counted where a slice is rebuilt, so a rebuild inside a step shows too.
    assert_eq!(rebuilds(), before, "a live step rebuilt whole history");
    for record in &results {
        assert_eq!(record["input_files"]["/code/bin/step.wasm"], code);
        assert_eq!(record["output_files"]["/code/bin/step.wasm"], code);
    }
    // 2 * steps snapshots of at least `code` bytes each, held in two histories.
    let mut seen = Vec::new();
    let stored = service.store.unshared_bytes(&mut seen);
    let live = service.state.runtime.records.unshared_bytes(&mut seen);
    println!("{steps} steps: store retains {stored} file bytes, runtime {live}");
    assert!(stored < code.len() * 3 / 2, "store retains {stored}");
    assert!(live < code.len() * 3 / 2, "runtime retains {live}");
    // Whole records remain available on request, until the next commit.
    assert_eq!(service.records(), results);
    assert_eq!(service.state.runtime.records(), results);
    assert!(service.store.records_rebuilt());
    assert_eq!(rebuilds(), before + 2);
    // Exports rebuild record by record and leave nothing behind either.
    let trace_id = setup["inputs"]["trace_id"].clone();
    let exported = service.state.runtime.export_trace(&trace_id).unwrap();
    assert_eq!(exported["records"], json!(results));
    assert_eq!(rebuilds(), before + 2);
    service.enqueue(event(steps as u64)).unwrap();
    assert!(!service.store.records_rebuilt());
    drop(service);
    // A reopened service validates by replay, one record at a time, and its
    // runtime history shares the store's files outright.
    let before = rebuilds();
    let reopened = RuntimeService::open(&path, &setup, 512).unwrap();
    assert_eq!(rebuilds(), before, "opening rebuilt whole history");
    assert!(!reopened.store.records_rebuilt());
    let mut seen = Vec::new();
    assert!(reopened.store.unshared_bytes(&mut seen) < code.len() * 3 / 2);
    assert_eq!(reopened.state.runtime.records.unshared_bytes(&mut seen), 0);
    assert_eq!(reopened.records(), results);
    assert_eq!(reopened.state.runtime.records(), results);
}

/// A service that only ever steps detached adopts each step through recovery,
/// which must release older records as the other step paths do.
#[cfg(all(unix, feature = "native-engine"))]
#[test]
fn detached_steps_keep_only_the_newest_record_in_memory() {
    let setup = large_code_setup(1024);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let service = RuntimeService::open(&path, &setup, 512).unwrap();
    let shared = std::sync::Arc::new(std::sync::Mutex::new(service));
    for step in 0..4u64 {
        let mut event = setup["inputs"]["events"][0].clone();
        event["seq"] = json!(step);
        event["correlation_id"] = json!(format!("{step:032x}"));
        let mut locked = shared.lock().unwrap();
        locked.enqueue(event).unwrap();
        let run = locked.prepare_detached(&setup["inputs"]).unwrap().unwrap();
        drop(locked);
        let engine = &mut MockEngine::new(setup["guest_script"].clone());
        RuntimeService::execute_detached(&shared, run, engine, &|f| f(), &|_, _| Ok(())).unwrap();
        let mut locked = shared.lock().unwrap();
        locked.detached_execution = false;
        assert_eq!(locked.state.runtime.records.resident_rows(), 1);
        // Surface01 adopts the step without reading history back.
        assert_eq!(locked.store.spill().unwrap().reads(), 0);
        #[cfg(feature = "private-ownership-foundation")]
        {
            locked.private_unclassified_export_gate().unwrap();
            assert_eq!(locked.store.spill().unwrap().reads(), 0);
        }
        assert_eq!(locked.records().len() as u64, step + 1);
        assert_eq!(locked.state.runtime.records(), locked.records());
        // The comparison above read history back; count the next step alone.
        break_reads(&locked);
    }
}

/// Only Surface01 adopts a detached step on its live prefix. Every other profile,
/// like a database commit, replays the journal, and must not write the history it
/// replayed to the scratch file again: that grows it quadratically.
#[cfg(all(unix, feature = "native-engine"))]
#[test]
fn replayed_steps_add_a_bounded_amount_to_the_scratch_file() {
    let mut setup = large_code_setup(1024);
    setup["contract_profile"] = json!(crate::ContractProfile::Surface02);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let service = RuntimeService::open(&path, &setup, 512).unwrap();
    let shared = std::sync::Arc::new(std::sync::Mutex::new(service));
    let mut written = Vec::new();
    for step in 0..24u64 {
        let mut event = setup["inputs"]["events"][0].clone();
        event["seq"] = json!(step);
        event["correlation_id"] = json!(format!("{step:032x}"));
        let mut locked = shared.lock().unwrap();
        locked.enqueue(event).unwrap();
        let run = locked.prepare_detached(&setup["inputs"]).unwrap().unwrap();
        drop(locked);
        let engine = &mut MockEngine::new(setup["guest_script"].clone());
        RuntimeService::execute_detached(&shared, run, engine, &|f| f(), &|_, _| Ok(())).unwrap();
        let mut locked = shared.lock().unwrap();
        locked.detached_execution = false;
        assert_eq!(locked.state.runtime.records.resident_rows(), 1);
        assert_eq!(locked.state.runtime.records(), locked.records());
        written.push(locked.store.spill().unwrap().written_bytes());
    }
    let early = written[7] - written[3];
    let late = written[23] - written[19];
    println!("scratch bytes per four steps: early {early}, late {late}");
    assert!(late < early * 3 / 2, "early {early}, late {late}");
}

/// A step must not store the installed code again, for small guests either:
/// full frames cost a 100 KiB guest about 1.7 MB per step.
#[test]
fn steps_of_a_small_guest_do_not_store_its_code_again() {
    let code_bytes = 100 * 1024;
    let setup = large_code_setup(code_bytes);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let mut service = RuntimeService::open(&path, &setup, 512).unwrap();
    service.store_deltas_from(16 * 1024);
    let start = std::fs::metadata(&path).unwrap().len();
    for step in 0..16u64 {
        let mut event = setup["inputs"]["events"][0].clone();
        event["seq"] = json!(step);
        event["correlation_id"] = json!(format!("{step:032x}"));
        service.enqueue(event).unwrap();
        let engine = &mut MockEngine::new(setup["guest_script"].clone());
        service.run_next(&setup["inputs"], engine).unwrap().unwrap();
    }
    let per_step = (std::fs::metadata(&path).unwrap().len() - start) / 16;
    println!("{code_bytes} byte guest: {per_step} WAL bytes per step");
    assert!(per_step < code_bytes as u64 / 10, "{per_step} per step");
    let state = serde_json::to_value(&service.state).unwrap();
    let records = service.records().to_vec();
    // A detached step commits through this writer and then keeps it.
    #[cfg(feature = "native-engine")]
    assert_eq!(service.store.detach_writer().unwrap().min_delta, 16 * 1024);
    drop(service);
    let reopened = RuntimeService::open(&path, &setup, 512).unwrap();
    assert_eq!(serde_json::to_value(&reopened.state).unwrap(), state);
    assert_eq!(reopened.records(), records);
}
