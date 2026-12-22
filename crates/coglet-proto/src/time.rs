//! Clocks and timers for the transport. Browsers have no `std::time` clock, so
//! there these come from the crate iroh itself uses for that.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
pub use {
    std::time::SystemTime,
    tokio::time::{Instant, sleep, sleep_until, timeout, timeout_at},
};

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub use n0_future::time::{Instant, SystemTime, sleep, sleep_until, timeout};

/// `tokio::time::timeout_at`, which the browser clock crate leaves out.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub fn timeout_at<F: IntoFuture>(
    deadline: Instant,
    future: F,
) -> n0_future::time::Timeout<F::IntoFuture> {
    timeout(deadline.saturating_duration_since(Instant::now()), future)
}
