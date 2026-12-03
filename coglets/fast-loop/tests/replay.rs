//! Compiles the actual Rust guest and runs fresh instances of both qualified
//! engines over the same recorded batches/inbox bytes. This is not a native mock.
mod support;
use coglet_engine::{Engine, Instance, Limits, StepInput};
use coglet_engine_wamr::Wamr;
use coglet_engine_wasmtime::Wasmtime;
use coglet_fast_loop::policy::{
    INBOX_PATH, POLICY_INSTALL_KIND, POLICY_STATE_PATH, SURFACE_STATE_PATH, SurfaceState,
};
use coglet_fast_loop_reference::{AUTHORITY, COGLET};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    process::Command,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use support::Overlay;
static ENGINE_LOCK: Mutex<()> = Mutex::new(());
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
#[derive(Clone)]
struct Frame {
    events: Vec<Value>,
    append: Option<Vec<u8>>,
    refuse: bool,
}
/// Explicit JSON -> profile CBOR conversion. Never route `serde_json::Value`
/// through serde into CBOR: workspace feature unification turns on
/// `serde_json/arbitrary_precision`, which serializes numbers as private maps.
fn profile(value: &Value) -> coglet_types::Value {
    use coglet_types::Value as Cbor;
    match value {
        Value::Null => Cbor::Null,
        Value::Bool(b) => Cbor::Bool(*b),
        Value::Number(n) => match (n.as_u64(), n.as_i64()) {
            (Some(u), _) => Cbor::Integer(u.into()),
            (None, Some(i)) => Cbor::Integer(i.into()),
            _ => panic!("profile values are integers only: {n}"),
        },
        Value::String(s) => Cbor::Text(s.clone()),
        Value::Array(items) => Cbor::Array(items.iter().map(profile).collect()),
        Value::Object(map) => Cbor::Map(
            map.iter()
                .map(|(k, v)| (Cbor::Text(k.clone()), profile(v)))
                .collect(),
        ),
    }
}
fn ev(kind: &str, payload: Value) -> Value {
    json!({"source":COGLET,"kind":kind,"seq":1,"logical_time":1,"payload":payload,"correlation_id":"00000000000000000000000000000001"})
}
fn observation(count: i64, refuse: bool) -> Frame {
    Frame {
        events: vec![ev("counter.state", json!({"count":count}))],
        append: None,
        refuse,
    }
}
fn install(index: u64, delta: i64, slow: Value, set: Value) -> Frame {
    let id = format!("{:032x}", index + 10);
    let row = json!({"index":index,"id":id,"sender":AUTHORITY,"event":{"source":AUTHORITY,"kind":POLICY_INSTALL_KIND,"seq":index+1,"logical_time":index,"payload":{"version":index+1,"policy":{"delta":delta},"slow_required":slow,"set_aside":set},"correlation_id":id}});
    let mut bytes = serde_json::to_vec(&row).unwrap();
    bytes.push(b'\n');
    Frame {
        events: vec![ev("runtime.inbox", json!({"index":index,"id":id}))],
        append: Some(bytes),
        refuse: false,
    }
}
#[derive(Debug, PartialEq, Eq)]
struct Recorded {
    files: BTreeMap<String, Vec<u8>>,
    calls: Vec<Value>,
    hash: String,
}
fn replay<E: Engine>(engine: E, frames: &[Frame]) -> Vec<Recorded> {
    let code = wasm();
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut recorded = vec![];
    // Module admission is outside each step's deadline, just like the runtime.
    let limits = || Limits {
        compute_mode: engine.metadata().compute_mode.into(),
        compute: 100_000_000,
        memory_pages: 256,
        host_bytes: 4 * 1024 * 1024,
        runtime_bytes: 64 * 1024 * 1024,
        stack_bytes: 1024 * 1024,
        deadline: Instant::now() + Duration::from_secs(10),
    };
    let module = engine
        .load(code, &limits())
        .expect("qualified compiled Rust guest");
    for (step, frame) in frames.iter().enumerate() {
        if let Some(bytes) = &frame.append {
            files.entry(INBOX_PATH.into()).or_default().extend(bytes);
        }
        let mut host = Overlay::new(files, frame.refuse);
        let input = StepInput {
            events: coglet_types::encode(
                "hub::hub-event-batch",
                &profile(&Value::Array(frame.events.clone())),
            )
            .unwrap(),
            step: step as u64,
            logical_time: step as u64,
            seed: 42,
        };
        let outcome = engine
            .instantiate(&module, limits())
            .unwrap()
            .handle(input, &mut host);
        assert_eq!(outcome.result, Ok(()), "step {step}: {:?}", host.calls);
        files = host.files;
        let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&files).unwrap()));
        recorded.push(Recorded {
            files: files.clone(),
            calls: host.calls,
            hash,
        });
    }
    recorded
}
fn both(frames: &[Frame]) -> Vec<Recorded> {
    let _lock = ENGINE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let wamr = replay(Wamr::interpreter(), frames);
    assert_eq!(wamr, replay(Wamr::interpreter(), frames), "WAMR replay");
    let wasmtime = replay(Wasmtime::default(), frames);
    assert_eq!(
        wasmtime,
        replay(Wasmtime::default(), frames),
        "Wasmtime replay"
    );
    assert_eq!(
        wamr, wasmtime,
        "cross-engine state hashes, bytes and effects"
    );
    wamr
}
fn calls(r: &Recorded, op: &str) -> usize {
    r.calls.iter().filter(|c| c["op"] == op).count()
}
#[test]
fn compiled_guest_verified_expected_result_zero_llm_cross_engine_replay() {
    let r = both(&[
        install(0, 1, json!([]), json!([])),
        observation(0, false),
        observation(1, false),
    ]);
    assert_eq!(calls(&r[1], "emit"), 1);
    assert_eq!(calls(&r[2], "emit"), 1);
    assert_eq!(r.iter().map(|r| calls(r, "llm")).sum::<usize>(), 0);
    let s: SurfaceState = serde_json::from_slice(&r[2].files[SURFACE_STATE_PATH]).unwrap();
    assert!(s.last_surprise.is_none());
}
#[test]
fn compiled_guest_surprise_never_repeat_escalation_cross_engine_replay() {
    let r = both(&[
        install(0, 1, json!([]), json!([])),
        observation(0, false),
        observation(0, false),
        observation(0, false),
    ]);
    assert_eq!(calls(&r[2], "emit"), 0);
    assert_eq!(calls(&r[2], "llm"), 1);
    assert_eq!(calls(&r[3], "emit"), 0);
    let s: SurfaceState = serde_json::from_slice(&r[2].files[SURFACE_STATE_PATH]).unwrap();
    assert!(s.last_surprise.is_some());
}
#[test]
fn compiled_guest_slow_required_set_aside_cross_engine_replay() {
    for (slow, set) in [
        (json!(["counter.add"]), json!([])),
        (json!([]), json!(["increment"])),
    ] {
        let r = both(&[install(0, 1, slow, set), observation(0, false)]);
        assert_eq!(calls(&r[1], "emit"), 0);
        assert_eq!(calls(&r[1], "llm"), 1);
    }
}
#[test]
fn compiled_guest_offline_rollback_cross_engine_replay() {
    for refused in [true, false] {
        let mut frames = vec![
            install(0, 1, json!([]), json!([])),
            install(1, 2, json!([]), json!([])),
        ];
        frames.extend([0, 10, 10, 20, 20, 30].map(|n| observation(n, refused)));
        let r = both(&frames);
        let last = r.last().unwrap();
        let p: Value = serde_json::from_slice(&last.files[POLICY_STATE_PATH]).unwrap();
        assert_eq!(p["current"]["policy"]["delta"], 1);
        assert!(p["previous"].is_null());
        let s: SurfaceState = serde_json::from_slice(&last.files[SURFACE_STATE_PATH]).unwrap();
        assert_eq!(s.forbidden_actions.len(), 3);
    }
}
#[test]
fn compiled_guest_batch_boundary_and_successor_attribution() {
    for last in [0, 1] {
        let batch = Frame {
            events: vec![
                ev("counter.state", json!({"count":0})),
                ev("counter.state", json!({"count":last})),
            ],
            append: None,
            refuse: false,
        };
        let r = both(&[
            install(0, 1, json!([]), json!([])),
            batch,
            observation(last + 1, false),
        ]);
        assert_eq!(calls(&r[1], "emit"), 1);
        assert_eq!(calls(&r[1], "llm"), 0);
        let s: SurfaceState = serde_json::from_slice(&r[1].files[SURFACE_STATE_PATH]).unwrap();
        assert!(s.last_surprise.is_none());
        assert!(s.forbidden_actions.is_empty());
        assert_eq!(s.last_action.as_ref().unwrap().args["from"], last);
        assert!(s.last_expected.is_some());
        assert_eq!(calls(&r[2], "emit"), 1);
        assert_eq!(calls(&r[2], "llm"), 0);
    }
    let mut frames = vec![
        install(0, 1, json!([]), json!([])),
        install(1, 2, json!([]), json!([])),
    ];
    frames.extend([0, 10, 10, 20, 20].map(|n| observation(n, true)));
    frames.push(install(2, 3, json!([]), json!([])));
    frames.push(observation(30, true));
    let r = both(&frames);
    let last = r.last().unwrap();
    let p: Value = serde_json::from_slice(&last.files[POLICY_STATE_PATH]).unwrap();
    assert_eq!(p["current"]["policy"]["delta"], 3);
    assert_eq!(p["previous"]["policy"]["delta"], 2);
    let s: SurfaceState = serde_json::from_slice(&last.files[SURFACE_STATE_PATH]).unwrap();
    assert_eq!(s.surprises_in_a_row, 0);
    assert_eq!(s.forbidden_actions.len(), 3);
    assert!(s.last_surprise.is_some());
}
#[test]
fn reference_manifest_passes_frozen_schema() {
    let manifest: Value = serde_json::from_str(include_str!("../manifest.json")).unwrap();
    coglet_types::encode("abi::manifest", &profile(&manifest)).unwrap();
}
