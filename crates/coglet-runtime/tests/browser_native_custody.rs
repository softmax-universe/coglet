//! Explicit macOS execution of the portable signed-install browser custody
//! composition. This target does NOT qualify native enrollment or provider
//! disclosure. Keep Linux syscall fault injectors in device_lifecycle.
#![cfg(target_os = "macos")]
// The shared fixture also supports lifecycle-only tests; do not duplicate Env
// merely to make every helper appear used in this narrower native target.
#![allow(dead_code, unused_macros)]

#[path = "support/incoming_action_listener.rs"]
mod incoming_listener;
include!("support/device_harness.rs");

#[path = "support/browser_joined.rs"]
mod browser_joined;
