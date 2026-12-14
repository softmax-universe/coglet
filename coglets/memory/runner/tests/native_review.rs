use coglet_memory::index::{Index, IndexedRecord, Origin, Provenance};
use coglet_runtime::{NativeEngine, Runtime, digest};
use serde_json::{Value, json};

#[test]
fn compiled_memory_guest_refuses_incomplete_pairs_and_impossible_cursor_with_independent_replay() {
    let wasm =
        std::fs::read(std::env::var("COGLET_MEMORY_WASM").expect("qualified Wasm path required"))
            .unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&wasm));
    let raw = hex::decode(
        setup["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut provenance: Value = coglet_types::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap();
    // The shared no-effects fixture keeps its historical 0.1 build record
    // (ADR-0031: retained roots stay readable); re-encode it under the same
    // closed profile so the runtime admits it through its historical reader.
    assert_eq!(provenance["version"], "0.1");
    provenance["rewritten_sha256"] = json!(digest(&wasm));
    setup["initial_files"]["/code/build/provenance.cbor"] = json!(hex::encode(
        coglet_types::encode_profile(&coglet_types::Value::serialized(&provenance).unwrap())
            .unwrap()
    ));
    setup["manifest"]["budgets"] = json!({"compute":100000000,"compute_mode":"wamr-2.4.3-fast-cumulative-v1","memory_pages":256,"wall_time_us":5000000,"max_events":16,"host_bytes":16000000});
    setup["manifest"]["required_capabilities"] = json!([]);
    setup["manifest"]["exclusive_outputs"] = json!([]);
    setup["manifest"]["subscriptions"] = json!([]);
    let imported = IndexedRecord {
        id: "imported".into(),
        text: "synthetic blue moon".into(),
        revision: 1,
        provenance: Provenance {
            origin: Origin::Imported,
            source_id: "synthetic-source".into(),
            source_generation: 1,
            owner_principal: "synthetic-owner".into(),
            scope: "synthetic-scope".into(),
        },
    };
    setup["initial_files"]["/code/memory/seed.json"] = json!(hex::encode(
        Index::build(1, vec![imported.clone()])
            .unwrap()
            .encode()
            .unwrap()
    ));
    let mut local = imported;
    local.id = "local".into();
    local.provenance.origin = Origin::Local;
    let commands = vec![
        json!({"version":1,"command":{"op":"write","record":local,"expected_revision":null}}),
        json!({"version":1,"command":{"op":"query","text":"moon blue","limit":8}}),
        json!({"version":1,"command":{"op":"query","text":"moon","limit":9}}),
    ];
    let mut inbox = Vec::new();
    let mut events = Vec::new();
    for (n, command) in commands.into_iter().enumerate() {
        let id = format!("{n:032x}");
        let source = setup["manifest"]["id"].clone();
        let event = json!({"source":source,"seq":n,"logical_time":n,"kind":"memory.command","payload":command,"correlation_id":id});
        let row = json!({"index":n,"id":id,"sender":source,"event":event});
        inbox.extend(serde_json::to_vec(&row).unwrap());
        inbox.push(b'\n');
        events.push(json!({"source":source,"seq":n,"logical_time":n,"kind":"runtime.inbox","payload":{"index":n,"id":id},"correlation_id":id}));
    }
    setup["initial_files"]["/data/inbox.jsonl"] = json!(hex::encode(inbox));
    setup["initial_inbox_wakes"] = json!([0, 1, 2]);
    let mut runtime = Runtime::from_fixture(&setup).unwrap();
    let mut records = Vec::new();
    let budgets = setup["manifest"]["budgets"].clone();
    // Runtime refuses skipped wake before guest execution: not guest authority.
    let mut skipped_inputs = setup["inputs"].clone();
    skipped_inputs["events"] = json!([events[1].clone()]);
    skipped_inputs["budgets"] = budgets.clone();
    skipped_inputs["grants"] = json!([]);
    let mut skipped_engine = NativeEngine::new(wasm.clone(), &budgets, 32000000, 262144).unwrap();
    let refusal = runtime
        .step(&skipped_inputs, &mut skipped_engine)
        .unwrap_err();
    assert!(
        refusal.contains("inbox wake absent or out of order"),
        "{refusal}"
    );
    println!("review runtime refusal before engine execution: {refusal}");
    for (n, event) in events.into_iter().enumerate() {
        let mut inputs = setup["inputs"].clone();
        inputs["step"] = json!(n);
        inputs["logical_time"] = json!(10 + n);
        inputs["budgets"] = budgets.clone();
        inputs["grants"] = json!([]);
        inputs["events"] = json!([event]);
        inputs["previous"] = records
            .last()
            .map(|r: &Value| r["record_hash"].clone())
            .unwrap_or(Value::Null);
        let mut engine = NativeEngine::new(wasm.clone(), &budgets, 32000000, 262144).unwrap();
        let result = runtime.step(&inputs, &mut engine).unwrap();
        let record = result["journal"].clone();
        assert_eq!(
            record["status"],
            if n == 2 { "aborted" } else { "committed" },
            "{result}"
        );
        assert!(record["usage"]["compute"].as_u64().unwrap() > 0);
        if n == 1 {
            let bytes = hex::decode(
                record["output_files"]["/data/memory-candidates.json"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            let output: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                output["replies"][0]["candidates"],
                json!([{"id":"imported","revision":1},{"id":"local","revision":1}])
            );
        }
        if n == 2 {
            assert_eq!(record["input_hash"], record["output_hash"]);
        }
        assert!(record["calls"].as_array().unwrap().is_empty());
        for field in ["actions", "logs", "timers", "llm_requests"] {
            assert!(
                record[field].as_array().unwrap().is_empty(),
                "{field}: {record}"
            );
        }
        println!(
            "step {n}: status={} compute={} output_hash={}",
            record["status"], record["usage"]["compute"], record["output_hash"]
        );
        records.push(record);
    }
    // Inject incomplete/corrupt snapshots from actual compiled query output.
    // Fixture admission succeeds; the guest must abort before staging anything.
    for mutation in [
        "healthy",
        "missing_state",
        "missing_candidates",
        "corrupt_candidates",
        "cursor",
        "stale_candidates",
    ] {
        let mut partial = setup.clone();
        partial["initial_files"] = records[1]["output_files"].clone();
        partial["initial_inbox_wakes"] = json!([2]);
        let files = partial["initial_files"].as_object_mut().unwrap();
        match mutation {
            "missing_state" => {
                files.remove("/data/memory-state.json");
            }
            "missing_candidates" => {
                files.remove("/data/memory-candidates.json");
            }
            "corrupt_candidates" => {
                files.insert(
                    "/data/memory-candidates.json".into(),
                    json!(hex::encode(b"not-json")),
                );
            }
            "stale_candidates" => {
                files.insert(
                    "/data/memory-candidates.json".into(),
                    records[0]["output_files"]["/data/memory-candidates.json"].clone(),
                );
            }
            "cursor" => {
                let old = String::from_utf8(
                    hex::decode(files["/data/memory-candidates.json"].as_str().unwrap()).unwrap(),
                )
                .unwrap();
                let new =
                    old.replacen("\"next_index\":2", "\"next_index\":18446744073709551615", 1);
                let state = String::from_utf8(
                    hex::decode(files["/data/memory-state.json"].as_str().unwrap()).unwrap(),
                )
                .unwrap();
                let state = state
                    .replacen("\"next_index\":2", "\"next_index\":18446744073709551615", 1)
                    .replace(
                        &serde_json::to_string(&old).unwrap(),
                        &serde_json::to_string(&new).unwrap(),
                    );
                files.insert("/data/memory-state.json".into(), json!(hex::encode(state)));
                files.insert(
                    "/data/memory-candidates.json".into(),
                    json!(hex::encode(new)),
                );
            }
            _ => {}
        }
        let mut reopened = Runtime::from_fixture(&partial).unwrap();
        let mut manage = setup["inputs"].clone();
        manage["budgets"] = budgets.clone();
        manage["grants"] = json!([]);
        manage["events"] = json!([{"source":setup["manifest"]["id"],"seq":10,"logical_time":0,"kind":"runtime.manage_step","payload":{},"correlation_id":"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"}]);
        let mut engine = NativeEngine::new(wasm.clone(), &budgets, 32000000, 262144).unwrap();
        let result = reopened.step(&manage, &mut engine).unwrap();
        let record = &result["journal"];
        assert_eq!(
            record["status"],
            if mutation == "healthy" {
                "committed"
            } else {
                "aborted"
            },
            "{mutation}: {result}"
        );
        assert_eq!(record["input_hash"], record["output_hash"], "{mutation}");
        assert_eq!(
            record["output_files"], partial["initial_files"],
            "{mutation}"
        );
        assert!(record["usage"]["compute"].as_u64().unwrap() > 0);
        for field in ["calls", "actions", "logs", "timers", "llm_requests"] {
            assert!(record[field].as_array().unwrap().is_empty());
        }
        let mut replay = Runtime::from_fixture(&partial).unwrap();
        let mut replay_engine =
            NativeEngine::new(wasm.clone(), &budgets, 32000000, 262144).unwrap();
        let hashes = replay
            .replay(std::slice::from_ref(record), &mut replay_engine)
            .unwrap();
        assert_eq!(
            hashes,
            vec![record["output_hash"].as_str().unwrap().to_string()]
        );
        println!(
            "repair {mutation}: status={} compute={} independent replay={hashes:?}",
            record["status"], record["usage"]["compute"]
        );
    }
    let mut replay = Runtime::from_fixture(&setup).unwrap();
    let mut engine = NativeEngine::new(wasm, &budgets, 32000000, 262144).unwrap();
    let hashes = replay.replay(&records, &mut engine).unwrap();
    assert_eq!(hashes.len(), 3);
    println!("independent compiled replay hashes={hashes:?}");
}
