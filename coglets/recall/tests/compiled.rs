mod support;
// Reuse the established restricted engine WASI host, not an ambient filesystem.
#[path = "../../fast-loop/tests/support/mod.rs"]
mod wasi;
use coglet_engine::{Engine, Instance, Limits, StepInput};
use coglet_engine_wamr::Wamr;
use coglet_engine_wasmtime::Wasmtime;
use coglet_recall::{INBOX, STATE};
use serde_json::json;
use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};
use support::*;
fn wasm() -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target =
        PathBuf::from(std::env::var_os("CARGO_TARGET_DIR").expect("private target required"))
            .join("recall-guest");
    assert!(
        Command::new("cargo")
            .current_dir(&root)
            .args([
                "rustc",
                "--locked",
                "--manifest-path",
                "coglets/recall/Cargo.toml",
                "--lib",
                "--release",
                "--target",
                "wasm32-wasip1",
                "--",
                "-C",
                "link-arg=--max-memory=16777216"
            ])
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .unwrap()
            .success()
    );
    let raw = std::fs::read(target.join("wasm32-wasip1/release/coglet_recall.wasm")).unwrap();
    coglet_transform::rewrite::rewrite(
        &raw,
        &coglet_transform::rewrite::Pins {
            max_bytes: 8 * 1024 * 1024,
            max_ops: 5_000_000,
            ..Default::default()
        },
    )
    .unwrap()
    .output
}
fn replay<E: Engine>(engine: E, code: &[u8]) -> Vec<Vec<u8>> {
    let limits = || Limits {
        compute_mode: engine.metadata().compute_mode.into(),
        compute: 500_000_000,
        memory_pages: 256,
        host_bytes: 8 * 1024 * 1024,
        runtime_bytes: 64 * 1024 * 1024,
        stack_bytes: 1024 * 1024,
        deadline: Instant::now() + Duration::from_secs(15),
    };
    let module = engine.load(code, &limits()).unwrap();
    let mut h = host();
    let mut install: coglet_recall::commands::Install =
        serde_json::from_slice(&h.files[coglet_recall::INSTALL]).unwrap();
    install.last_seen = true;
    h.files.insert(
        coglet_recall::INSTALL.into(),
        serde_json::to_vec(&install).unwrap(),
    );
    let mut states = vec![];
    let mut query = recall();
    query["embedding"] = json!("q");
    query["text"] = json!("");
    let commands = [
        remember("episode", false),
        json!({"op":"embed","key":"episode","vector":[10,0]}),
        json!({"op":"embed","key":"q","vector":[10,0]}),
        query,
        json!({"op":"unbidden","text":"blue moon","tags":[],"embedding":null,"seed":42}),
        json!({"op":"forget_faded"}),
        json!({"op":"look","thing":"chest","now":"full"}),
        json!({"op":"look","thing":"chest","now":"empty"}),
        json!({"op":"look","thing":"chest","now":"empty"}),
        json!({"op":"look","thing":"chest","now":null}),
        json!({"op":"look","thing":"chest","now":null}),
        json!({"op":"look","thing":"chest"}),
    ];
    for (n, c) in commands.into_iter().enumerate() {
        let e = append(&mut h, c, if n >= 5 { 1000 * 86_400_000 } else { 0 });
        let before = h.files.clone();
        let expected = run(&mut h, std::slice::from_ref(&e));
        let mut overlay = wasi::Overlay::new(before.clone(), false);
        let events = coglet_types::Value::serialized(&vec![e.clone()]).unwrap();
        let input = StepInput {
            events: coglet_types::encode("hub::hub-event-batch", &events).unwrap(),
            step: n as u64,
            logical_time: n as u64,
            seed: 42,
        };
        let outcome = engine
            .instantiate(&module, limits())
            .unwrap()
            .handle(input, &mut overlay);
        assert_eq!(
            outcome.result.is_ok(),
            expected.is_ok(),
            "step {n}: {outcome:?}"
        );
        assert!(overlay.calls.is_empty(), "no adapter/effects");
        if expected.is_ok() {
            assert_eq!(h.files, overlay.files);
        } else {
            assert_eq!(before, h.files);
        }
        assert!(h.files.contains_key(INBOX));
        states.push(h.files[STATE].clone());
        if n == 3 {
            let s = state(&h);
            let reply = serde_json::to_value(&s.replies).unwrap();
            assert_eq!(reply[0]["reply"]["hits"][0]["id"], "episode");
        }
        if (6..=10).contains(&n) {
            let reply = serde_json::to_value(&state(&h).replies).unwrap();
            let expected = match n {
                7 => json!({"thing":"chest","was":"full","now":"empty"}),
                9 => json!({"thing":"chest","was":"empty","now":null}),
                _ => json!(null),
            };
            assert_eq!(reply[0]["reply"], json!({"result":"diff","diff":expected}));
        }
        if n == 4 || n == 7 || n == 9 {
            // Duplicate wake: fresh instance, same committed bytes.
            let mut duplicate = wasi::Overlay::new(h.files.clone(), false);
            let input = StepInput {
                events: coglet_types::encode("hub::hub-event-batch", &events).unwrap(),
                step: 100,
                logical_time: 100,
                seed: 42,
            };
            let result = engine
                .instantiate(&module, limits())
                .unwrap()
                .handle(input, &mut duplicate);
            assert!(result.result.is_ok());
            assert_eq!(duplicate.files, h.files);
        }
    }
    states
}
#[test]
fn compiled_replay_matches_state_and_replies() {
    let code = wasm();
    let wamr = replay(Wamr::interpreter(), &code);
    assert_eq!(
        wamr,
        replay(Wamr::interpreter(), &code),
        "independent WAMR replay"
    );
    assert_eq!(wamr, replay(Wasmtime::default(), &code), "Wasmtime parity");
    assert_eq!(wamr.len(), 12);
    eprintln!(
        "12 compiled steps: WAMR replay + Wasmtime state/reply byte parity, {} qualified bytes",
        code.len()
    );
}
