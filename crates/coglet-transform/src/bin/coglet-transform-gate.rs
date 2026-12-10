//! Finite native publication gate, retained as an executable CI artifact.
//! Bounded log-only compiled qualification; WASI/filesystem calls fail closed.
//! This narrow gate executes two fresh steps; it is not general M3 replay.
#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    native::run()
}
#[cfg(not(target_os = "linux"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    Err("native publication gate is qualified only on Linux".into())
}
#[cfg(target_os = "linux")]
mod native {
    use coglet_engine::{
        Engine, Error, GuestMemory, Host, Instance, Limits, Result as EngineResult, StepBudget,
        StepInput,
    };
    use coglet_engine_wamr::Wamr;
    use std::{
        io::{Read, Write},
        time::{Duration, Instant},
    };
    #[derive(Default)]
    struct GateHost {
        logs: Vec<Vec<u8>>,
    }
    impl Host for GateHost {
        fn call(
            &mut self,
            module: &str,
            name: &str,
            args: &[u64],
            memory: &mut dyn GuestMemory,
            budget: &mut StepBudget,
        ) -> EngineResult<u32> {
            budget.check_deadline()?;
            if module != "coglet_v0" || name != "log" || args.len() != 2 {
                return Err(Error::UnqualifiedModule);
            }
            if self.logs.len() >= 1024 || args[1] > 65536 {
                return Err(Error::HostBytesExhausted);
            }
            self.logs.push(memory.read(arg(args, 0)?, arg(args, 1)?)?);
            Ok(0)
        }
    }
    fn arg(args: &[u64], index: usize) -> EngineResult<u32> {
        u32::try_from(*args.get(index).ok_or(Error::InvalidArgument)?)
            .map_err(|_| Error::InvalidPointer)
    }
    // Deterministic CBOR, one common public sensor.tick with an empty payload.
    // No private inbox, synthetic runtime authority or production identity.
    fn public_wake() -> Vec<u8> {
        [
            &b"\x81\xa6\x63seq\x00\x64kind\x6bsensor.tick\x66source\x78\x48surface:"[..],
            &[b'2'; 64],
            b"\x67payload\xa0\x6clogical_time\x00\x6ecorrelation_id\x78\x20",
            &[b'4'; 32],
        ]
        .concat()
    }
    pub(super) fn run() -> Result<(), Box<dyn std::error::Error>> {
        let args: Vec<_> = std::env::args().skip(1).collect();
        let compiled = args == ["--compiled"];
        if !args.is_empty() && !compiled {
            return Err("usage: coglet-transform-gate [--compiled] <output.wasm".into());
        }
        let mut output = Vec::new();
        let max_bytes = if compiled { 8 * 1024 * 1024 } else { 65536 };
        std::io::stdin()
            .take(max_bytes + 1)
            .read_to_end(&mut output)?;
        if output.len() as u64 > max_bytes {
            return Err("output byte limit".into());
        }
        let report = gate(&output, compiled)?;
        std::io::stdout().write_all(&serde_json::to_vec(&report)?)?;
        Ok(())
    }
    fn gate(
        output: &[u8],
        compiled: bool,
    ) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
        let engine = Wamr::interpreter();
        let mut computes = Vec::new();
        let mut observations = Vec::new();
        for seed in [0, 0xfff8_0000_0000_0042] {
            let limits = Limits {
                compute_mode: engine.metadata().compute_mode.into(),
                compute: if compiled { 100_000_000 } else { 10000 },
                memory_pages: if compiled { 256 } else { 2 },
                host_bytes: if compiled { 16_000_000 } else { 65536 },
                runtime_bytes: if compiled {
                    64 * 1024 * 1024
                } else {
                    16 * 1024 * 1024
                },
                stack_bytes: if compiled { 262144 } else { 65536 },
                deadline: Instant::now() + Duration::from_secs(if compiled { 5 } else { 1 }),
            };
            let module = engine.load(output, &limits)?;
            let mut host = GateHost::default();
            let result = engine.instantiate(&module, limits)?.handle(
                StepInput {
                    events: if compiled {
                        public_wake()
                    } else {
                        vec![0x81, 0xa0]
                    },
                    step: 0,
                    logical_time: 0,
                    seed,
                },
                &mut host,
            );
            result.result?;
            computes.push(result.compute_used);
            observations.push((host.logs, result.compute_used, result.host_bytes_used));
        }
        if compiled && observations[0] != observations[1] {
            return Err("nondeterministic logs or execution counters".into());
        }
        Ok(
            serde_json::json!({"version":1,"output_sha256":coglet_transform::sha256_hex(output),"engine":engine.metadata().engine,"compute_mode":engine.metadata().compute_mode,"cases":2,"compute_used":computes,
            "recipe":if compiled { "compiled-r3-v1" } else { "wat-r3-v1" },
            "events_sha256":coglet_transform::sha256_hex(&if compiled { public_wake() } else { vec![0x81, 0xa0] }),
            "host_bytes_used":observations.iter().map(|o| o.2).collect::<Vec<_>>()}),
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        fn module(import: &str, body: &str) -> Vec<u8> {
            wat::parse_str(format!(
                r#"(module {import}
                (memory (export "memory") 2 256)
                (func (export "abi_alloc") (param i32) (result i32) i32.const 1024)
                (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
                    {body} i32.const 0))"#
            ))
            .unwrap()
        }
        #[test]
        fn compiled_exact_native_digest_and_counters() {
            let output = module("", "");
            let report = gate(&output, true).unwrap();
            assert_eq!(report["recipe"], "compiled-r3-v1");
            assert_eq!(
                report["output_sha256"],
                coglet_transform::sha256_hex(&output)
            );
            assert_eq!(report["compute_used"][0], report["compute_used"][1]);
            assert_eq!(report["cases"], 2);
            assert!(gate(&output, false).is_err()); // default still caps memory at 2
        }
        #[test]
        fn compiled_refuses_ambient_imports_and_exit_even_zero() {
            for (name, signature, body) in [
                (
                    "random_get",
                    "(param i32 i32) (result i32)",
                    "i32.const 0 i32.const 8 call $f drop",
                ),
                (
                    "clock_time_get",
                    "(param i32 i64 i32) (result i32)",
                    "i32.const 0 i64.const 0 i32.const 0 call $f drop",
                ),
                (
                    "sock_shutdown",
                    "(param i32 i32) (result i32)",
                    "i32.const 0 i32.const 0 call $f drop",
                ),
                ("proc_exit", "(param i32)", "i32.const 0 call $f"),
            ] {
                let output = module(
                    &format!(r#"(import "wasi_snapshot_preview1" "{name}" (func $f {signature}))"#),
                    body,
                );
                assert!(gate(&output, true).is_err(), "{name}");
            }
        }
        #[test]
        fn compiled_refuses_wasi_filesystem_calls() {
            for (name, signature, body) in [
                (
                    "path_open",
                    "(param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)",
                    "i32.const 4 i32.const 0 i32.const 0 i32.const 1 i32.const 0 i64.const 2 i64.const 0 i32.const 0 i32.const 8 call $f drop",
                ),
                (
                    "fd_write",
                    "(param i32 i32 i32 i32) (result i32)",
                    "i32.const 1 i32.const 0 i32.const 0 i32.const 0 call $f drop",
                ),
            ] {
                let output = module(
                    &format!(r#"(import "wasi_snapshot_preview1" "{name}" (func $f {signature}))"#),
                    body,
                );
                assert!(gate(&output, true).is_err(), "{name}");
            }
        }
        #[test]
        fn compiled_refuses_effects_and_seed_dependent_observations() {
            for effect in ["emit", "timer", "llm"] {
                assert!(gate(&module(&format!(r#"(import "coglet_v0" "{effect}" (func $f (param i32 i32) (result i32)))"#),
                    "i32.const 0 i32.const 0 call $f drop"), true).is_err());
            }
            let log = r#"(import "coglet_v0" "log" (func $f (param i32 i32) (result i32)))"#;
            assert!(
                gate(
                    &module(
                        log,
                        "i32.const 0 local.get 4 i64.store i32.const 0 i32.const 8 call $f drop"
                    ),
                    true
                )
                .is_err()
            );
            assert!(
                gate(
                    &module("", "local.get 4 i64.eqz if i32.const 0 drop end"),
                    true
                )
                .is_err()
            );
            assert!(gate(&module("", "loop br 0 end"), true).is_err());
        }
    }
}
