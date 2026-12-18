use super::*;

#[test]
fn receiver_runtime_250_steps_with_multimegabyte_code() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["initial_files"]["/code/bin/step.wasm"] = json!("ab".repeat(2 * 1024 * 1024));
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

// Measurement for the staged-inbox amplification issue; prints, asserts nothing
// about the limit. Run with `-- --ignored --nocapture staged_inbox_rows`.
#[test]
#[ignore = "measurement: staged inbox rows cost the whole inbox file per row"]
fn staged_inbox_rows_materialized_cost() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let hub = format!("hub:{}", "1".repeat(64));
    let now = setup["inputs"]["logical_time"].as_u64().unwrap();
    let size = |service: &RuntimeService| {
        crate::cbor_size(&serde_json::to_value(&service.state).unwrap()).unwrap()
    };
    // Stage `rows` 60 KiB messages with no step in between; stop at a refusal.
    let stage = |service: &mut RuntimeService, first: u64, rows: u64| -> u64 {
        for row in first..first + rows {
            let event = json!({"source":hub,"kind":"test.message","seq":row,"logical_time":now,
                "payload":{"text":"x".repeat(60 * 1024)},"correlation_id":format!("{row:032x}")});
            let mut next = service.state.clone();
            RuntimeService::stage_inbox(
                &mut next,
                event,
                now,
                "hub.inbox",
                &hub,
                &json!(format!("{row:032x}")),
            )
            .unwrap();
            let value = serde_json::to_value(&next).unwrap();
            if let Err(error) = service.store.commit(&value, None) {
                println!("  row {} refused: {error}", row - first + 1);
                return row - first;
            }
            service.state = next;
        }
        rows
    };
    let step = |service: &mut RuntimeService| {
        service
            .run_next(
                &setup["inputs"],
                &mut MockEngine::new(setup["guest_script"].clone()),
            )
            .map(|result| result.map(|r| r["journal"]["status"].clone()))
    };
    for (prior, rows) in [
        (0u64, 8u64),
        (0, 16),
        (0, 18),
        (0, 19),
        (0, 40),
        (16, 4),
        (16, 7),
        (16, 40),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.wal");
        let mut service = RuntimeService::open(&path, &setup, 512).unwrap();
        if prior > 0 {
            assert_eq!(stage(&mut service, 0, prior), prior);
            step(&mut service).unwrap().unwrap();
        }
        let inbox = service
            .state
            .runtime
            .files
            .files()
            .get("/data/inbox.jsonl")
            .map_or(0, |hex| hex.len() / 2);
        let wal = std::fs::metadata(&path).unwrap().len();
        println!("committed inbox {inbox} bytes, staging {rows} rows:");
        let staged = stage(&mut service, prior, rows);
        println!(
            "  staged {staged}: state={} wal+={}",
            size(&service),
            std::fs::metadata(&path).unwrap().len() - wal
        );
        println!("  next step: {:?}", step(&mut service));
    }
}
