use coglet_guest_rust::explicit_state::{ExplicitState, PATH};
use coglet_llm::Call;
use coglet_llm::http::{Api, HttpConfig, pool::Prepared};
use coglet_llm::pool_http::Error;
use coglet_runtime::{NativeEngine, RuntimeService, cbor, digest};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};

fn setup(wasm: &[u8], owner: &str) -> Value {
    let cases: Vec<Value> = serde_json::from_slice(
        &fs::read(concat!(env!("COGLET_REPO"), "/conformance/abi/cases.json")).unwrap(),
    )
    .unwrap();
    let mut setup =
        cases.iter().find(|c| c["name"] == "no-effects").unwrap()["steps"][0]["send"].clone();
    let coglet = json!(format!("coglet:{}", owner.repeat(64)));
    setup["manifest"]["id"] = coglet.clone();
    setup["manifest"]["required_capabilities"] = json!(["llm.complete"]);
    setup["manifest"]["exclusive_outputs"] = json!([]);
    setup["manifest"]["budgets"] = json!({
        "compute_mode": coglet_engine_wamr::COMPUTE_MODE, "compute": 100_000_000,
        "memory_pages": 256, "wall_time_us": 5_000_000, "host_bytes": 4_000_000,
        "max_events": 16
    });
    setup["initial_timers"] = json!([]);
    setup["initial_effect_ids"]["timers"] = json!([]);
    setup["inputs"]["coglet"] = coglet;
    setup["inputs"]["grants"] = json!(["llm.complete"]);
    setup["inputs"]["budgets"] = setup["manifest"]["budgets"].clone();

    let files = &mut setup["initial_files"];
    files["/code/bin/step.wasm"] = json!(hex::encode(wasm));
    let provenance_path = "/code/build/provenance.cbor";
    let raw = hex::decode(files[provenance_path].as_str().unwrap()).unwrap();
    let mut provenance: Value = coglet_types::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap();
    provenance["rewritten_sha256"] = json!(digest(wasm));
    files[provenance_path] = json!(hex::encode(cbor(&provenance).unwrap()));
    setup
}

fn step(wal: &Path, setup: &Value, wasm: &[u8], owner: &str, seq: u64) -> Value {
    let mut service = RuntimeService::open(wal, setup, 128).unwrap();
    assert_eq!(service.records().len(), seq as usize - 1);
    let mut event = setup["inputs"]["events"][0].clone();
    event["seq"] = json!(seq);
    event["logical_time"] = json!(10 + seq);
    event["payload"] = json!({"owner": owner});
    service.enqueue(event).unwrap();
    let mut context = setup["inputs"].clone();
    context["logical_time"] = json!(10 + seq);
    let mut engine =
        NativeEngine::new(wasm.to_vec(), &context["budgets"], 32_000_000, 262_144).unwrap();
    let result = service.run_next(&context, &mut engine).unwrap().unwrap();
    assert_eq!(result["journal"]["status"], "committed", "{result}");
    result["journal"].clone()
}

#[test]
fn separate_wasi_namespaces_reopen_and_preserve_durable_slots_after_refusal() {
    let wasm = fs::read(env!("COGLET_EXPLICIT_STATE_WASM")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.wal");
    let b = dir.path().join("b.wal");
    let setup_a = setup(&wasm, "a");
    let setup_b = setup(&wasm, "b");

    let first_a = step(&a, &setup_a, &wasm, "a", 1);
    let first_b = step(&b, &setup_b, &wasm, "b", 1);
    assert_ne!(first_a["output_files"][PATH], first_b["output_files"][PATH]);
    for (wal, setup, owner, first) in [(&a, setup_a, "a", first_a), (&b, setup_b, "b", first_b)] {
        let bytes = hex::decode(first["output_files"][PATH].as_str().unwrap()).unwrap();
        let state = ExplicitState::from_canonical(&bytes).unwrap();
        assert_eq!(
            state.get("owner"),
            Some(&coglet_types::Value::Text(owner.into()))
        );

        // Fresh native engine and WAL owner. The guest asserts it loaded its own
        // value, then attempts an over-cap update before staging from the slot.
        let second = step(wal, &setup, &wasm, owner, 2);
        assert_eq!(second["input_files"][PATH], first["output_files"][PATH]);
        assert_eq!(second["output_files"][PATH], first["output_files"][PATH]);
        let reopened = RuntimeService::open(wal, &setup, 128).unwrap();
        assert_eq!(reopened.records().len(), 2);
        assert_eq!(
            reopened.records()[1]["output_files"][PATH],
            first["output_files"][PATH]
        );
        let prompt = format!(
            "original\n<explicit_state encoding=\"cbor-hex\">{}</explicit_state>",
            hex::encode(bytes)
        );
        for record in [first, second] {
            assert_eq!(
                record["llm_requests"][0]["input"],
                json!({"prompt": prompt})
            );
        }
    }
}

#[test]
fn real_provider_prepares_both_text_shapes_and_charges_the_entire_state() {
    let mut state = ExplicitState::new();
    let nested = (1..coglet_types::MAX_DEPTH).fold(coglet_types::Value::Null, |v, _| {
        coglet_types::Value::Array(vec![v])
    });
    state.set("deep", nested).unwrap();
    let suffix = format!(
        "\n<explicit_state encoding=\"cbor-hex\">{}</explicit_state>",
        hex::encode(state.canonical().unwrap())
    );
    for api in [Api::OpenAi, Api::Anthropic] {
        for input in [json!({"prompt":"🗺"}), json!({"system":"system","user":"🗺"})] {
            let split = input.get("system").is_some();
            let mut request = serde_json::from_value(json!({
                "id": "1".repeat(32), "correlation_id": "2".repeat(32),
                "capability": "llm.complete", "model": "fixture", "input": input
            }))
            .unwrap();
            state.inject(&mut request).unwrap();
            let request = serde_json::to_value(request).unwrap();
            let key = if split { "user" } else { "prompt" };
            assert_eq!(request["input"][key], format!("🗺{suffix}"));
            let limit = ("🗺".len() + suffix.len() + if split { "system".len() } else { 0 }) as u32;
            let call = Call {
                request,
                coglet: format!("coglet:{}", "a".repeat(64)),
                provider: "fixture".into(),
                ceiling: i64::MAX,
            };
            let config = |max_prompt_bytes| HttpConfig {
                api,
                endpoint: "http://127.0.0.1:1/v1/fixture".into(),
                model: "fixture".into(),
                secret_name: "fixture".into(),
                max_output_tokens: 16,
                max_prompt_bytes,
                input_micro_per_token: 1,
                output_micro_per_token: 1,
                timeout: Duration::from_secs(1),
            };
            let mut secret = |_: &str| Ok("fixture-secret".into());
            // This invokes the real HTTP body builder and serializes its output
            // to an opaque HTTP request. Preparation performs no socket I/O.
            assert!(Prepared::new(config(limit), &call, &mut secret).is_ok());
            assert!(matches!(
                Prepared::new(config(limit - 1), &call, &mut secret),
                Err(Error::InvalidRequest)
            ));
        }
    }
}
