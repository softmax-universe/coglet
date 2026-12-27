use coglet_engine_wasmtime::{COMPUTE_MODE, Wasmtime};

fn engine() -> Wasmtime {
    Wasmtime::default()
}

include!("../../coglet-engine/tests/support/imports.rs");
