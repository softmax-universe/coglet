//! Wasmtime engine for the shared test-only conformance adapter.
use coglet_engine_wasmtime::{COMPUTE_MODE, Wasmtime};

#[path = "../../coglet-engine/examples/support/conformance_adapter.rs"]
mod adapter;

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    adapter::serve(COMPUTE_MODE, |_| Wasmtime::default())
}
