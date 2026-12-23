//! Drive one launch through the same `Hosted` code on the production WAMR
//! interpreter: `native_parity LAUNCH.json SCRIPT.json`. Prints one JSON line
//! per step for comparison with what the browser reported.
//!
//! Only `compute_mode` differs from the browser launch. It names the engine's
//! accounting policy, so it has to.
use coglet_browser_core::Hosted;
use coglet_runtime::NativeEngine;
use serde_json::{Value, json};

fn load(path: &str) -> Value {
    serde_json::from_slice(&std::fs::read(path).expect(path)).expect(path)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut launch = load(&args[1]);
    launch["manifest"]["budgets"]["compute_mode"] = json!("wamr-2.4.3-fast-cumulative-v1");
    let dir = tempfile::tempdir().expect("tempdir");
    let mut hosted = Hosted::open(&dir.path().join("wal"), &launch, |code, budgets| {
        NativeEngine::new(code, budgets, 8 * 1024 * 1024, 64 * 1024)
    })
    .expect("open");
    for op in load(&args[2]).as_array().expect("script") {
        let now = op["now"].as_u64().expect("now");
        match op["op"].as_str().expect("op") {
            "deliver" => drop(hosted.deliver(op).expect("deliver")),
            "outcome" => drop(hosted.outcome(&op["outcome"], now).expect("outcome")),
            "step" => println!("{}", hosted.step(now).expect("step")),
            other => panic!("unknown op {other}"),
        }
    }
}
