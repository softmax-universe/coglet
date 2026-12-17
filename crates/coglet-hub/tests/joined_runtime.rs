//! Joined host/runtime coverage is owned by the composing Hub.
#![cfg(unix)]
#![allow(dead_code, unused_macros)]
include!("../../coglet-runtime/tests/support/device_lifecycle_fixture.rs");
const NATIVE: bool = true;
fn native_compute_mode() -> String {
    coglet_engine_wamr::COMPUTE_MODE.into()
}
#[path = "support/browser_joined.rs"]
mod browser_joined;
#[path = "../../coglet-runtime/tests/support/incoming_action_listener.rs"]
mod incoming_listener;
#[path = "support/device_receiver.rs"]
mod receiver_tests;
#[path = "support/router_faults.rs"]
mod router_faults;
#[path = "support/work_retirement_store.rs"]
mod work_retirement_store;
