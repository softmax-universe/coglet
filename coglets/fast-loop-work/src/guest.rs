//! One role-specific Wasm ABI entrypoint.
use super::*;
use coglet_guest_rust::coglet;

#[cfg(any(
    all(feature = "guest-ask", feature = "guest-mission"),
    all(feature = "guest-ask", feature = "guest-many-bodies"),
    all(feature = "guest-ask", feature = "guest-body-worker"),
    all(feature = "guest-mission", feature = "guest-many-bodies"),
    all(feature = "guest-mission", feature = "guest-body-worker"),
    all(feature = "guest-many-bodies", feature = "guest-body-worker"),
))]
compile_error!("enable exactly one guest-* feature: one .wasm exports one handle entrypoint");

/// ADR-0051 ask consumer (`coglet_fast_loop_work.wasm`, manifest.json).
#[cfg(feature = "guest-ask")]
#[coglet]
fn guest_handle<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    wake(ctx, events)
}
/// Slow-loop mission guest (`mission-manifest.json`).
#[cfg(feature = "guest-mission")]
#[coglet]
fn guest_handle<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    mission::wake(ctx, events)
}
/// Many-bodies dispatcher (`many-bodies-manifest.json`). A provisioned worker
/// config is a role conflict: a dispatcher binary never executes the worker role.
#[cfg(feature = "guest-many-bodies")]
#[coglet]
fn guest_handle<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    many::dispatcher_wake(ctx, events)
}
/// Body worker (`body-worker-manifest.json`). A provisioned dispatcher config is
/// a role conflict: a worker binary never executes the dispatcher role.
#[cfg(feature = "guest-body-worker")]
#[coglet]
fn guest_handle<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    many::worker_wake(ctx, events)
}
