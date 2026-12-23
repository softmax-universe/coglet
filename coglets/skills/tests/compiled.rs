//! The qualified Wasm on both engines (byte parity with the native entry) and in the real
//! transactional runtime. `coglets/skills/check.sh` builds the module and sets the path.
mod support;
#[allow(dead_code)]
#[path = "../../fast-loop/tests/support/mod.rs"]
mod wasi;

use coglet_engine::{Engine, Instance, Limits, StepInput};
use coglet_engine_wamr::Wamr;
use coglet_engine_wasmtime::Wasmtime;
use coglet_runtime::{NativeEngine, Runtime, digest};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use support::*;

fn wasm() -> Vec<u8> {
    std::fs::read(std::env::var("COGLET_SKILLS_WASM").expect("run coglets/skills/check.sh"))
        .unwrap()
}

fn manifest() -> Value {
    serde_json::from_str(include_str!("../manifest.json")).unwrap()
}

fn state_hash(files: &Files) -> String {
    coglet_fs::Snapshot::from_files(files.clone())
        .unwrap()
        .tree_hash()
        .to_string()
}

/// Runs wakes on a compiled engine under the manifest budgets.
fn compiled<E: Engine>(
    engine: E,
    code: &[u8],
) -> impl FnMut(Files, &[Value], u64, u64) -> Outcome1 {
    let limits = |engine: &E| Limits {
        compute_mode: engine.metadata().compute_mode.into(),
        compute: 1_000_000_000,
        memory_pages: 256,
        host_bytes: 16_000_000,
        runtime_bytes: 64 * 1024 * 1024,
        stack_bytes: 1024 * 1024,
        deadline: Instant::now() + Duration::from_secs(30),
    };
    let module = engine.load(code, &limits(&engine)).unwrap();
    move |files, events, step, time| {
        let mut host = wasi::Overlay::new(files.clone(), false);
        let input = StepInput {
            events: coglet_types::encode("hub::hub-event-batch", &profile(&json!(events))).unwrap(),
            step,
            logical_time: time,
            seed: SEED,
        };
        let outcome = engine
            .instantiate(&module, limits(&engine))
            .unwrap()
            .handle(input, &mut host);
        let ok = outcome.result.is_ok();
        let timers = host
            .calls
            .iter()
            .map(|c| {
                assert_eq!(c["op"], "timer", "no other effect imports");
                timer_from(&hex::decode(c["argument_hex"].as_str().unwrap()).unwrap())
            })
            .collect();
        Outcome1 {
            ok,
            files: if ok { host.files } else { files },
            timers: if ok { timers } else { vec![] },
        }
    }
}

#[test]
fn a_dense_lost_backlog_drains_within_the_manifest_budgets() {
    let code = wasm();
    let mut files = initial_files();
    let wakes = dense_backlog(&mut files);
    let mut wamr = compiled(Wamr::interpreter(), &code);
    let (mut got, mut want) = (files.clone(), files);
    for (step, wake) in wakes[wakes.len() - 2..].iter().enumerate() {
        let events = std::slice::from_ref(wake);
        let compiled = wamr(got, events, step as u64, 1_000_000);
        let native = native_step(want, events, step as u64, 1_000_000);
        assert!(compiled.ok && native.ok, "step {step}");
        assert_eq!(compiled.files, native.files, "step {step}");
        (got, want) = (compiled.files, native.files);
    }
}

#[test]
fn wamr_and_wasmtime_match_the_native_entry_byte_for_byte() {
    let code = wasm();
    let native = drive(native_step);
    for (engine, steps) in [
        ("wamr", drive(compiled(Wamr::interpreter(), &code))),
        ("wamr replay", drive(compiled(Wamr::interpreter(), &code))),
        ("wasmtime", drive(compiled(Wasmtime::default(), &code))),
    ] {
        assert_eq!(steps.len(), native.len());
        for (n, (got, want)) in steps.iter().zip(&native).enumerate() {
            assert_eq!(got.ok, want.ok, "{engine} step {n}");
            assert_eq!(got.files, want.files, "{engine} step {n}");
            assert_eq!(got.timers, want.timers, "{engine} step {n}");
            assert_eq!(
                state_hash(&got.files),
                state_hash(&want.files),
                "{engine} step {n}"
            );
        }
    }
}

#[test]
fn guest_reads_match_the_snapshot_view_without_touching_the_inbox() {
    let code = wasm();
    let mut files = initial_files();
    let commands = [
        envelope(&factory_put()),
        json!({"version":1,"command":"Summary"}),
        json!({"version":1,"command":{"Search":{"query":"pr"}}}),
        json!({"version":1,"command":{"Read":{"path":"git/pr"}}}),
    ];
    let wakes: Vec<Value> = commands
        .into_iter()
        .enumerate()
        .map(|(n, c)| inbox_row(&mut files, n as u64, c))
        .collect();
    let inbox = files["/data/inbox.jsonl"].clone();
    for mut engine in [
        Box::new(compiled(Wamr::interpreter(), &code))
            as Box<dyn FnMut(Files, &[Value], u64, u64) -> Outcome1>,
        Box::new(compiled(Wasmtime::default(), &code)),
    ] {
        let out = engine(files.clone(), &wakes, 0, 1_000_000);
        assert!(out.ok);
        assert_eq!(out.files["/data/inbox.jsonl"], inbox);
        let replies: Value =
            serde_json::from_slice(&out.files["/data/skills-replies.json"]).unwrap();
        let reply = |n: usize, kind: &str| replies["replies"][n]["outputs"][0][kind].clone();
        let snapshot = coglet_runtime::Snapshot::new(
            out.files
                .iter()
                .map(|(p, b)| (p.clone(), hex::encode(b)))
                .collect(),
        )
        .unwrap();
        let mut view = coglet_skills_host::SnapshotSkillsView::from_runtime_snapshot(&snapshot);
        let search = coglet_skills::SearchRequest {
            query: "pr".into(),
            ..Default::default()
        };
        assert_eq!(json!(view.summary().unwrap().0), reply(1, "Summary"));
        assert_eq!(
            json!(view.search(&search).unwrap().0),
            reply(2, "SearchResult")
        );
        assert_eq!(json!(view.read("git/pr").unwrap().0), reply(3, "Read"));
    }
}

