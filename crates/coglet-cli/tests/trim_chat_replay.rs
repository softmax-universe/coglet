//! Opt-in tool-result trimming through `coglet run` and `coglet replay`.
//!
//! Needs `cogletd` beside the `coglet` binary (or `COGLET_TEST_DAEMON`):
//! `cargo build -p coglet-runtime --features native-engine --bin cogletd`.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn ok(args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_coglet"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}
fn put(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}
fn coglet() -> String {
    format!("coglet:{}", iroh::SecretKey::from_bytes(&[9; 32]).public())
}

/// The id the guest gives its first effect of `step` (run seed 0).
fn request_id(step: u64) -> String {
    let mut hash = Sha256::new();
    hash.update(b"coglet-guest-id-v0");
    for value in [step, step, 0] {
        hash.update(value.to_be_bytes());
    }
    hex::encode(&hash.finalize()[..16])
}

/// One start event, then one model reply per step: five tool calls and a final
/// answer. `read` repeats its output; `status` changes it between calls.
fn events(trim: Option<Value>) -> Value {
    let event = |step: u64, kind: &str, payload: Value| {
        json!([{"kind":kind,"source":coglet(),"seq":step,"logical_time":step,
            "correlation_id":"1".repeat(32),"payload":payload}])
    };
    let start = trim.map_or(json!({}), |setting| json!({ "trim": setting }));
    let mut batches = vec![event(0, "chat.start", start)];
    let tools = ["read", "read", "status", "status", "read", ""];
    for (step, tool) in (1u64..).zip(tools) {
        let output = if tool.is_empty() {
            json!({"text":"done","stop_reason":"end_turn"})
        } else {
            json!({"tool_calls":[{"id":format!("call_{step}"),"name":tool,"input":{"path":"a"}}],
                "stop_reason":"tool_use"})
        };
        batches.push(event(
            step,
            "llm.reply",
            json!({"request_id":request_id(step - 1),"status":"succeeded","output":output}),
        ));
    }
    json!(batches)
}

/// Run the trace, replay it and return the input of each `llm.chat` request.
fn run_and_replay(dir: &Path, name: &str, trim: Option<Value>) -> Vec<Value> {
    let package = dir.join("package");
    let events_path = dir.join(format!("{name}-events.json"));
    let trace_path = dir.join(format!("{name}-trace.json"));
    put(&events_path, &events(trim));
    let daemon = std::env::var_os("COGLET_TEST_DAEMON")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_coglet")).with_file_name("cogletd"));
    assert!(
        daemon.is_file(),
        "build cogletd first: cargo build -p coglet-runtime --features native-engine"
    );
    let run = ok(&[
        "run",
        s(&package),
        "--events",
        s(&events_path),
        "--catalog",
        s(&dir.join("catalog.json")),
        "--grants",
        s(&dir.join("grants.json")),
        "--output",
        s(&trace_path),
        "--cogletd",
        s(&daemon),
    ]);
    let replay = ok(&["replay", s(&trace_path), "--package", s(&package)]);
    assert_eq!(replay["final_hash"], run["final_hash"]);
    assert_eq!(replay["state_hashes"].as_array().unwrap().len(), 7);

    let trace: Value = serde_json::from_slice(&fs::read(&trace_path).unwrap()).unwrap();
    let records = trace["records"].as_array().unwrap();
    assert!(records.iter().all(|r| r["status"] == "committed"));
    records
        .iter()
        .flat_map(|r| r["llm_requests"].as_array().unwrap())
        .map(|request| request["input"].clone())
        .collect()
}

fn build_package(d: &Path) {
    put(
        &d.join("manifest.json"),
        &json!({"version":"1.0","id":coglet(),"subscriptions":["chat.start","llm.reply"],
            "required_capabilities":["llm.chat"],"exclusive_outputs":[],
            "budgets":{"compute_mode":"wamr-2.4.3-fast-cumulative-v1","compute":100_000_000,
                "memory_pages":64,"host_bytes":1_000_000,"wall_time_us":2_000_000,"max_events":64}}),
    );
    put(
        &d.join("catalog.json"),
        &json!([{"events":["chat.start","llm.reply"],"reads":[],"actions":["llm.chat"],
            "exclusive":[]}]),
    );
    put(
        &d.join("grants.json"),
        &json!({"coglet":coglet(),"operations":["chat.start","llm.reply","llm.chat"],
            "resources":[]}),
    );
    fs::write(d.join("recipe"), b"trim replay test guest").unwrap();
    fs::write(d.join("policy"), b"unsigned local sandbox; no dispatch").unwrap();
    let target = d.join("target");
    let out = Command::new(env!("CARGO_BIN_EXE_coglet"))
        .args([
            "build",
            "--cargo-manifest",
            s(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/trim-guest/Cargo.toml")),
            "--target",
            "wasm32-wasip1",
            "--wasm",
            s(&target.join("wasm32-wasip1/release/cli_trim_guest.wasm")),
            "--manifest",
            s(&d.join("manifest.json")),
            "--source-tree",
            &"a".repeat(64),
            "--recipe",
            s(&d.join("recipe")),
            "--policy",
            s(&d.join("policy")),
            "--output",
            s(&d.join("package")),
        ])
        .env("CARGO_TARGET_DIR", &target)
        .env_remove("RUSTC_WRAPPER")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn outputs(input: &Value) -> Vec<&str> {
    input["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"][0]["text"].as_str().unwrap())
        .collect()
}
fn bytes(inputs: &[Value]) -> Vec<usize> {
    inputs.iter().map(|i| i.to_string().len()).collect()
}

#[test]
fn trimmed_chat_requests_are_smaller_and_replay_to_the_same_state_hash() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    build_package(d);

    let off = run_and_replay(d, "off", None);
    let trim = |cut: u64| Some(json!({"keep_recent":1,"prefix_cut_bytes":cut}));
    let on = run_and_replay(d, "on", trim(0));
    let warm = run_and_replay(d, "warm", trim(1));
    // Six requests; the last wake is the final answer and stages none.
    assert_eq!((off.len(), on.len(), warm.len()), (6, 6, 6));

    let full = outputs(&off[5]);
    assert_eq!(full.len(), 5);
    assert!(full.iter().all(|o| !o.starts_with("[trimmed")));
    assert_eq!(full[0], full[1]);
    assert_ne!(full[2], full[3]);

    assert_eq!(
        outputs(&on[5]),
        [
            "[trimmed duplicate of #5]",
            "[trimmed duplicate of #5]",
            "[trimmed superseded by #4]",
            full[3],
            full[4],
        ]
    );
    // Only tool-result text differs from the untrimmed request.
    let mut restored = on[5].clone();
    let tool_messages = restored["messages"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .filter(|m| m["role"] == "tool");
    for (message, output) in tool_messages.zip(&full) {
        message["content"][0]["text"] = json!(output);
    }
    assert_eq!(restored, off[5]);

    // A warm cut keeps the first result; later ones outside it still trim.
    assert_eq!(outputs(&warm[5])[0], full[0]);
    assert_eq!(outputs(&warm[5])[1..], outputs(&on[5])[1..]);

    let (off, on) = (bytes(&off), bytes(&on));
    assert_eq!(on[..2], off[..2]);
    assert!(on[5] < off[5]);
    println!("llm.chat input JSON bytes per request: off {off:?}, trimmed {on:?}");
}
