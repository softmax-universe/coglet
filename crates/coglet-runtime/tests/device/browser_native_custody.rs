//! Explicit Mac execution of the shared signed-install browser custody fixture.
//! No native browser enrollment, provider acceptance or RuntimeHost activation.
#![cfg(target_os = "macos")]

// Reuse the original harness without copying it or enabling Linux fault tests.
#[path = "device_lifecycle.rs"]
mod device_harness;
