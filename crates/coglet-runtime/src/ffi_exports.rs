//! Stable C symbols live only in ordinary library builds.
//! Keep direct no_mangle attributes for cbindgen; unit tests call the Rust implementation.
use super::*;

/// Supervisor status: 0 running, 1 stopped, -2 new guest failure or caught panic.
/// Historical failed batches are never replayed by Restart.
#[unsafe(no_mangle)]
pub extern "C" fn coglet_runtime_status() -> i32 {
    super::coglet_runtime_status()
}

/// Start/recover from trusted JSON {wal, setup, native_schedule?, trusted_extension_catalog?}.
/// The optional closed catalog record is {json, sha256}; pins cover exact UTF-8 bytes.
/// A caught panic requires closing every link and calling stop before restart.
/// # Safety
/// `config` references `n` readable immutable bytes for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_runtime_start(config: *const u8, n: usize) -> i32 {
    unsafe { super::coglet_runtime_start(config, n) }
}

/// Stop only after all links close. Returns 1 while links hold the runtime.
/// Poisoned service state is discarded, NEVER unpoisoned for continued execution.
#[unsafe(no_mangle)]
pub extern "C" fn coglet_runtime_stop() -> i32 {
    super::coglet_runtime_stop()
}

/// Configure the process's immutable supervisor binding from UTF-8 JSON.
/// Repeating identical configuration is idempotent; replacing identity requires
/// a new runtime process. This is NOT a surface wire message.
/// # Safety
/// `config` must reference `n` readable bytes for this call, with no concurrent mutation.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_runtime_configure(config: *const u8, n: usize) -> i32 {
    unsafe { super::coglet_runtime_configure(config, n) }
}

/// Open an unnegotiated link in the already-configured runtime.
/// # Safety
/// `out` must be null or point to writable, aligned storage for one handle pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_surface_open(
    abi_version: u32,
    out: *mut *mut CogletSurfaceLink,
) -> i32 {
    unsafe { super::coglet_surface_open(abi_version, out) }
}

/// Copy and validate one deterministic CBOR message. No caller pointer is retained.
/// # Safety
/// `link` must be a live handle, exclusively accessed for the call; `cbor` must
/// reference `n` readable bytes without concurrent mutation. No calls after close.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_surface_send(
    link: *mut CogletSurfaceLink,
    cbor: *const u8,
    n: usize,
) -> i32 {
    unsafe { super::coglet_surface_send(link, cbor, n) }
}

/// Poll one response; short buffers and size queries do not dequeue it.
/// # Safety
/// `link` must be live and exclusively accessed. `n` points to writable usize.
/// `out` points to `cap` writable bytes, or is null with cap=0 for size query.
/// Output buffers must not alias the handle or each other.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_surface_recv(
    link: *mut CogletSurfaceLink,
    out: *mut u8,
    cap: usize,
    n: *mut usize,
) -> i32 {
    unsafe { super::coglet_surface_recv(link, out, cap, n) }
}

/// Apply disconnect and free the handle. Null is a no-op. Fenced links are
/// discarded without calling into uncertain service state.
/// # Safety
/// Non-null `link` must be a live handle from open, with no concurrent access.
/// The handle must never be used again, including a second close.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_surface_close(link: *mut CogletSurfaceLink) {
    unsafe { super::coglet_surface_close(link) }
}

/// TEST BUILDS ONLY: inject an unwind while holding both runtime ownership and
/// service locks, exercising the poisoned-state path through an actual C entry.
/// Not present in ordinary release artifacts; never exposed as guest authority.
#[cfg(feature = "ffi-test-hooks")]
#[unsafe(no_mangle)]
pub extern "C" fn coglet_runtime_test_panic() -> i32 {
    super::coglet_runtime_test_panic()
}

/// Create an opaque independent stopped instance from immutable binding JSON.
/// Clears non-null out before validation. Returns 0, -1 invalid, -2 panic.
/// # Safety
/// config references n immutable bytes; out is null or writable pointer storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_runtime_instance_create(
    config: *const u8,
    n: usize,
    out: *mut *mut CogletRuntimeInstance,
) -> i32 {
    unsafe { super::coglet_runtime_instance_create(config, n, out) }
}

/// Start/recover using the same trusted JSON/catalog schema as runtime_start.
/// # Safety
/// instance is null or live and exclusively held with its links; config is readable for n bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_runtime_instance_start(
    instance: *mut CogletRuntimeInstance,
    config: *const u8,
    n: usize,
) -> i32 {
    unsafe { super::coglet_runtime_instance_start(instance, config, n) }
}

/// Status: 0 running, 1 stopped, -1 null, -2 guest failure or caught panic.
/// # Safety
/// instance is null or live with serialized access.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_runtime_instance_status(
    instance: *mut CogletRuntimeInstance,
) -> i32 {
    unsafe { super::coglet_runtime_instance_status(instance) }
}

/// Stop this owner only. Returns 1 with any live links, -1 null, 0 stopped.
/// After panic, close all owned links then stop before restarting.
/// # Safety
/// instance is null or live and exclusively held along with its links.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_runtime_instance_stop(instance: *mut CogletRuntimeInstance) -> i32 {
    unsafe { super::coglet_runtime_instance_stop(instance) }
}

/// Stop and free; null is a successful no-op. Returns 1 with live links without
/// freeing the handle. The handle is consumed only on a 0 return.
/// # Safety
/// Non-null instance is live and exclusively held with its links; no reuse after 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_runtime_instance_destroy(
    instance: *mut CogletRuntimeInstance,
) -> i32 {
    unsafe { super::coglet_runtime_instance_destroy(instance) }
}

/// Open a link bound exclusively to this owner. Use the existing send/recv/close.
/// Clears non-null out before validation. ABI version is 1.
/// # Safety
/// instance is null or live, exclusively held with its links; out is null or writable pointer storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_surface_open_instance(
    instance: *mut CogletRuntimeInstance,
    abi_version: u32,
    out: *mut *mut CogletSurfaceLink,
) -> i32 {
    unsafe { super::coglet_surface_open_instance(instance, abi_version, out) }
}

/// TEST BUILDS ONLY: inject an unwind holding this owner's service locks.
/// # Safety
/// instance is null or live and exclusively held with its links.
#[cfg(feature = "ffi-test-hooks")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coglet_runtime_instance_test_panic(
    instance: *mut CogletRuntimeInstance,
) -> i32 {
    unsafe { super::coglet_runtime_instance_test_panic(instance) }
}
