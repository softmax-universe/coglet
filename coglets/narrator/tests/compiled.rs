//! Actual Rust Wasm, restricted transactional WASI, fresh instance on every wake.
mod support;
#[path = "support/wasm.rs"]
mod guest;
#[path = "../../fast-loop/tests/support/mod.rs"]
mod wasi;
use coglet_engine::{Engine, Instance, Limits, StepInput};
use coglet_engine_wamr::Wamr;
use coglet_engine_wasmtime::Wasmtime;
use coglet_narrator::{CURSOR, DIARY, TRACE, output_path};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use guest::wasm;
use support::*;
fn profile(v: &Value) -> coglet_types::Value {
    use coglet_types::Value as C;
    match v {
        Value::Null => C::Null,
        Value::Bool(b) => C::Bool(*b),
        Value::Number(n) => C::Integer(n.as_u64().unwrap().into()),
        Value::String(s) => C::Text(s.clone()),
        Value::Array(a) => C::Array(a.iter().map(profile).collect()),
        Value::Object(m) => C::Map(
            m.iter()
                .map(|(k, v)| (C::Text(k.clone()), profile(v)))
                .collect(),
        ),
    }
}
fn wasm() -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"))
        .join("narrator-guest");
    assert!(
        Command::new("cargo")
            .current_dir(&root)
            .args([
                "rustc",
                "--locked",
                "-p",
                "coglet-narrator",
                "--lib",
                "--release",
                "--target",
                "wasm32-wasip1",
                "-j",
                "8",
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
        std::fs::read(target.join("wasm32-wasip1/release/coglet_narrator.wasm")).unwrap();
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
fn replay<E: Engine>(engine: E, code: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let limits = || Limits {
        compute_mode: engine.metadata().compute_mode.into(),
        compute: 100_000_000,
        memory_pages: 256,
        host_bytes: 4 * 1024 * 1024,
        runtime_bytes: 64 * 1024 * 1024,
        stack_bytes: 1024 * 1024,
        deadline: Instant::now() + Duration::from_secs(10),
    };
    let module = engine.load(code, &limits()).unwrap();
    let mut native = Overlay::default();
    let mut files = BTreeMap::new();
    let commands = [
        completion("r0", 10),
        json!({"op":"session_start","lines":50}),
        compact(),
        completion("r1", 11),
    ];
    for (n, command) in commands.into_iter().enumerate() {
        let (event, bytes) = frame(n as u64, command);
        native
            .files
            .entry("/data/inbox.jsonl".into())
            .or_default()
            .extend(&bytes);
        files
            .entry("/data/inbox.jsonl".into())
            .or_insert_with(Vec::new)
            .extend(&bytes);
        run(&mut native, std::slice::from_ref(&event)).unwrap();
        let mut host = wasi::Overlay::new(files.clone(), false);
        let input = StepInput {
            events: coglet_types::encode("hub::hub-event-batch", &profile(&json!([event])))
                .unwrap(),
            step: n as u64,
            logical_time: n as u64,
            seed: 42,
        };
        let outcome = engine
            .instantiate(&module, limits())
            .unwrap()
            .handle(input, &mut host);
        assert_eq!(outcome.result, Ok(()), "compiled step {n}");
        assert!(host.calls.is_empty(), "no model or effect imports");
        files = host.files;
        assert_eq!(
            files, native.files,
            "compiled/native exact bytes at step {n}"
        );
    }
    // A valid command followed by an invalid one must publish nothing, including cursor.
    let (a, bytes) = frame(4, json!({"op":"session_start","lines":50}));
    files.get_mut("/data/inbox.jsonl").unwrap().extend(bytes);
    let (b, bytes) = frame(5, json!({"op":"unknown"}));
    files.get_mut("/data/inbox.jsonl").unwrap().extend(bytes);
    let mut host = wasi::Overlay::new(files.clone(), false);
    let input = StepInput {
        events: coglet_types::encode("hub::hub-event-batch", &profile(&json!([a, b]))).unwrap(),
        step: 4,
        logical_time: 4,
        seed: 42,
    };
    assert!(
        engine
            .instantiate(&module, limits())
            .unwrap()
            .handle(input, &mut host)
            .result
            .is_err()
    );
    assert_eq!(
        files, host.files,
        "invalid batch must not even stage writes"
    );
    for path in [DIARY, TRACE, CURSOR, &output_path(1), &output_path(2)] {
        assert!(!files[path].is_empty());
    }
    files
}
fn summarize_replay<E: Engine>(engine: E, code: &[u8]) -> (BTreeMap<String, Vec<u8>>, Vec<Value>) {
    let limits = || Limits {
        compute_mode: engine.metadata().compute_mode.into(),
        compute: 100_000_000,
        memory_pages: 256,
        host_bytes: 4 * 1024 * 1024,
        runtime_bytes: 64 * 1024 * 1024,
        stack_bytes: 1024 * 1024,
        deadline: Instant::now() + Duration::from_secs(10),
    };
    let module = engine.load(code, &limits()).unwrap();
    let mut native = Overlay::default();
    let mut files = BTreeMap::new();
    let mut calls = Vec::new();
    let id = "00000000000000000000000000000001";
    for n in 0..6 {
        let (event, bytes) = match n {
            0 => frame(n, completion("r0", 10)),
            1 => frame(n, summarize()),
            2 => raw_frame(
                n,
                SOURCE,
                "llm.reply",
                json!({"request_id":id,"status":"succeeded","output":{"text":"forged"}}),
                &format!("{n:032x}"),
                id,
            ),
            3 | 4 => raw_frame(
                n,
                GATEWAY,
                "llm.reply",
                json!({"request_id":id,"status":"succeeded","output":{"text":"red moon"}}),
                &format!("{n:032x}"),
                id,
            ),
            _ => frame(n, completion("r1", 11)),
        };
        native
            .files
            .entry("/data/inbox.jsonl".into())
            .or_default()
            .extend(&bytes);
        files
            .entry("/data/inbox.jsonl".into())
            .or_insert_with(Vec::new)
            .extend(&bytes);
        run(&mut native, std::slice::from_ref(&event)).unwrap();
        let mut host = wasi::Overlay::new(files.clone(), false);
        let input = StepInput {
            events: coglet_types::encode("hub::hub-event-batch", &profile(&json!([event])))
                .unwrap(),
            step: n,
            logical_time: n,
            seed: 42,
        };
        assert_eq!(
            engine
                .instantiate(&module, limits())
                .unwrap()
                .handle(input, &mut host)
                .result,
            Ok(()),
            "compiled summarize {n}"
        );
        calls.extend(host.calls);
        files = host.files;
        assert_eq!(files, native.files, "exact native/compiled files at {n}");
        let expected: Vec<_> = native.llm.iter().map(|b| json!({"op":"llm","argument_hex":b.iter().map(|v| format!("{v:02x}")).collect::<String>()})).collect();
        assert_eq!(calls, expected, "exact model request bytes at {n}");
    }
    assert_eq!(calls.len(), 1);
    assert!(files.contains_key(&coglet_narrator::summarization::summary_path(1)));
    (files, calls)
}
#[test]
fn compiled_summarization_replay_matches_native_bytes_and_effects() {
    let code = wasm();
    let wamr = summarize_replay(Wamr::interpreter(), code);
    assert_eq!(wamr, summarize_replay(Wamr::interpreter(), code));
    assert_eq!(wamr, summarize_replay(Wasmtime::default(), code));
}

#[test]
fn compiled_replay_matches_diary_trace_and_request_bytes() {
    let code = wasm();
    let wamr = replay(Wamr::interpreter(), code);
    assert_eq!(
        wamr,
        replay(Wamr::interpreter(), code),
        "WAMR deterministic replay"
    );
    assert_eq!(wamr, replay(Wasmtime::default(), code), "Wasmtime parity");
}
