use coglet_engine_wasmtime::{COMPUTE_MODE, Wasmtime};

fn engine() -> Wasmtime {
    Wasmtime::default()
}

include!("../../coglet-engine/tests/support/nan.rs");

#[test]
fn float_nan_repeated_execution() {
    canonical_nan_executes_repeatedly();
}
