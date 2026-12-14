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
