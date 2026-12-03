//! Compiles `examples/replay.rs` to wasm32-wasip1, passes it through R3 transform
//! admission, and requires bit-identical trajectories from native, WAMR and
//! Wasmtime against the checked-in golden words.
// Native engine qualification belongs in the engine harness, not in the
// alloc-only brane leaf crate. Keep one shared fixture and native oracle.
#[path = "../../coglet-brane/tests/common/mod.rs"]
mod common;
use coglet_engine::{
    Engine, Error, GuestMemory, Host, Instance, Limits, Result, StepBudget, StepInput,
};
use coglet_engine_wamr::Wamr;
use coglet_engine_wasmtime::Wasmtime;
use std::{
    path::PathBuf,
    process::Command,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

static ENGINE_LOCK: Mutex<()> = Mutex::new(());

fn wasm() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("target"))
            .join("brane-guest");
        let status = Command::new("cargo")
            .current_dir(&root)
            .args([
                "rustc",
                "--locked",
                "-p",
                "coglet-brane",
                "--example",
                "replay",
                "--release",
                "--target",
                "wasm32-wasip1",
                "--",
                "-C",
                "link-arg=--max-memory=16777216",
            ])
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .expect("cargo and wasm32-wasip1 toolchain are required");
        assert!(status.success(), "compile brane replay guest");
        let original =
            std::fs::read(target.join("wasm32-wasip1/release/examples/replay.wasm")).unwrap();
        coglet_transform::rewrite::rewrite(
            &original,
            &coglet_transform::rewrite::Pins {
                max_bytes: 8 * 1024 * 1024,
                max_ops: 50_000_000,
                ..Default::default()
            },
        )
        .expect("R3 transform admission")
        .output
    })
}

/// Records `coglet_v0.log` bytes; every other import is refused.
#[derive(Default)]
struct Capture(Vec<Vec<u8>>);
impl Host for Capture {
    fn call(
        &mut self,
        module: &str,
        name: &str,
        args: &[u64],
        memory: &mut dyn GuestMemory,
        budget: &mut StepBudget,
    ) -> Result<u32> {
        budget.check_deadline()?;
        if module != "coglet_v0" || name != "log" || args.len() != 2 {
            return Err(Error::UnqualifiedModule);
        }
        let word = |n: usize| u32::try_from(args[n]).map_err(|_| Error::InvalidPointer);
        self.0.push(memory.read(word(0)?, word(1)?)?);
        Ok(0)
    }
}

fn run<E: Engine>(engine: E) -> (Vec<u32>, Duration) {
    let limits = || Limits {
        compute_mode: engine.metadata().compute_mode.into(),
        compute: 2_000_000_000,
        memory_pages: 256,
        host_bytes: 4 * 1024 * 1024,
        runtime_bytes: 64 * 1024 * 1024,
        stack_bytes: 1024 * 1024,
        deadline: Instant::now() + Duration::from_secs(30),
    };
    let module = engine.load(wasm(), &limits()).expect("admitted guest");
    let mut host = Capture::default();
    let input = StepInput {
        // An empty CBOR array; the fixture ignores events.
        events: vec![0x80],
        step: 0,
        logical_time: 0,
        seed: 0,
    };
    let start = Instant::now();
    let outcome = engine
        .instantiate(&module, limits())
        .unwrap()
        .handle(input, &mut host);
    let elapsed = start.elapsed();
    assert_eq!(outcome.result, Ok(()));
    assert_eq!(host.0.len(), 1, "exactly one trajectory log");
    let (chunks, rest) = host.0[0].as_chunks::<4>();
    assert!(rest.is_empty());
    let words = chunks.iter().map(|c| u32::from_le_bytes(*c)).collect();
    (words, elapsed)
}

#[test]
fn native_wamr_wasmtime_bit_identical_to_golden() {
    let _lock = ENGINE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let golden: Vec<u32> =
        serde_json::from_slice(include_bytes!("../../coglet-brane/fixtures/golden.json")).unwrap();
    assert_eq!(common::trajectory(), golden, "native");
    let (wamr, wamr_time) = run(Wamr::interpreter());
    assert_eq!(wamr, golden, "WAMR interpreter");
    let (wasmtime, wasmtime_time) = run(Wasmtime::default());
    assert_eq!(wasmtime, golden, "Wasmtime");
    // Eight GRU steps plus six primitive probes in one handle call; informational
    // only (the strict <5 ms/step gate is the ignored release `timing` test).
    println!("trajectory handle: WAMR {wamr_time:?}, Wasmtime {wasmtime_time:?}");
}
