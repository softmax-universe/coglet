//! The metering rewrite, executed on Wasmtime as an independent engine.
use coglet_browser_core::meter::{FUEL_EXPORT, meter};
use coglet_engine_wasmtime as _;
use wasmtime::{Engine, Instance, Module, Store, Val};

fn run(wat: &str, fuel: i64, arg: i32) -> (Result<i32, String>, i64) {
    let metered = meter(&wat::parse_str(wat).unwrap()).unwrap();
    let engine = Engine::default();
    let mut store = Store::new(&engine, ());
    let instance =
        Instance::new(&mut store, &Module::new(&engine, &metered).unwrap(), &[]).unwrap();
    let left = instance.get_global(&mut store, FUEL_EXPORT).unwrap();
    left.set(&mut store, Val::I64(fuel)).unwrap();
    let f = instance
        .get_typed_func::<i32, i32>(&mut store, "f")
        .unwrap();
    let result = f.call(&mut store, arg).map_err(|e| format!("{e:?}"));
    (result, left.get(&mut store).unwrap_i64())
}

const LOOP: &str = r#"(module (func (export "f") (param $n i32) (result i32)
    (loop $again
        (br_if $again (local.tee $n (i32.sub (local.get $n) (i32.const 1)))))
    (local.get $n)))"#;

#[test]
fn cost_is_exact_and_linear_in_iterations() {
    let cost = |n| {
        let (result, left) = run(LOOP, 1_000_000, n);
        assert_eq!(result, Ok(0));
        1_000_000 - left
    };
    // local.get, i32.const, i32.sub, local.tee, br_if.
    assert_eq!(cost(11) - cost(1), 10 * 5);
    assert_eq!(cost(7), cost(7));
}

#[test]
fn unbounded_control_flow_always_traps() {
    let cases = [
        r#"(module (func (export "f") (param i32) (result i32) (loop (br 0)) i32.const 0))"#,
        r#"(module (func $g (export "f") (param i32) (result i32) (loop $l
            (if (i32.const 1) (then (br $l)) (else))) i32.const 0))"#,
        r#"(module (func (export "f") (param i32) (result i32)
            (loop $l (br_table $l $l (i32.const 0))) i32.const 0))"#,
    ];
    for wat in cases {
        let (result, left) = run(wat, 10_000, 0);
        assert!(result.unwrap_err().contains("unreachable"), "{wat}");
        assert!(left < 0, "{wat}");
    }
}

#[test]
fn existing_globals_keep_their_indices_and_the_fuel_name_is_reserved() {
    let wat = r#"(module (global $a i32 (i32.const 40)) (global $b (mut i32) (i32.const 2))
        (func (export "f") (param i32) (result i32)
            (i32.add (global.get $a) (global.get $b))))"#;
    assert_eq!(run(wat, 100, 0).0, Ok(42));
    let clash =
        format!(r#"(module (global i32 (i32.const 0)) (export "{FUEL_EXPORT}" (global 0)))"#);
    assert!(meter(&wat::parse_str(clash).unwrap()).is_err());
}

#[test]
fn bulk_operators_pay_for_their_length_and_still_work() {
    let wat = r#"(module (memory 2)
        (func (export "f") (param $n i32) (result i32) (local $unused i64)
            (memory.fill (i32.const 0) (i32.const 7) (local.get $n))
            (memory.copy (i32.const 65536) (i32.const 0) (local.get $n))
            (i32.load8_u (i32.const 65539))))"#;
    let cost = |n| {
        let (result, left) = run(wat, 1_000_000, n);
        assert_eq!(result, Ok(7));
        1_000_000 - left
    };
    assert_eq!(cost(65536) - cost(16), 2 * (65536 - 16) / 16);
    let (result, left) = run(wat, 5000, 65536);
    assert!(result.unwrap_err().contains("unreachable"));
    assert!(left < 0);
}
