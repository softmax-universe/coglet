use super::*;
use coglet_engine::{Engine, Instance};
use std::sync::{Barrier, mpsc};
use std::time::Duration;
unsafe extern "C" {
    fn ce_loads() -> u64;
    fn ce_live() -> u64;
    fn ce_failure_stage() -> u32;
}
// The load counters are process-wide, so tests that read them take turns.
static TEST: Mutex<()> = Mutex::new(());
fn loads() -> u64 {
    unsafe { ce_loads() }
}
fn live() -> u64 {
    unsafe { ce_live() }
}
fn limits() -> Limits {
    Limits {
        compute_mode: crate::COMPUTE_MODE.into(),
        compute: 10000,
        memory_pages: 2,
        host_bytes: 4096,
        runtime_bytes: 8 * 1024 * 1024,
        stack_bytes: 65536,
        deadline: Instant::now() + Duration::from_secs(30),
    }
}
fn guest(extra: &str, body: &str) -> Vec<u8> {
    wat::parse_str(format!(
        r#"(module {extra} (memory (export "memory") 1 2)
    (func (export "abi_alloc") (param i32) (result i32) i32.const 0)
    (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) {body}))"#
    ))
    .unwrap()
}
fn module() -> crate::Module {
    crate::Wamr::interpreter()
        .load(&guest("", "i32.const 0"), &limits())
        .unwrap()
}
struct NoHost;
impl Host for NoHost {
    fn call(
        &mut self,
        _: &str,
        _: &str,
        _: &[u64],
        _: &mut dyn GuestMemory,
        _: &mut StepBudget,
    ) -> Result<u32> {
        panic!("unexpected import")
    }
}
fn input() -> StepInput {
    StepInput {
        events: vec![0x80],
        step: 0,
        logical_time: 0,
        seed: 0,
    }
}
fn run(module: &crate::Module) {
    run_limits(module, limits(), false);
}
fn run_limits(module: &crate::Module, limits: Limits, db: bool) {
    let engine = if db {
        crate::Wamr::interpreter().allow_db()
    } else {
        crate::Wamr::interpreter()
    };
    assert_eq!(
        engine
            .instantiate(module, limits)
            .unwrap()
            .handle(input(), &mut NoHost)
            .result,
        Ok(())
    );
}
const LOG: &str = r#"(import "coglet_v0" "log" (func $log (param i32 i32) (result i32)))"#;
const CALL_LOG: &str = "i32.const 0 i32.const 0 call $log";
fn logging_module() -> crate::Module {
    crate::Wamr::interpreter()
        .load(&guest(LOG, CALL_LOG), &limits())
        .unwrap()
}
fn handle(module: &crate::Module, limits: Limits, host: &mut dyn Host) -> StepOutcome {
    crate::Wamr::interpreter()
        .instantiate(module, limits)
        .unwrap()
        .handle(input(), host)
}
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

