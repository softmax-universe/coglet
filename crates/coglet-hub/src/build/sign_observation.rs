//! Per-candidate diagnostics, never an authority, registry, or signing bypass.
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
/// Read-only observation of invocations of the qualified R3 issuer and router
/// signing operations. Disposable preflight keys are intentionally excluded.
#[derive(Clone, Default)]
pub struct SigningInvocations(Arc<AtomicUsize>);
impl SigningInvocations {
    pub fn count(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
    pub(super) fn record(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}
