#![cfg(feature = "interpreter")]
use coglet_engine_wamr::{COMPUTE_MODE, Wamr};

fn engine() -> Wamr {
    Wamr::interpreter()
}

include!("../../coglet-engine/tests/support/staged_read.rs");
