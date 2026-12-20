#[path = "../../fast-loop/tests/support/mod.rs"]
mod support;
use coglet_engine::{Engine, Instance, Limits, StepInput};
use coglet_engine_wamr::Wamr;
use coglet_engine_wasmtime::Wasmtime;
use coglet_standing_rules::{INSTALL, RULE_STATE, STATE};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

const ID: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const HUB: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
fn wasm() -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let guest = root.join("coglets/standing-rules");
    let target = guest.join("target/wasm");
    assert!(
        Command::new("cargo")
            .current_dir(&root)
            .args(["rustc", "--locked", "--manifest-path"])
            .arg(guest.join("Cargo.toml"))
            .args([
                "--lib",
                "--release",
                "--target",
                "wasm32-wasip1",
                "-j",
                "4",
                "--",
                "-C",
                "link-arg=--max-memory=16777216"
            ])
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .unwrap()
            .success()
    );
    let original =
        std::fs::read(target.join("wasm32-wasip1/release/coglet_standing_rules.wasm")).unwrap();
    coglet_transform::rewrite::rewrite(
        &original,
        &coglet_transform::rewrite::Pins {
            max_bytes: 8 * 1024 * 1024,
            max_ops: 5_000_000,
            ..Default::default()
        },
    )
    .unwrap()
    .output
}
fn decode(call: &Value) -> Value {
    let hex = call["argument_hex"].as_str().unwrap();
    let bytes: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|offset| u8::from_str_radix(&hex[offset..offset + 2], 16).unwrap())
        .collect();
    let schema = match call["op"].as_str().unwrap() {
        "emit" => "common::action",
        "llm" => "abi::llm-request",
        "log" => "abi::log-entry",
        _ => panic!(),
    };
    coglet_types::decode_typed(schema, &bytes).unwrap()
}
#[derive(Debug, PartialEq)]
struct Recorded {
    files: BTreeMap<String, Vec<u8>>,
    effects: Vec<Value>,
    digest: String,
}
fn replay(engine: impl Engine, code: &[u8]) -> Vec<Recorded> {
    let config = json!({"coglet":ID,"observer":HUB,"writer":HUB,"gateway":HUB,"route":"fixture",
        "observation_kind":"fixture.state","actions":["fixture.stop"],"writable_verbs":["unlaw"],
        "watches":[{"name":"edge","expr":{"op":"Read","pointer":"/edge"},"every":1,"epsilon":0}],
        "laws":[{"name":"stop","watch":{"op":"Read","pointer":"/danger"},"program":[
            {"verb":"Act","capability":"fixture.stop","args":{"part":1}},
            {"verb":"Act","capability":"fixture.stop","args":{"part":2}}],"times":2,"rearm":2,"until":null}]});
    let mut files = BTreeMap::from([(INSTALL.into(), serde_json::to_vec(&config).unwrap())]);
    let limits = || Limits {
        compute_mode: engine.metadata().compute_mode.into(),
        compute: 100_000_000,
        memory_pages: 256,
        host_bytes: 4 * 1024 * 1024,
        runtime_bytes: 64 * 1024 * 1024,
        stack_bytes: 1024 * 1024,
        deadline: Instant::now() + Duration::from_secs(15),
    };
    let module = engine.load(code, &limits()).unwrap();
    let mut recorded: Vec<Recorded> = Vec::new();
    for (step, danger) in [
        true, false, true, false, false, true, true, false, false, true,
    ]
    .into_iter()
    .enumerate()
    {
        let event = json!({"source":HUB,"kind":"fixture.state","seq":step+1,"logical_time":step,
            "correlation_id":"00000000000000000000000000000001","payload":{"danger":danger,"edge":true}});
        let mut events = vec![event];
        if step == 2 {
            let id = "00000000000000000000000000000002";
            let row = json!({"index":0,"id":id,"sender":HUB,"event":{"source":HUB,"kind":"standing.rules","seq":1,"logical_time":step,"correlation_id":id,"payload":{"verb":"Unlaw","name":"stop"}}});
            let mut bytes = serde_json::to_vec(&row).unwrap();
            bytes.push(b'\n');
            files.insert("/data/inbox.jsonl".into(), bytes);
            events.insert(0, json!({"source":ID,"kind":"runtime.inbox","seq":1,"logical_time":step,"correlation_id":id,"payload":{"index":0,"id":id}}));
        }
        if step == 5 {
            let request = recorded
                .iter()
                .flat_map(|frame| &frame.effects)
                .find(|call| call["op"] == "llm")
                .map(decode)
                .unwrap();
            let id = "00000000000000000000000000000003";
            let row = json!({"index":1,"id":id,"sender":HUB,"event":{"source":HUB,"kind":"llm.reply","seq":2,"logical_time":step,"correlation_id":request["correlation_id"],"payload":{"request_id":request["id"],"status":"succeeded","output":{"text":json!({"verb":"Act","capability":"fixture.stop","args":{"part":3}}).to_string(),"input_tokens":1,"output_tokens":1}}}});
            let bytes = files.get_mut("/data/inbox.jsonl").unwrap();
            bytes.extend(serde_json::to_vec(&row).unwrap());
            bytes.push(b'\n');
            events.insert(0, json!({"source":ID,"kind":"runtime.inbox","seq":2,"logical_time":step,"correlation_id":id,"payload":{"index":1,"id":id}}));
        }
        let mut host = support::Overlay::new(files, false);
        let input = StepInput {
            events: coglet_types::encode(
                "hub::hub-event-batch",
                &coglet_fast_loop::json_to_cbor(&json!(events)).unwrap(),
            )
            .unwrap(),
            step: step as u64,
            logical_time: step as u64,
            seed: 42,
        };
        assert_eq!(
            engine
                .instantiate(&module, limits())
                .unwrap()
                .handle(input, &mut host)
                .result,
            Ok(()),
            "step {step}"
        );
        files = host.files;
        let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&files).unwrap()));
        recorded.push(Recorded {
            files: files.clone(),
            effects: host.calls,
            digest,
        });
    }
    recorded
}
#[test]
fn normalized_watch_prompt_replays_to_same_files_effects_and_digest() {
    let code = wasm();
    let wamr = replay(Wamr::interpreter(), &code);
    assert_eq!(wamr, replay(Wamr::interpreter(), &code));
    let wasmtime = replay(Wasmtime::default(), &code);
    assert_eq!(wasmtime, replay(Wasmtime::default(), &code));
    assert_eq!(wamr, wasmtime);
    let calls: Vec<_> = wamr.iter().flat_map(|frame| &frame.effects).collect();
    assert_eq!(calls.iter().filter(|call| call["op"] == "emit").count(), 5);
    let parts: Vec<_> = calls
        .iter()
        .filter(|call| call["op"] == "emit")
        .map(|call| decode(call)["args"]["part"].clone())
        .collect();
    assert_eq!(
        parts,
        vec![json!(1), json!(2), json!(1), json!(2), json!(3)]
    );
    assert_eq!(calls.iter().filter(|call| call["op"] == "llm").count(), 1);
    let input = decode(calls.iter().find(|call| call["op"] == "llm").unwrap())["input"].clone();
    assert_eq!(input.as_object().unwrap().len(), 1);
    assert!(input["prompt"].as_str().unwrap().contains("watch:edge"));
    let last = wamr.last().unwrap();
    assert!(last.files.contains_key(STATE) && last.files.contains_key(RULE_STATE));
    assert_eq!(
        serde_json::from_slice::<Value>(&last.files[RULE_STATE]).unwrap()["law_memory"]["stop"]["fired"],
        2
    );
}