#[test]
fn different_modules_execute_at_the_same_time() {
    let _test = TEST.lock().unwrap();
    const N: usize = 8;
    // Every guest waits inside its host call until all of them are there, which
    // only happens if all N are executing at once.
    let inside = Arc::new(Barrier::new(N));
    let (tx, rx) = mpsc::channel();
    for _ in 0..N {
        let (inside, tx) = (inside.clone(), tx.clone());
        std::thread::spawn(move || {
            let mut host = Callback(|| {
                inside.wait();
            });
            tx.send(handle(&logging_module(), limits(), &mut host).result)
                .unwrap();
        });
    }
    for _ in 0..N {
        assert_eq!(rx.recv_timeout(Duration::from_secs(20)), Ok(Ok(())));
    }
}
#[test]
fn alternating_modules_each_load_once_and_unload_with_their_last_user() {
    let _test = TEST.lock().unwrap();
    let engine = crate::Wamr::interpreter();
    let (loaded, alive) = (loads(), live());
    let modules: Vec<_> = (0..16).map(|_| module()).collect();
    assert_eq!(loads(), loaded, "loading is deferred to the first step");
    for _ in 0..3 {
        modules.iter().for_each(run);
    }
    assert_eq!((loads(), live()), (loaded + 16, alive + 16));
    let clone = modules[0].clone();
    let unexecuted = engine.instantiate(&modules[0], limits()).unwrap();
    drop(modules);
    assert_eq!(live(), alive + 1);
    drop(clone);
    assert_eq!(live(), alive + 1);
    drop(unexecuted);
    assert_eq!(live(), alive);
}
#[test]
fn parallel_steps_match_sequential_steps() {
    let _test = TEST.lock().unwrap();
    // Each guest grows memory and does its own amount of work.
    let modules: Vec<_> = (1..=8)
        .map(|n| {
            let body = format!(
                "(local $i i32) i32.const 1 memory.grow i32.const 1 i32.ne if unreachable end \
                 i32.const {} local.set $i \
                 (loop $l local.get $i i32.const 1 i32.sub local.tee $i br_if $l) i32.const 0",
                n * 100
            );
            crate::Wamr::interpreter()
                .load(&guest("", &body), &limits())
                .unwrap()
        })
        .collect();
    let step = |m| {
        let out = handle(m, limits(), &mut NoHost);
        assert_eq!(out.result, Ok(()));
        out.compute_used
    };
    let expected: Vec<_> = modules.iter().map(step).collect();
    assert!(expected.windows(2).all(|w| w[0] < w[1]));
    std::thread::scope(|s| {
        for (m, expected) in modules.iter().zip(&expected) {
            s.spawn(move || {
                for _ in 0..200 {
                    assert_eq!(step(m), *expected);
                }
            });
        }
    });
}
#[test]
fn a_runaway_module_does_not_delay_another() {
    let _test = TEST.lock().unwrap();
    let (entered, started) = mpsc::channel();
    let runaway = std::thread::spawn(move || {
        let m = crate::Wamr::interpreter()
            .load(
                &guest(LOG, &format!("{CALL_LOG} drop (loop $l br $l) unreachable")),
                &limits(),
            )
            .unwrap();
        let mut l = limits();
        l.compute = i32::MAX as u64;
        l.deadline = Instant::now() + Duration::from_secs(2);
        let deadline = l.deadline;
        let mut host = Callback(|| entered.send(deadline).unwrap());
        handle(&m, l, &mut host).result
    });
    let deadline = started.recv_timeout(Duration::from_secs(20)).unwrap();
    run(&module());
    assert!(Instant::now() < deadline, "waited for the runaway module");
    assert!(matches!(
        runaway.join().unwrap(),
        Err(Error::DeadlineExceeded | Error::ComputeExhausted)
    ));
}
#[test]
fn clones_of_one_module_take_turns_and_share_one_load() {
    let _test = TEST.lock().unwrap();
    let (m, n) = (module(), loads());
    std::thread::scope(|s| {
        for _ in 0..8 {
            let m = m.clone();
            s.spawn(move || (0..5).for_each(|_| run(&m)));
        }
    });
    assert_eq!(loads(), n + 1);
}
#[test]
fn fresh_globals_memory_tables() {
    let _test = TEST.lock().unwrap();
    let bytes = guest(
        r#"(global $g (mut i32) (i32.const 0))
        (table 1 2 funcref) (func $f) (elem (i32.const 0) $f)"#,
        "global.get $g if unreachable end i32.const 1 global.set $g \
        i32.const 8 i32.load8_u if unreachable end i32.const 8 i32.const 1 i32.store8 \
        i32.const 0 table.get ref.is_null if unreachable end \
        i32.const 0 ref.null func table.set i32.const 0",
    );
    let m = crate::Wamr::interpreter().load(&bytes, &limits()).unwrap();
    let n = loads();
    for _ in 0..3 {
        run(&m);
    }
    assert_eq!(loads(), n + 1);
}
#[test]
fn only_a_changed_runtime_bound_reloads() {
    let _test = TEST.lock().unwrap();
    let m = module();
    run(&m);
    let (count, alive) = (loads(), live());
    let mut l = limits();
    l.memory_pages = 3;
    l.stack_bytes *= 2;
    run_limits(&m, l, false);
    run_limits(&m, limits(), true);
    assert_eq!(loads(), count);
    let mut l = limits();
    l.runtime_bytes *= 2;
    run_limits(&m, l, false);
    assert_eq!((loads(), live()), (count + 1, alive));
}
#[test]
fn callbacks_may_drop_or_run_other_modules_but_not_nest() {
    let _test = TEST.lock().unwrap();
    let m = logging_module();
    let alive = live();
    let (same_thread, other_thread, nested) = (module(), module(), module());
    run(&same_thread);
    run(&other_thread);
    let mut dropped = Some((same_thread, other_thread));
    let mut host = Callback(|| {
        let (same_thread, other_thread) = dropped.take().unwrap();
        drop(same_thread);
        std::thread::spawn(move || {
            run(&other_thread);
            drop(other_thread);
        })
        .join()
        .unwrap();
        assert_eq!(
            handle(&nested, limits(), &mut NoHost).result,
            Err(Error::Trap(
                "nested native execution is not supported".into()
            ))
        );
    });
    assert_eq!(handle(&m, limits(), &mut host).result, Ok(()));
    assert_eq!(live(), alive + 1, "only the calling module stays loaded");
    // The calling module's own pool is selected again after the callback.
    assert_eq!(handle(&m, limits(), &mut Callback(|| ())).result, Ok(()));
}
#[test]
fn native_failures_name_their_stage_and_leave_other_modules_loaded() {
    let _test = TEST.lock().unwrap();
    let other = module();
    run(&other);
    let (count, alive) = (loads(), live());
    let stage = || unsafe { ce_failure_stage() };
    // These calls bypass admission deliberately to exercise the native boundary.
    let bytes = guest("", "i32.const 0");
    let twice = 2 * bytes.len() as u32;
    for cap in [0, twice - 1, twice, twice + 1023] {
        assert!(Loaded::new(&bytes, cap).is_err());
        assert_eq!(stage(), 1);
    }
    assert!(Loaded::new(b"malformed", limits().runtime_bytes).is_err());
    assert_eq!(stage(), 1);
    // A large table fails instantiation, not module loading. Linear memory may
    // use platform virtual memory outside the WAMR allocator pool.
    let large = Loaded::new(&bytes_for_large_memory(), 1024 * 1024).unwrap();
    assert!(unsafe { ce_create(large.module, 65536, 64, 0) }.is_null());
    assert_eq!(stage(), 2);
    drop(large);
    // Instantiation succeeds, then an oversized execution stack exhausts pool.
    let small = Loaded::new(&bytes, 1024 * 1024).unwrap();
    assert!(unsafe { ce_create(small.module, 2 * 1024 * 1024, 2, 0) }.is_null());
    assert_eq!(stage(), 3);
    drop(small);
    assert_eq!(live(), alive);
    let count = count + 2;
    run(&other);
    assert_eq!(loads(), count);
}
fn bytes_for_large_memory() -> Vec<u8> {
    wat::parse_str("(module (memory 1) (table 1000000 funcref))").unwrap()
}
#[test]
fn native_layer_refuses_imports_outside_the_policy() {
    let _test = TEST.lock().unwrap();
    for (name, signature, policy) in [
        ("db", "i32 i32 i32 i32", 1),
        ("_db", "i32 i32 i32 i32", 1),
        ("read", "i32 i32", 2),
        ("_read", "i32 i32", 2),
    ] {
        let import =
            format!(r#"(import "coglet_v0" "{name}" (func (param {signature}) (result i32)))"#);
        let bytes = guest(&import, "i32.const 0");
        let m = Loaded::new(&bytes, limits().runtime_bytes).unwrap();
        for given in 0..=2 {
            let ctx = unsafe { ce_create(m.module, 65536, 2, given) };
            assert_eq!(
                !ctx.is_null(),
                given == policy,
                "{name} under policy {given}"
            );
            unsafe { ce_destroy(ctx) };
        }
    }
}
#[test]
fn a_poisoned_module_fails_closed_alone_and_still_unloads() {
    let _test = TEST.lock().unwrap();
    let alive = live();
    let (m, other) = (module(), module());
    run(&m);
    let lease = m.lease.clone();
    let panic = std::thread::spawn(move || {
        let _turn = lease.native.lock().unwrap();
        panic!("deliberate poisoning");
    })
    .join();
    assert!(panic.is_err());
    assert_eq!(
        handle(&m, limits(), &mut NoHost).result,
        Err(Error::UnqualifiedModule)
    );
    run(&other);
    drop((m, other));
    assert_eq!(live(), alive);
}
#[test]
fn a_host_panic_is_caught_without_poisoning_the_module() {
    let _test = TEST.lock().unwrap();
    let m = logging_module();
    assert_eq!(
        handle(&m, limits(), &mut NoHost).result,
        Err(Error::Trap("host panicked".into()))
    );
    let n = loads();
    assert_eq!(handle(&m, limits(), &mut Callback(|| ())).result, Ok(()));
    assert_eq!(loads(), n);
}
#[test]
fn preflight_keeps_nothing_loaded() {
    let _test = TEST.lock().unwrap();
    let module = module();
    let (before_loads, before_live) = (loads(), live());
    crate::Wamr::interpreter()
        .instantiate(&module, limits())
        .unwrap()
        .preflight()
        .unwrap();
    assert_eq!((loads(), live()), (before_loads + 1, before_live));
}
