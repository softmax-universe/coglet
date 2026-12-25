//! A staged compaction summary waits for cache expiry (or the hard ceiling)
//! before it reaches the next `llm.complete`, through `coglet run` and
//! `coglet replay`. Expiry and occupancy are recorded inputs; provider cache
//! hits are not measured.
//!
//! Needs `cogletd` beside the `coglet` binary (or `COGLET_TEST_DAEMON`):
//! `cargo build -p coglet-runtime --features native-engine --bin cogletd`.
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const SOURCE: &str = "old turn one\nold turn two\nKEEP newest turn\n";
const COMPACTED: &str = "SUMMARY of old turns\nKEEP newest turn\n";
const SUMMARY: &str = "SUMMARY of old turns\n";
const TIMES: [u64; 6] = [10, 50, 99, 100, 101, 200];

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

/// One wake per time in `TIMES`; the first carries the compaction setting.
fn events(compaction: Option<Value>, used: [u64; 6]) -> Value {
    let batches: Vec<Value> = (0u64..)
        .zip(TIMES.into_iter().zip(used))
        .map(|(step, (time, used))| {
            let mut payload = json!({ "used": used });
            let kind = if step == 0 {
                if let Some(setting) = &compaction {
                    payload["compaction"] = setting.clone();
                }
                "chat.start"
            } else {
                "chat.tick"
            };
            json!([{"kind":kind,"source":coglet(),"seq":step,"logical_time":time,
                "correlation_id":"1".repeat(32),"payload":payload}])
        })
        .collect();
    json!(batches)
}

struct Run {
    /// `input` of each `llm.complete` request, one per wake.
    complete: Vec<Value>,
    /// `input` of each `llm.chat` request, one per wake.
    chat: Vec<Value>,
    decisions: Vec<String>,
}
impl Run {
    fn prompts(&self) -> Vec<&str> {
        self.complete
            .iter()
            .map(|input| input["prompt"].as_str().unwrap())
            .collect()
    }
    fn systems(&self) -> Vec<&str> {
        self.chat
            .iter()
            .map(|input| input["system"][0]["text"].as_str().unwrap())
            .collect()
    }
}

fn run_and_replay(dir: &Path, name: &str, events: &Value) -> Run {
    let package = dir.join("package");
    let events_path = dir.join(format!("{name}-events.json"));
    let trace_path = dir.join(format!("{name}-trace.json"));
    put(&events_path, events);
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
    assert_eq!(
        replay["state_hashes"].as_array().unwrap().len(),
        TIMES.len()
    );

    let trace: Value = serde_json::from_slice(&fs::read(&trace_path).unwrap()).unwrap();
    let records = trace["records"].as_array().unwrap();
    assert!(records.iter().all(|r| r["status"] == "committed"));
    let inputs = |capability: &str| -> Vec<Value> {
        records
            .iter()
            .flat_map(|r| r["llm_requests"].as_array().unwrap())
            .filter(|request| request["capability"] == capability)
            .map(|request| request["input"].clone())
            .collect()
    };
    Run {
        complete: inputs("llm.complete"),
        chat: inputs("llm.chat"),
        decisions: records
            .iter()
            .flat_map(|r| r["logs"].as_array().unwrap())
            .map(|entry| entry["message"].as_str().unwrap().to_owned())
            .collect(),
    }
}

fn build_package(d: &Path) {
    put(
        &d.join("manifest.json"),
        &json!({"version":"1.0","id":coglet(),"subscriptions":["chat.start","chat.tick"],
            "required_capabilities":["llm.chat","llm.complete"],"exclusive_outputs":[],
            "budgets":{"compute_mode":"wamr-2.4.3-fast-cumulative-v1","compute":100_000_000,
                "memory_pages":64,"host_bytes":1_000_000,"wall_time_us":2_000_000,"max_events":64}}),
    );
    put(
        &d.join("catalog.json"),
        &json!([{"events":["chat.start","chat.tick"],"reads":[],
            "actions":["llm.chat","llm.complete"],"exclusive":[]}]),
    );
    put(
        &d.join("grants.json"),
        &json!({"coglet":coglet(),
            "operations":["chat.start","chat.tick","llm.chat","llm.complete"],"resources":[]}),
    );
    fs::write(d.join("recipe"), b"prefix compaction replay test guest").unwrap();
    fs::write(d.join("policy"), b"unsigned local sandbox; no dispatch").unwrap();
    let target = d.join("target");
    let out = Command::new(env!("CARGO_BIN_EXE_coglet"))
        .args([
            "build",
            "--cargo-manifest",
            s(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/prefix-guest/Cargo.toml")),
            "--target",
            "wasm32-wasip1",
            "--wasm",
            s(&target.join("wasm32-wasip1/release/cli_prefix_guest.wasm")),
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

#[test]
fn staged_summary_waits_for_expiry_or_ceiling_and_replays_to_the_same_state_hash() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    build_package(d);

    let low = [10; 6];
    let off = run_and_replay(d, "off", &events(None, low));
    let control = run_and_replay(d, "control", &events(Some(json!({"expires":100})), low));
    let expiry = run_and_replay(
        d,
        "expiry",
        &events(Some(json!({"expires":100,"summary":SUMMARY})), low),
    );
    // The cache never expires here: only the 90% ceiling can activate.
    let ceiling = run_and_replay(
        d,
        "ceiling",
        &events(
            Some(json!({"expires":1000,"summary":SUMMARY})),
            [10, 89, 90, 95, 10, 10],
        ),
    );
    for run in [&off, &control, &expiry, &ceiling] {
        assert_eq!((run.complete.len(), run.chat.len()), (6, 6));
    }

    // Without the setting, or without a summary, the prefix never changes.
    assert!(off.decisions.is_empty());
    assert!(off.systems().iter().all(|system| *system == SOURCE));
    assert_eq!(off.prompts()[0], format!("{SOURCE}turn 0\n"));
    assert_eq!(control.complete, off.complete);
    assert_eq!(control.chat, off.chat);

    for (run, swap) in [(&expiry, 3), (&ceiling, 2)] {
        // Warm requests are those of the no-summary control.
        assert_eq!(run.complete[..swap], control.complete[..swap]);
        assert_eq!(run.chat[..swap], control.chat[..swap]);
        // The swap reaches the requests of the same wake and stays.
        for (step, (prompt, system)) in run.prompts().into_iter().zip(run.systems()).enumerate() {
            let prefix = if step < swap { SOURCE } else { COMPACTED };
            assert_eq!(system, prefix, "step {step}");
            assert_eq!(prompt, format!("{prefix}turn {step}\n"), "step {step}");
        }
        assert_eq!(
            run.decisions.iter().filter(|d| *d == "Activated").count(),
            1
        );
        assert_eq!(run.decisions[swap], "Activated");
    }
    assert_eq!(
        expiry.decisions,
        [
            "Preserved",
            "Preserved",
            "Preserved",
            "Activated",
            "NeedsSummary",
            "NeedsSummary"
        ]
    );
    assert_eq!(
        ceiling.decisions,
        [
            "Preserved",
            "Preserved",
            "Activated",
            "NeedsSummary",
            "Preserved",
            "Preserved"
        ]
    );
}