fn setup(wasm: &[u8]) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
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
    provenance["rewritten_sha256"] = json!(digest(wasm));
    setup["initial_files"]["/code/build/provenance.cbor"] = json!(hex::encode(
        coglet_types::encode_profile(&coglet_types::Value::serialized(&provenance).unwrap())
            .unwrap()
    ));
    for key in [
        "budgets",
        "required_capabilities",
        "exclusive_outputs",
        "subscriptions",
    ] {
        setup["manifest"][key] = manifest()[key].clone();
    }
    setup
}

#[test]
fn runtime_commits_wakes_timer_rolls_back_and_replays() {
    assert_eq!(manifest()["version"], "1.0");
    let wasm = wasm();
    let mut setup = setup(&wasm);
    let source = setup["manifest"]["id"].clone();
    let commands = [
        envelope(&factory_put()),
        json!({"version":1,"command":{"Search":{"query":"pr"}}}),
        json!({"version":1,"command":{"Read":{"path":"git/pr"}}}),
        json!({"version":1,"command":{"DeprecateSkill":{"path":"git/pr"}}}),
        json!({"version":2,"command":"Summary"}),
        json!({"version":1,"command":"Summary"}),
    ];
    let mut files = Files::new();
    let wakes: Vec<Value> = commands
        .into_iter()
        .enumerate()
        .map(|(n, c)| {
            let mut wake = inbox_row(&mut files, n as u64, c);
            wake["source"] = source.clone();
            wake
        })
        .collect();
    // Rows name the runtime's own identity as sender.
    let inbox = String::from_utf8(files.remove("/data/inbox.jsonl").unwrap())
        .unwrap()
        .replace(SOURCE, source.as_str().unwrap());
    setup["initial_files"]["/data/inbox.jsonl"] = json!(hex::encode(inbox));
    setup["initial_inbox_wakes"] = json!([0, 1, 2, 3, 4, 5]);
    let budgets = setup["manifest"]["budgets"].clone();
    let mut runtime = Runtime::from_fixture(&setup).unwrap();
    let mut records: Vec<Value> = Vec::new();
    for n in 0..4 {
        let (time, events) = match n {
            0 => (1_000_000, wakes[..3].to_vec()),
            1 => {
                let timer = records[0]["timers"][0].clone();
                let at = timer["at"].as_u64().unwrap();
                let event = json!({"source":source,"seq":100,"logical_time":at,"kind":"runtime.timer","payload":{"id":timer["id"],"at":at},"correlation_id":timer["id"]});
                (at, vec![event])
            }
            2 => (
                records[1]["timers"][0]["at"].as_u64().unwrap() - 2,
                wakes[3..4].to_vec(),
            ),
            _ => (
                records[1]["timers"][0]["at"].as_u64().unwrap() - 1,
                wakes[4..].to_vec(),
            ),
        };
        let mut inputs = setup["inputs"].clone();
        inputs["step"] = json!(n);
        inputs["logical_time"] = json!(time);
        let mut step_budgets = budgets.clone();
        if n == 2 {
            // Starve one step: the runtime aborts it and consumes its wake.
            step_budgets["compute"] = json!(1000);
        }
        inputs["budgets"] = step_budgets.clone();
        inputs["grants"] = json!([]);
        inputs["events"] = json!(events);
        inputs["previous"] = records
            .last()
            .map(|r| r["record_hash"].clone())
            .unwrap_or(Value::Null);
        let mut engine =
            NativeEngine::new(wasm.clone(), &step_budgets, 32_000_000, 262_144).unwrap();
        let result = runtime.step(&inputs, &mut engine).unwrap();
        let record = result["journal"].clone();
        let want = if n == 2 { "aborted" } else { "committed" };
        assert_eq!(record["status"], want, "{result}");
        records.push(record);
    }
    assert!(
        records[1]["output_files"]
            .get("/data/stats/git/pr.json")
            .is_some()
    );
    // The starved deprecation changes nothing and is not redelivered.
    assert_eq!(records[2]["input_hash"], records[2]["output_hash"]);
    // The next step reports it, rejects the bad row and runs the one after.
    let replies = hex::decode(
        records[3]["output_files"]["/data/skills-replies.json"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let replies: Value = serde_json::from_slice(&replies).unwrap();
    let replies = replies["replies"].as_array().unwrap();
    assert_eq!(replies.len(), 3, "{replies:?}");
    assert!(replies[0]["outputs"][0]["Rejected"].is_object());
    assert!(replies[1]["outputs"][0]["Rejected"].is_object());
    assert_eq!(replies[2]["outputs"][0]["Summary"]["total_active"], 1);
    let mut fresh = Runtime::from_fixture(&setup).unwrap();
    let mut engine = NativeEngine::new(wasm, &budgets, 32_000_000, 262_144).unwrap();
    assert_eq!(fresh.replay(&records, &mut engine).unwrap().len(), 4);
}
