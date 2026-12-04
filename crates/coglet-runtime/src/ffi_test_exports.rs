//! Stable C symbols live only in ordinary library builds.
//! Keep direct no_mangle attributes for cbindgen; unit tests call the Rust implementation.
use super::*;

/// Install a per-link optional-pump hold and return independently owned control.
/// # Safety
/// The live link must have exclusive custody. Release/join its worker before
/// close. Install once per experiment; release is sticky, not re-armable. The
/// returned control must be freed exactly once after all users join.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_surface_test_hold(link: *mut CogletSurfaceLink) -> *const PumpHold {
    unsafe { super::coglet_surface_test_hold(link) }
}

/// # Safety
/// `hold` is a live control returned by test_hold, not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_surface_test_release(hold: *const PumpHold) {
    unsafe { super::coglet_surface_test_release(hold) }
}

/// # Safety
/// Same control custody as test_release. Does not access the surface handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_surface_test_entries(hold: *const PumpHold) -> usize {
    unsafe { super::coglet_surface_test_entries(hold) }
}

/// # Safety
/// All control users and the ABI worker must be joined; free exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_surface_test_free_hold(hold: *const PumpHold) {
    unsafe { super::coglet_surface_test_free_hold(hold) }
}

/// Bounded JSON diagnostic capture, with ordinary recv size/copy conventions.
/// Snapshot does not call tick, pump, or refresh any protocol receipt clock.
/// Join the worker first. An in-flight call is recorded only at return/unwind;
/// the independent hold control, not this link snapshot, observes its entry.
/// # Safety
/// Same exclusive link/buffer custody and nonaliasing as coglet_surface_recv.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_surface_test_timings(
    link: *mut CogletSurfaceLink,
    out: *mut u8,
    cap: usize,
    n: *mut usize,
) -> i32 {
    unsafe { super::coglet_surface_test_timings(link, out, cap, n) }
}
