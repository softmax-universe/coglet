use super::*;
use coglet_engine::{Engine, Instance, Limits, StepInput};
use coglet_engine_wamr::Wamr;
use coglet_engine_wasmtime::Wasmtime;
use std::{
    path::PathBuf,
    process::Command,
    sync::{Mutex, OnceLock},
};

static ENGINE_LOCK: Mutex<()> = Mutex::new(());

/// Compiled guest (same transform as the replay target) for the live Wasm entry.
fn wasm() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("target"))
            .join("fast-loop-guest");
        let status = Command::new("cargo")
            .current_dir(&root)
            .args([
                "rustc",
                "--locked",
                "-p",
                "coglet-fast-loop-reference",
                "--lib",
                "--release",
                "--target",
                "wasm32-wasip1",
                "-j",
                "8",
                "--",
                "-C",
                "link-arg=--max-memory=16777216",
            ])
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .expect("cargo and wasm32-wasip1 toolchain are required");
        assert!(status.success(), "compile reference guest");
        let original =
            std::fs::read(target.join("wasm32-wasip1/release/coglet_fast_loop_reference.wasm"))
                .unwrap();
        coglet_transform::rewrite::rewrite(
            &original,
            &coglet_transform::rewrite::Pins {
                max_bytes: 8 * 1024 * 1024,
                max_ops: 5_000_000,
                ..Default::default()
            },
        )
        .expect("R3 transform")
        .output
    })
}
/// One compiled-guest wake of `events` on a fresh instance: (emitted actions, handle time,
/// LLM import attempts including refused ones, any non-emit/non-llm import).
fn compiled<E: Engine>(
    engine: E,
    files: &BTreeMap<String, Vec<u8>>,
    events: &[Value],
    run: impl FnOnce(
        E::Instance,
        StepInput,
        &mut Overlay,
        &std::cell::Cell<Instant>,
    ) -> coglet_engine::StepOutcome,
) -> (Vec<Action>, Duration, usize) {
    let limits = || Limits {
        compute_mode: engine.metadata().compute_mode.into(),
        compute: 100_000_000,
        memory_pages: 256,
        host_bytes: 4 * 1024 * 1024,
        runtime_bytes: 64 * 1024 * 1024,
        stack_bytes: 1024 * 1024,
        deadline: Instant::now() + Duration::from_secs(10),
    };
    let module = engine.load(wasm(), &limits()).expect("qualified guest");
    let batch = cbor(&Value::Array(events.to_vec()));
    let input = StepInput {
        events: coglet_types::encode("hub::hub-event-batch", &batch).unwrap(),
        step: 1,
        logical_time: 1,
        seed: 42,
    };
    let instance = engine.instantiate(&module, limits()).unwrap();
    // The gateway is refused: any LLM attempt is counted and would fail the wake.
    let mut host = Overlay::new(files.clone(), true);
    let start = std::cell::Cell::new(Instant::now());
    let outcome = run(instance, input, &mut host, &start);
    let elapsed = start.get().elapsed();
    assert_eq!(outcome.result, Ok(()), "{:?}", host.calls);
    let actions = host
        .calls
        .iter()
        .map(|c| {
            assert_eq!(c["op"], "emit", "reflex path used import {c}");
            let hex = c["argument_hex"].as_str().unwrap();
            let bytes: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            coglet_types::decode_typed("common::action", &bytes).unwrap()
        })
        .collect();
    (actions, elapsed, host.llm_attempts)
}
fn wire(source: &str, kind: &str, p: Value) -> Value {
    json!({"source":source,"seq":1,"kind":kind,"logical_time":1,"payload":p,
        "correlation_id":"00000000000000000000000000000001"})
}

#[test]
fn compiled_guest_stop_and_hazard_reflexes_dispatch_under_50ms_with_zero_llm_and_memory_down() {
    let manifest: Value = serde_json::from_str(include_str!("../../manifest.json")).unwrap();
    let wall = Duration::from_micros(manifest["budgets"]["wall_time_us"].as_u64().unwrap());
    assert_eq!(wall, BUDGET, "manifest pins the 50ms dispatch budget");
    let _lock = ENGINE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut configured = BTreeMap::new();
    configured.insert(SAFETY.to_string(), safety_config());
    let cases = [
        (
            "stop",
            wire(USER, "user.request", json!({"intent":"stop"})),
            "body.stop",
        ),
        (
            "hazard",
            wire(WORLD, "world.observation", json!({"reflex":"hazard"})),
            "body.avoid",
        ),
    ];
    let mut measured = 0;
    // Both with and without a memory binding; neither ever receives a snapshot.
    for files in [BTreeMap::new(), configured] {
        for (name, ev, cap) in &cases {
            let runs: Vec<(Vec<Action>, Duration, usize)> = vec![
                // WAMR's handle also performs lazy native module loading. The
                // entry fence starts before the first guest instruction, excluding
                // admission/setup, never guest initialization or dispatch work.
                compiled(
                    Wamr::interpreter(),
                    &files,
                    std::slice::from_ref(ev),
                    |i, input, host, start| {
                        i.handle_at_entry(input, host, || {
                            start.set(Instant::now());
                            Ok::<_, std::convert::Infallible>(())
                        })
                        .unwrap()
                    },
                ),
                compiled(
                    Wasmtime::default(),
                    &files,
                    std::slice::from_ref(ev),
                    |i, input, host, _| i.handle(input, host),
                ),
            ];
            for (engine, (actions, elapsed, llm)) in ["wamr", "wasmtime"].into_iter().zip(runs) {
                eprintln!("fsf-1 {name} {engine} handle {elapsed:?}");
                assert_eq!(kinds(&actions), [*cap], "{name} must dispatch locally");
                assert_eq!(llm, 0, "{name}: zero LLM calls");
                assert!(
                    actions.iter().all(|a| !a.capability.starts_with("memory.")
                        && a.capability != "slow.route"
                        && a.capability != "llm.complete"),
                    "{name}: no remote memory or Slow Loop dependency"
                );
                assert!(
                    elapsed < BUDGET,
                    "{name}: dispatch {elapsed:?} >= {BUDGET:?}"
                );
                measured += 1;
            }
        }
    }
    assert_eq!(measured, 8);
}
