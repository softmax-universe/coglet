//! Test-only real native recording and replay inputs, not production CI evidence.
use coglet_hub::build::operator::NativeReplaySuite;
use coglet_hub::gate::{prediction::TryPrediction, rehearsal::Episode};
use coglet_runtime::{NativeEngine, Runtime};
use serde_json::{Value, json};
pub fn prediction() -> TryPrediction {
    serde_json::from_value(json!({"policy_version":"native-operator-v1", "within_steps":1,
        "max_surprise_rate":0,"expect":[{"id":"tick","start":"TryStart","when":[],
        "expect":[{"reading":{"field":"tick","pointer":"/events/0/kind"},"op":"Equals","value":"sensor.tick"}],
        "within_steps":1,"unless_changed":[]}]})).unwrap()
}
pub fn corpus(files: &std::collections::BTreeMap<String, String>) -> Episode {
    let code = hex::decode(&files["bin/step.wasm"]).unwrap();
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../conformance/abi/executable-archive.json"
    ))
    .unwrap();
    let archive = &cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "executable-provenance-control")
        .unwrap()["steps"][0]["send"]["trace"];
    let manifest: Value =
        serde_json::from_slice(&hex::decode(&files["manifest.json"]).unwrap()).unwrap();
    let mut setup = json!({"manifest":manifest});
    for field in [
        "initial_files",
        "initial_effect_ids",
        "initial_actions",
        "initial_inbox_wakes",
        "initial_timers",
        "initial_llm_requests",
    ] {
        setup[field] = archive[field].clone();
    }
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|path, _| !path.starts_with("/code/"));
    for (path, bytes) in files {
        setup["initial_files"][format!("/code/{path}")] = json!(bytes);
    }
    let mut runtime = Runtime::from_fixture(&setup).unwrap();
    let mut engine =
        NativeEngine::new(code, &setup["manifest"]["budgets"], 8_388_608, 65_536).unwrap();
    for step in 0..3 {
        let mut input = json!({});
        for field in [
            "trace_id", "coglet", "engine", "budgets", "grants", "events", "boundary",
        ] {
            input[field] = archive["records"][0][field].clone();
        }
        input["coglet"] = setup["manifest"]["id"].clone();
        input["budgets"] = setup["manifest"]["budgets"].clone();
        input["step"] = json!(step);
        input["seed"] = json!(7);
        input["logical_time"] = json!(10 + step);
        input["events"][0]["logical_time"] = json!(10 + step);
        input["events"][0]["seq"] = json!(step);
        input["previous"] = runtime
            .records()
            .last()
            .map(|r| r["record_hash"].clone())
            .unwrap_or(Value::Null);
        runtime.step(&input, &mut engine).unwrap();
    }
    Episode {
        archive: runtime.export_trace(&archive["trace_id"]).unwrap(),
        readings: vec![],
        expected: vec![],
        world: None,
    }
}
pub fn suite(episode: &Episode) -> NativeReplaySuite {
    NativeReplaySuite::new(
        "native-replay-v1".into(),
        vec![episode.clone()],
        prediction(),
    )
    .unwrap()
}
