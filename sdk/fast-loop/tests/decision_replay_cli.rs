use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::{Command, Output},
    sync::OnceLock,
};

fn binary() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let output = Command::new(env!("CARGO"))
            .args([
                "build",
                "--locked",
                "-p",
                "coglet-fast-loop",
                "--example",
                "decision_replay",
                "--message-format=json",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        // Cargo may relocate test executables into build/.../out; use its public
        // artifact message instead of assuming a target directory layout.
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find_map(|v| {
                (v["reason"] == "compiler-artifact" && v["target"]["name"] == "decision_replay")
                    .then(|| v["executable"].as_str().map(PathBuf::from))
                    .flatten()
            })
            .expect("example artifact")
    })
}
fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/decision_replay.json")).unwrap()
}
fn run_bytes(bytes: &[u8]) -> Output {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "decision-replay-{}-{}.json",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&path, bytes).unwrap();
    let output = Command::new(binary()).arg(&path).output().unwrap();
    std::fs::remove_file(path).unwrap();
    output
}
fn run(record: &Value) -> Value {
    let output = run_bytes(&serde_json::to_vec(record).unwrap());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
fn event(kind: &str, payload: Value, source: &str) -> Value {
    json!({"kind":kind,"source":format!("surface:{}",source.repeat(64)),
        "seq":0,"logical_time":0,"correlation_id":"0".repeat(32),"payload":payload})
}
fn stop() -> Value {
    event("decision.stop", json!({}), "a")
}
fn frame(n: u64) -> Value {
    event(
        "observe.frame",
        json!({"seq":n,"frame_ref":format!("pixel:{n}")}),
        "b",
    )
}
fn batch(step: u64, events: Vec<Value>) -> Value {
    json!({"step":step,"logical_time":step*1000,"events":events})
}
#[test]
fn command_replays_frames_and_structured_observations() {
    let report = run(&fixture());
    let steps = report["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3);
    assert_eq!(
        steps[0]["committed_actions"][0]["capability"],
        "decide.step"
    );
    assert_eq!(
        steps[0]["committed_actions"][0]["args"]["frames"][0]["frame_ref"],
        "pixel:1"
    );
    assert_eq!(steps[1]["committed_actions"].as_array().unwrap().len(), 3);
    assert_eq!(
        steps[2]["committed_actions"][0]["args"]["state"],
        json!({"flag":4,"player":1})
    );
    assert_eq!(steps[2]["committed_actions"][0]["args"]["revision"], 2);
    assert_eq!(report["final_held_inputs"].as_array().unwrap().len(), 3);
    assert_ne!(steps[0]["state_digest"], steps[1]["state_digest"]);
}
#[test]
fn newer_observation_prevents_old_result_actions() {
    let mut record = fixture();
    record["batches"][1]["events"]
        .as_array_mut()
        .unwrap()
        .push(frame(2));
    record["batches"][1]["events"]
        .as_array_mut()
        .unwrap()
        .push(frame(3));
    let report = run(&record);
    let step = &report["steps"][1];
    assert_eq!(step["committed_actions"].as_array().unwrap().len(), 1);
    assert_eq!(step["committed_actions"][0]["capability"], "decide.step");
    assert_eq!(step["committed_actions"][0]["args"]["frames"][0]["seq"], 3);
    assert_eq!(step["dropped_observations"], 2);
    assert_eq!(report["final_held_inputs"], json!([]));
}
#[test]
fn stop_in_same_batch_releases_all_held_inputs() {
    let mut record = fixture();
    let request = run(&record)["steps"][2]["committed_actions"][0].clone();
    let result = event(
        "decide.result",
        json!({"request_id":request["id"],"revision":2,
        "actions":record["batches"][1]["events"][0]["payload"]["actions"],
        "thought":null,"report":null}),
        "d",
    );
    let goal = record["batches"][0]["events"][0].clone();
    for events in [
        vec![result.clone(), goal.clone(), stop()],
        vec![stop(), goal, result],
    ] {
        let mut trial = record.clone();
        trial["batches"]
            .as_array_mut()
            .unwrap()
            .push(batch(4, events));
        let report = run(&trial);
        let actions = report["steps"][3]["committed_actions"].as_array().unwrap();
        assert_eq!(actions.len(), 3);
        assert!(actions.iter().all(|a| a["args"]["pressed"] == false));
        assert_eq!(report["final_held_inputs"], json!([]));
    }
    record["batches"]
        .as_array_mut()
        .unwrap()
        .push(batch(4, vec![stop()]));
    record["batches"]
        .as_array_mut()
        .unwrap()
        .push(batch(5, vec![frame(3)]));
    assert_eq!(run(&record)["steps"][4]["committed_actions"], json!([]));
}
#[test]
fn recorded_emit_refusal_rolls_back_entire_wake() {
    let mut record = fixture();
    record["batches"][1]["refuse_emit"] = json!("act.pointer");
    let retry = record["batches"][1]["events"].clone();
    record["batches"][2] = json!({"step":3,"logical_time":3000,"events":retry});
    let report = run(&record);
    let steps = &report["steps"];
    assert_eq!(steps[1]["outcome"], "rolled_back");
    assert_eq!(steps[1]["committed_actions"], json!([]));
    assert_eq!(steps[1]["proposed_actions"].as_array().unwrap().len(), 2);
    assert_eq!(steps[1]["state_digest"], steps[0]["state_digest"]);
    assert_eq!(steps[1]["held_inputs"], json!([]));
    assert_eq!(steps[2]["committed_actions"].as_array().unwrap().len(), 3);
    assert_eq!(report["final_held_inputs"].as_array().unwrap().len(), 3);
    // Refusing a later release must retain every held input, including one
    // whose release was staged before the refusal.
    record["batches"]
        .as_array_mut()
        .unwrap()
        .push(json!({"step":4,"logical_time":4000,
        "events":[stop()],"refuse_emit":"act.pointer"}));
    let report = run(&record);
    assert_eq!(report["steps"][3]["outcome"], "rolled_back");
    assert_eq!(
        report["steps"][3]["state_digest"],
        report["steps"][2]["state_digest"]
    );
    assert_eq!(report["final_held_inputs"].as_array().unwrap().len(), 3);
}
#[test]
fn malformed_final_batch_produces_no_partial_report() {
    let mut record = fixture();
    record["batches"].as_array_mut().unwrap().push(batch(
        4,
        vec![event(
            "observe.state",
            json!({"revision":3,"state":{}}),
            "b",
        )],
    ));
    let output = run_bytes(&serde_json::to_vec(&record).unwrap());
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let mut bytes = serde_json::to_vec(&fixture()).unwrap();
    bytes.extend_from_slice(b" PRIVATE_PAYLOAD");
    let output = run_bytes(&bytes);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("PRIVATE_PAYLOAD"));
}
#[test]
fn repeated_command_has_identical_state_and_action_digests() {
    let bytes = serde_json::to_vec(&fixture()).unwrap();
    let first = run_bytes(&bytes);
    let second = run_bytes(&bytes);
    assert!(first.status.success() && second.status.success());
    assert_eq!(first.stdout, second.stdout);
    let report: Value = serde_json::from_slice(&first.stdout).unwrap();
    for step in report["steps"].as_array().unwrap() {
        for key in ["state_digest", "action_digest", "proposed_action_digest"] {
            assert_eq!(step[key].as_str().unwrap().len(), 64);
        }
    }
}
#[test]
fn bounds_and_order_fail_without_payload_or_partial_output() {
    let mut cases = vec![
        vec![b' '; 1024 * 1024 + 1],
        format!("{}0{}", "[".repeat(33), "]".repeat(33)).into_bytes(),
    ];
    let mut too_many = fixture();
    too_many["batches"] = Value::Array((1..=129).map(|n| batch(n, vec![])).collect());
    cases.push(serde_json::to_vec(&too_many).unwrap());
    let mut unordered = fixture();
    unordered["batches"][2]["step"] = json!(1);
    cases.push(serde_json::to_vec(&unordered).unwrap());
    let mut missing = fixture();
    missing["config"].as_object_mut().unwrap().remove("seed");
    missing.as_object_mut().unwrap().remove("seed");
    cases.push(serde_json::to_vec(&missing).unwrap());
    for bytes in cases {
        let output = run_bytes(&bytes);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(output.stderr.len() < 100);
    }
}
