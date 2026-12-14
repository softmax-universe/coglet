use coglet_memory::index::{Index, IndexedRecord, Origin, Provenance};
use coglet_runtime::{NativeEngine, Runtime, digest};
use serde_json::{Value, json};

fn setup(wasm: &[u8]) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(wasm));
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
    provenance["rewritten_sha256"] = json!(digest(wasm));
    setup["initial_files"]["/code/build/provenance.cbor"] = json!(hex::encode(
        coglet_types::encode_profile(&coglet_types::Value::serialized(&provenance).unwrap())
            .unwrap()
    ));
    setup["manifest"]["budgets"] = json!({"compute":100000000,"compute_mode":"wamr-2.4.3-fast-cumulative-v1","memory_pages":256,"wall_time_us":5000000,"max_events":16,"host_bytes":16000000});
    setup["manifest"]["required_capabilities"] = json!([]);
    setup["manifest"]["exclusive_outputs"] = json!([]);
    setup["manifest"]["subscriptions"] = json!([]);
    setup
}

#[test]
fn compiled_memory_guest_journals_local_write_abort_and_independent_replay() {
    let wasm =
        std::fs::read(std::env::var("COGLET_MEMORY_WASM").expect("qualified Wasm path required"))
            .unwrap();
    let mut setup = setup(&wasm);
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
        println!(
            "step {n}: status={} compute={} output_hash={}",
            record["status"], record["usage"]["compute"], record["output_hash"]
        );
        records.push(record);
    }
    let mut replay = Runtime::from_fixture(&setup).unwrap();
    let mut engine = NativeEngine::new(wasm, &budgets, 32000000, 262144).unwrap();
    let hashes = replay.replay(&records, &mut engine).unwrap();
    assert_eq!(hashes.len(), 3);
    println!("independent compiled replay hashes={hashes:?}");
}
#[test]
fn compiled_coworld_write_query_abort_and_replay() {
    let wasm = std::fs::read(
        std::env::var("COGLET_COWORLD_WASM").expect("qualified coworld Wasm required"),
    )
    .unwrap();
    let mut setup = setup(&wasm);
    setup["manifest"]["budgets"]["compute"] = json!(2_000_000_000u64);
    setup["initial_files"]["/code/memory/coworld.json"] =
        json!(hex::encode(br#"{"coworld":"arena"}"#));
    let diff = json!({"voxels":[{"at":{"x":1,"y":0,"z":0},"block":"stone"}],"ground":null,"clear_ground":false,"structures":[],"remove_structures":[],"containers":[],"remove_containers":[],"landmarks":[],"remove_landmarks":[]});
    let commands = [
        json!({"method":"memory.write","coworld":"arena","expected_revision":0,"write":{"kind":"world","diff":diff}}),
        json!({"method":"memory.query","coworld":"arena","query":{"kind":"world","revision":1,"offset":0,"limit":64}}),
        json!({"method":"memory.query","coworld":"other","query":{"kind":"world"}}),
    ];
    let mut inbox = Vec::new();
    let mut events = Vec::new();
    for (n, command) in commands.into_iter().enumerate() {
        let id = format!("{n:032x}");
        let source = setup["manifest"]["id"].clone();
        let event = json!({"source":source,"seq":n,"logical_time":n,"kind":if n == 2 { "wrong.command" } else { "memory.command" },"payload":command,"correlation_id":id});
        let row = json!({"index":n,"id":id,"sender":source,"event":event});
        inbox.extend(serde_json::to_vec(&row).unwrap());
        inbox.push(b'\n');
        events.push(json!({"source":source,"seq":n,"logical_time":n,"kind":"runtime.inbox","payload":{"index":n,"id":id},"correlation_id":id}));
    }
    setup["initial_files"]["/data/inbox.jsonl"] = json!(hex::encode(inbox));
    setup["initial_inbox_wakes"] = json!([0, 1, 2]);
    let budgets = setup["manifest"]["budgets"].clone();
    let mut runtime = Runtime::from_fixture(&setup).unwrap();
    let mut records = Vec::new();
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
        assert!(record["calls"].as_array().unwrap().is_empty());
        if n == 1 {
            let bytes = hex::decode(
                record["output_files"]["/data/coworld-memory.json"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            let state: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                state["replies"][0]["value"]["records"][0]["value"]["block"],
                "stone"
            );
            assert_eq!(state["memory"]["revision"], 1);
        }
        if n == 2 {
            assert_eq!(record["input_hash"], record["output_hash"]);
        }
        println!(
            "coworld step {n}: {} compute={}",
            record["status"], record["usage"]["compute"]
        );
        records.push(record);
    }
    let mut replay = Runtime::from_fixture(&setup).unwrap();
    let mut engine = NativeEngine::new(wasm, &budgets, 32000000, 262144).unwrap();
    assert_eq!(replay.replay(&records, &mut engine).unwrap().len(), 3);
}
