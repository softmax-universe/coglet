//! WAMR engine for the shared test-only conformance adapter.
use coglet_engine_wamr::{COMPUTE_MODE, Wamr};

#[path = "../../coglet-engine/examples/support/conformance_adapter.rs"]
mod adapter;

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    adapter::serve(COMPUTE_MODE, |requested| {
        if requested == "aot" {
            Wamr::aot()
        } else {
            Wamr::interpreter()
        }
    })
}
