//! The local, latched off-switch.
use super::MAX_REASON_BYTES;
use crate::backend::Backend;
use crate::store::latch;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub(super) struct KillInner {
    pub(super) latched: Arc<AtomicBool>,
    pub(super) reason: Mutex<String>,
    pub(super) backend: Arc<dyn Backend>,
    pub(super) dir: PathBuf,
    pub(super) persist_failed: AtomicBool,
    pub(super) generation: Arc<AtomicU64>,
}

/// Local, latched off-switch. Cloneable and usable from any thread, including while the
/// control queue is full or the runtime is hung: it calls the backend's native
/// [`Backend::stop_all`] directly and never touches the ledger lock or the link. The wire
/// notification (kill + stopped health) follows on the next core tick. No wire message can
/// clear it; only [`Surface::reset_kill`] on a disconnected surface can.
#[derive(Clone)]
pub struct KillSwitch(pub(super) Arc<KillInner>);

impl KillSwitch {
    /// Returns true if this call engaged the latch (false if already latched).
    pub fn trigger(&self, reason: &str) -> bool {
        let mut r: String = reason.chars().take(MAX_REASON_BYTES).collect();
        while r.len() > MAX_REASON_BYTES {
            r.pop();
        }
        if r.is_empty() {
            r = "local operator kill".into();
        }
        let first = !self.0.latched.swap(true, Ordering::SeqCst);
        if first {
            *self.0.reason.lock().unwrap_or_else(|e| e.into_inner()) = r;
        }
        // Reflex first; persistence is best effort and must not delay native stop.
        self.0.backend.stop_all();
        if latch(&self.0.dir).is_err() {
            self.0.persist_failed.store(true, Ordering::SeqCst);
        }
        first
    }
    pub fn is_latched(&self) -> bool {
        self.0.latched.load(Ordering::SeqCst)
    }
    pub(super) fn reason(&self) -> String {
        self.0
            .reason
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}
