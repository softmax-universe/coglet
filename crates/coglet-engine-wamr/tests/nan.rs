#![cfg(feature = "interpreter")]
use coglet_engine_wamr::{COMPUTE_MODE, Wamr};

fn engine() -> Wamr {
    Wamr::interpreter()
}

include!("../../coglet-engine/tests/support/nan.rs");

#[test]
fn float_nan_cross_arch_replay() {
    canonical_nan_executes_repeatedly();
}
