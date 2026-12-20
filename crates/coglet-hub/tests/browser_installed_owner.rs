//! Installed router qualification belongs to the composing Hub, not Runtime.
#![cfg(all(unix, feature = "browser-installed-router-tests"))]
#![allow(dead_code, unused_macros)]
#[path = "../../coglet-runtime/tests/support/incoming_action_listener.rs"]
mod incoming_listener;
// Reuse the signed-install fixture without duplicating its private builders.
include!("../../coglet-runtime/tests/support/device_lifecycle_fixture.rs");
const NATIVE: bool = true;
fn native_compute_mode() -> String {
    coglet_engine_wamr::COMPUTE_MODE.into()
}
#[path = "support/browser_installed_setup.rs"]
mod installed_browser;
