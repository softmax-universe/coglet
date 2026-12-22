//! Many modules loaded at once, stepping in parallel, each with its own deadline.
use coglet_engine::{
    Engine, Error, GuestMemory, Host, Instance, Limits, Result, StepBudget, StepInput, StepOutcome,
};
use coglet_engine_wasmtime::{COMPUTE_MODE, Module, Wasmtime};
use std::{
    sync::{Arc, Barrier, mpsc},
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(20);

struct Callback<F>(F);
impl<F: FnMut()> Host for Callback<F> {
    fn call(
        &mut self,
        _: &str,
        _: &str,
        _: &[u64],
        _: &mut dyn GuestMemory,
        _: &mut StepBudget,
    ) -> Result<u32> {
        (self.0)();
        Ok(0)
    }
}
fn limits() -> Limits {
    Limits {
        compute_mode: COMPUTE_MODE.into(),
        compute: 100_000,
        memory_pages: 2,
        host_bytes: 4096,
        runtime_bytes: 8 * 1024 * 1024,
        stack_bytes: 65536,
        deadline: Instant::now() + 2 * WAIT,
    }
}
fn load(body: &str) -> Module {
    let wasm = wat::parse_str(format!(
        r#"(module (import "coglet_v0" "log" (func $log (param i32 i32) (result i32)))
        (memory (export "memory") 1 2) (global $steps (mut i32) (i32.const 0))
        (func (export "abi_alloc") (param i32) (result i32) i32.const 0)
        (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) (local $i i32)
          global.get $steps if unreachable end i32.const 1 global.set $steps
          i32.const 0 i32.const 0 call $log drop {body} i32.const 0))"#
    ))
    .unwrap();
    Wasmtime::default().load(&wasm, &limits()).unwrap()
}
fn step(module: &Module, limits: Limits, host: &mut dyn Host) -> StepOutcome {
    let input = StepInput {
        events: vec![0x80],
        step: 0,
        logical_time: 0,
        seed: 0,
    };
    Wasmtime::default()
        .instantiate(module, limits)
        .unwrap()
        .handle(input, host)
}

#[test]
fn different_and_shared_modules_execute_at_the_same_time() {
    let modules = [load(""), load("nop"), load("nop nop")];
    // Every guest waits in its host call until all twelve are inside theirs.
    let inside = Arc::new(Barrier::new(12));
    let (tx, rx) = mpsc::channel();
    for n in 0..12 {
        let (module, inside, tx) = (modules[n % 3].clone(), inside.clone(), tx.clone());
        std::thread::spawn(move || {
            let mut host = Callback(|| {
                inside.wait();
            });
            tx.send(step(&module, limits(), &mut host).result).unwrap();
        });
    }
    for _ in 0..12 {
        assert_eq!(rx.recv_timeout(WAIT), Ok(Ok(())));
    }
}

#[test]
fn parallel_steps_match_sequential_steps() {
    let count = |n| {
        format!(
            "i32.const {n} local.set $i
             (loop $l local.get $i i32.const 1 i32.sub local.tee $i br_if $l)"
        )
    };
    let modules: Vec<_> = (1..=8).map(|n| load(&count(n * 100))).collect();
    let run = |module| {
        let out = step(module, limits(), &mut Callback(|| ()));
        assert_eq!(out.result, Ok(()));
        out.compute_used
    };
    let expected: Vec<_> = modules.iter().map(run).collect();
    assert!(expected.windows(2).all(|w| w[0] < w[1]));
    std::thread::scope(|scope| {
        for (module, expected) in modules.iter().zip(&expected) {
            scope.spawn(move || (0..200).for_each(|_| assert_eq!(run(module), *expected)));
        }
    });
}

#[test]
fn a_deadline_interrupts_only_its_own_step() {
    let mut soon = limits();
    soon.compute = i32::MAX as u64;
    soon.deadline = Instant::now() + Duration::from_millis(100);
    let module = load("local.get 0 i32.eqz if (loop $l br $l) end");
    std::thread::scope(|scope| {
        // The shared engine keeps ticking through this step without ending it.
        let slow = scope.spawn(|| {
            let mut host = Callback(|| std::thread::sleep(Duration::from_millis(300)));
            step(&load(""), limits(), &mut host).result
        });
        assert_eq!(
            step(&module, soon, &mut Callback(|| ())).result,
            Err(Error::DeadlineExceeded)
        );
        assert_eq!(slow.join().unwrap(), Ok(()));
    });
}

#[test]
fn changed_static_limits_are_admitted_again() {
    let module = load("");
    let engine = Wasmtime::default();
    let mut stack = limits();
    stack.stack_bytes *= 2;
    assert_eq!(step(&module, stack, &mut Callback(|| ())).result, Ok(()));
    let mut pages = limits();
    pages.memory_pages = 1;
    assert!(matches!(
        engine.instantiate(&module, pages),
        Err(Error::MemoryExhausted)
    ));
}
