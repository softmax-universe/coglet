//! Opt-in engine selection for the Wasmtime verification backend.
//!
//! Selection only: this neither routes live execution through Wasmtime nor adds
//! any state, clock or delivery API. WAMR stays the sole production engine; the
//! `wasmtime-engine` feature exists so the two can be compared on one guest.
use coglet_engine::{Engine, Limits, Metadata, Result};

/// Engines selectable under `wasmtime-engine`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EngineChoice {
    /// Production interpreter (default).
    #[default]
    Wamr,
    /// Pinned Wasmtime verification backend.
    Wasmtime,
}

/// Concrete engine for an [`EngineChoice`].
pub enum Selected {
    Wamr(coglet_engine_wamr::Wamr),
    Wasmtime(coglet_engine_wasmtime::Wasmtime),
}

impl EngineChoice {
    pub fn engine(self) -> Selected {
        match self {
            Self::Wamr => Selected::Wamr(coglet_engine_wamr::Wamr::interpreter()),
            Self::Wasmtime => Selected::Wasmtime(coglet_engine_wasmtime::Wasmtime::default()),
        }
    }
    /// Compute mode a manifest must declare to run on this engine.
    pub fn compute_mode(self) -> &'static str {
        match self {
            Self::Wamr => coglet_engine_wamr::COMPUTE_MODE,
            Self::Wasmtime => coglet_engine_wasmtime::COMPUTE_MODE,
        }
    }
}

impl Selected {
    pub fn metadata(&self) -> Metadata {
        match self {
            Self::Wamr(e) => e.metadata(),
            Self::Wasmtime(e) => e.metadata(),
        }
    }
    /// Admission check without executing guest code.
    pub fn admit(&self, wasm: &[u8], limits: &Limits) -> Result<()> {
        match self {
            Self::Wamr(e) => e.load(wasm, limits).map(drop),
            Self::Wasmtime(e) => e.load(wasm, limits).map(drop),
        }
    }
}

#[cfg(test)]
mod wasmtime_tests {
    use super::*;
    use coglet_engine::{GuestMemory, Host, Instance, StepBudget, StepInput};
    use std::{
        collections::BTreeMap,
        time::{Duration, Instant},
    };

    #[derive(Default)]
    struct Capture(Vec<u8>);
    impl Host for Capture {
        fn call(
            &mut self,
            module: &str,
            name: &str,
            args: &[u64],
            memory: &mut dyn GuestMemory,
            _: &mut StepBudget,
        ) -> Result<u32> {
            assert_eq!((module, name), ("coglet_v0", "log"));
            self.0 = memory.read(args[0] as u32, args[1] as u32)?;
            Ok(0)
        }
    }

    fn limits(choice: EngineChoice) -> Limits {
        Limits {
            compute_mode: choice.compute_mode().into(),
            compute: 1_000_000,
            memory_pages: 2,
            host_bytes: 8192,
            runtime_bytes: 8 * 1024 * 1024,
            stack_bytes: 65536,
            deadline: Instant::now() + Duration::from_secs(30),
        }
    }

    // Fixture guest: saves 64 bytes of state at 256 after mixing in step and seed.
    fn fixture() -> Vec<u8> {
        wat::parse_str(
            r#"(module
(import "coglet_v0" "log" (func $save (param i32 i32) (result i32)))
(memory (export "memory") 1 2)
(func (export "abi_alloc") (param i32) (result i32) i32.const 0)
(func (export "handle") (param $p i32) (param i32) (param $step i64) (param $time i64) (param $seed i64) (result i32)
i32.const 256 local.get $p i32.const 3 i32.add i32.const 64 memory.copy
i32.const 256 local.get $seed i64.store
i32.const 264 local.get $step i64.store
i32.const 256 i32.const 64 call $save drop
i32.const 0))"#,
        )
        .unwrap()
    }

    fn step(choice: EngineChoice, wasm: &[u8], state: &[u8], step: u64) -> Vec<u8> {
        let mut events = vec![0x81, 0x58, 64];
        events.extend_from_slice(state);
        let limits = limits(choice);
        let mut host = Capture::default();
        let input = StepInput {
            events,
            step,
            logical_time: step * 1000,
            seed: step.wrapping_mul(0x9e3779b97f4a7c15),
        };
        let out = match choice.engine() {
            Selected::Wamr(e) => {
                let m = e.load(wasm, &limits).unwrap();
                e.instantiate(&m, limits).unwrap().handle(input, &mut host)
            }
            Selected::Wasmtime(e) => {
                let m = e.load(wasm, &limits).unwrap();
                e.instantiate(&m, limits).unwrap().handle(input, &mut host)
            }
        };
        assert_eq!(out.result, Ok(()), "{choice:?} step {step}");
        host.0
    }

    fn tree_hash(wasm: &[u8], state: &[u8]) -> String {
        coglet_fs::Snapshot::from_files(BTreeMap::from([
            ("/code/bin/step.wasm".into(), wasm.to_vec()),
            ("/data/state.bin".into(), state.to_vec()),
        ]))
        .unwrap()
        .tree_hash()
    }

    #[test]
    fn wasmtime_selection_is_explicit_and_distinct() {
        assert_eq!(EngineChoice::default(), EngineChoice::Wamr);
        assert_eq!(EngineChoice::Wamr.engine().metadata().engine, "wamr");
        assert_eq!(
            EngineChoice::Wasmtime.engine().metadata().engine,
            "wasmtime"
        );
        assert_ne!(
            EngineChoice::Wamr.compute_mode(),
            EngineChoice::Wasmtime.compute_mode()
        );
    }

    #[test]
    fn wasmtime_state_hash_matches_wamr() {
        let wasm = fixture();
        let (mut a, mut b) = (vec![7u8; 64], vec![7u8; 64]);
        for n in 0..16 {
            let prev = a.clone();
            a = step(EngineChoice::Wamr, &wasm, &a, n);
            b = step(EngineChoice::Wasmtime, &wasm, &b, n);
            assert_eq!(a.len(), 64);
            assert_eq!(a, b, "raw state step {n}");
            assert_eq!(tree_hash(&wasm, &a), tree_hash(&wasm, &b), "hash step {n}");
            assert_ne!(a, prev, "negative control: state must evolve");
        }
    }
}
