//! ADR-0033 §4/§5: process-local output custody and the durable emergency stop
//! obligation seam.
//!
//! `OutputGate` is deliberately independent of router SQL, the runtime service
//! mutex and every guest call: its publication critical section performs the
//! incoming action's final trusted-time/kill check and one nonblocking socket
//! send, without acquiring Authority or coordinator locks. It is created CLOSED at every
//! process start; nothing restores it from storage.
//!
//! The durable half (the pre-armed stop obligation in the SAME WAL as the
//! installed-push state) can only live inside `RuntimeService`'s private state,
//! owned by policy_emergency in the managed/WAL module tree. No lease is enabled
//! before that same-store obligation has committed.
use crate::Result;
#[cfg(all(test, feature = "device"))]
#[path = "incoming_action_publication_tests.rs"]
mod incoming_action_tests;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
};
#[cfg(test)]
use std::time::Duration;

const CLOSED: u8 = 0;
const ENABLED: u8 = 1;
const REVOKED: u8 = 2;
const UNCERTAIN: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseState {
    /// Boot state, and the state after an enable was never granted.
    Closed,
    Enabled,
    /// Explicitly revoked in this daemon instance. Sticky: no re-enable.
    Revoked,
    /// A revoke (or its durable record) could not be completed. Sticky.
    Uncertain,
}
impl LeaseState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Enabled => "enabled",
            Self::Revoked => "revoked",
            Self::Uncertain => "uncertain",
        }
    }
}

/// Per-target output gate. Every publication of bytes to an adapter goes through
/// [`OutputGate::publish`]; revocation linearizes against it.
#[derive(Debug)]
pub struct OutputGate {
    state: AtomicU8,
    publication: Mutex<()>,
    /// ADR-0043: one deferred revoke recorder per target (queued or running).
    recorder: std::sync::atomic::AtomicBool,
}
impl OutputGate {
    #[cfg(test)]
    pub(crate) fn hold_publication(&self) -> std::sync::MutexGuard<'_, ()> {
        self.publication.lock().unwrap()
    }
    /// Always CLOSED: there is intentionally no constructor from stored state.
    pub fn new_closed() -> Arc<Self> {
        Arc::new(Self {
            state: AtomicU8::new(CLOSED),
            publication: Mutex::new(()),
            recorder: std::sync::atomic::AtomicBool::new(false),
        })
    }
    /// Atomically reserve the single deferred-recorder slot; `false` while one
    /// is already queued or running. In-memory work coalescing only.
    pub(crate) fn reserve_recorder(&self) -> bool {
        !self.recorder.swap(true, Ordering::SeqCst)
    }
    pub(crate) fn release_recorder(&self) {
        self.recorder.store(false, Ordering::SeqCst);
    }
    #[cfg(test)]
    pub(crate) fn hold_browser_publication_for_test(&self) -> std::sync::MutexGuard<'_, ()> {
        self.publication.lock().unwrap()
    }
    pub fn state(&self) -> LeaseState {
        match self.state.load(Ordering::SeqCst) {
            CLOSED => LeaseState::Closed,
            ENABLED => LeaseState::Enabled,
            REVOKED => LeaseState::Revoked,
            _ => LeaseState::Uncertain,
        }
    }
    pub fn is_open(&self) -> bool {
        self.state.load(Ordering::SeqCst) == ENABLED
    }
    /// Only CLOSED -> ENABLED. Revoked/uncertain/already-enabled all refuse; a
    /// revoked gate can be reopened only by a new daemon process.
    pub fn enable(&self) -> Result<()> {
        self.state
            .compare_exchange(CLOSED, ENABLED, Ordering::SeqCst, Ordering::SeqCst)
            .map(|_| ())
            .map_err(|_| "permission_denied: output lease cannot be enabled in this state".into())
    }
    /// Close synchronously, independently of SQL, runtime custody and guests.
    /// The state change excludes new publishers; draining the one nonblocking
    /// send already holding publication custody excludes post-return exposure.
    /// Never abandon a still-running publisher on a timeout.
    pub fn revoke(&self) -> Result<()> {
        // Preserve a prior UNCERTAIN; otherwise REVOKED.
        let mut cur = self.state.load(Ordering::SeqCst);
        loop {
            let next = if cur == UNCERTAIN { UNCERTAIN } else { REVOKED };
            match self
                .state
                .compare_exchange(cur, next, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
        // Only a single nonblocking send may own this mutex in production.
        // Never return while a publisher can still expose bytes: a timeout here
        // would turn an uncertainty report into a post-return physical effect.
        let _drained = self.publication.lock().unwrap_or_else(|p| p.into_inner());
        Ok(())
    }
    /// Sticky closed-and-unknown (failed durable record, drain overrun).
    pub fn mark_uncertain(&self) {
        self.state.store(UNCERTAIN, Ordering::SeqCst);
    }
    /// Expose one complete framed buffer with exactly one nonblocking syscall.
    /// A short write or backpressure ends the connection; never wait for a peer
    /// while holding publication custody. Buffer construction happens outside.
    pub(crate) fn send(
        &self,
        stream: &mut std::os::unix::net::UnixStream,
        frame: &[u8],
    ) -> Result<()> {
        self.send_before(stream, frame, None)
    }
    /// Optional outbound deadline is checked WITH publication custody, not
    /// before waiting for it. Existing listeners use the exact undated path.
    pub(crate) fn send_before(
        &self,
        stream: &mut std::os::unix::net::UnixStream,
        frame: &[u8],
        deadline: Option<std::time::Instant>,
    ) -> Result<()> {
        self.send_before_checked(stream, frame, deadline, &|| Ok(()))
    }
    /// Incoming-action authority recheck while owning final publication.
    /// The caller already owns Authority/coordinator custody; the check must
    /// never acquire those locks again or invoke guest/adapter work.
    pub(crate) fn send_before_checked(
        &self,
        stream: &mut std::os::unix::net::UnixStream,
        frame: &[u8],
        deadline: Option<std::time::Instant>,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        use std::os::fd::AsRawFd;
        // This transport owns the stream exclusively, without cloned descriptors
        // or concurrent readers. Darwin Unix sockets can block despite per-call
        // MSG_DONTWAIT, so set O_NONBLOCK for the publication and restore the
        // original descriptor flags before the transport resumes its reads.
        self.publish(|| {
            let fd = stream.as_raw_fd();
            // SAFETY: fd is a live socket; F_GETFL takes no third argument.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags < 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            // SAFETY: F_SETFL takes the flags returned by F_GETFL plus O_NONBLOCK.
            if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let result = if deadline.is_some_and(|limit| std::time::Instant::now() >= limit) {
                Err("adapter session deadline expired".into())
            } else if let Err(error) = check() {
                Err(error)
            } else if self.state.load(Ordering::SeqCst) != ENABLED {
                Err("unavailable: output lease closed".into())
            } else if deadline.is_some_and(|limit| std::time::Instant::now() >= limit) {
                Err("adapter session deadline expired".into())
            } else {
                // SAFETY: stream owns a live nonblocking fd; frame is readable for frame.len().
                let sent = unsafe {
                    libc::send(
                        stream.as_raw_fd(),
                        frame.as_ptr().cast(),
                        frame.len(),
                        libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
                    )
                };
                if sent < 0 {
                    Err(std::io::Error::last_os_error().to_string())
                } else if sent as usize != frame.len() {
                    Err("unavailable: partial output frame; closing connection".into())
                } else {
                    Ok(())
                }
            };
            // SAFETY: fd remains live and flags are its original F_GETFL result.
            // A restore failure closes the connection, never resumes reads with
            // unexpected flags or retries publication.
            if unsafe { libc::fcntl(fd, libc::F_SETFL, flags) } < 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            result
        })?
    }
    /// One original browser-channel nonblocking poll, with the SAME publication
    /// exclusion as send. No queued flush, retry or wait survives this call.
    #[cfg(all(unix, feature = "device"))]
    pub(crate) fn poll_browser_write(
        &self,
        stream: &mut std::os::unix::net::UnixStream,
        bytes: &[u8],
        deadline: std::time::Instant,
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.poll_browser_dispatch_write(stream, bytes, deadline, None, &mut || Ok(()))
    }
    #[cfg(all(unix, feature = "device"))]
    pub(crate) fn poll_browser_dispatch_write(
        &self,
        stream: &mut std::os::unix::net::UnixStream,
        bytes: &[u8],
        deadline: std::time::Instant,
        permit: Option<&crate::browser_work::BrowserDispatchWritePermit<'_>>,
        store_recheck: &mut dyn FnMut() -> std::io::Result<()>,
    ) -> std::task::Poll<std::io::Result<usize>> {
        use std::io::Write;
        use std::task::Poll;
        match self.publish(|| {
            // Re-sample INSIDE publication custody, after any guard wait.
            if std::time::Instant::now() >= deadline {
                Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "browser channel expired",
                ))
            } else if permit.is_some_and(|p| p.check_current().is_err()) {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "original browser authority fenced",
                ))
            } else {
                store_recheck().and_then(|()| stream.write(bytes))
            }
        }) {
            Ok(Err(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) =>
            {
                Poll::Pending
            }
            Ok(result) => Poll::Ready(result),
            Err(_) => Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "output lease fenced",
            ))),
        }
    }
    /// Only bounded nonblocking sends belong here: do not place blocking callbacks,
    /// allocations, retries, service locks or guest calls in this critical section.
    fn publish<R>(&self, expose: impl FnOnce() -> R) -> Result<R> {
        let _held = self
            .publication
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.state.load(Ordering::SeqCst) != ENABLED {
            return Err("unavailable: output lease closed".into());
        }
        Ok(expose())
    }
}

/// The exact stop to reconcile: retained BEFORE the lease is granted, in the
/// installed-push WAL. `request` is the full original `hub.stop` envelope whose
/// `operation_intent` digest equals `intent`; reconcile never re-derives actor,
/// ticket or ID from a reader or from live configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmergencyObligation {
    pub version: u8,
    pub target: String,
    pub operation_id: String,
    pub intent: String,
    pub request: Value,
    pub actor: String,
    pub ticket: Option<String>,
    pub grant_generation: u64,
    pub delegation_generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]

pub enum EmergencyStatus {
    /// No obligation has ever been retained for this WAL.
    None,
    /// Retained; no revoke recorded. After a restart this is UNRESOLVED: a
    /// failed revoke write is indistinguishable from "never revoked", so it must
    /// be reconciled (stop applied) before any new lease.
    Armed(EmergencyObligation),
    /// Revoke durably recorded; stop receipt not yet applied.
    StopPending(EmergencyObligation),
    /// Authoritative applied stop receipt recorded for this obligation.
    Stopped(EmergencyObligation),
}

/// Durable emergency custody. REQUIRED integration (managed.rs / policy_state.rs
/// owner): implement on `RuntimeService` inside the same module tree as
/// `ManagedState` (private `state`/`store`), persisting in the existing WAL via
/// `commit_managed`-style atomic frames, never a second store:
///
/// * `emergency_status` — read-only, from the committed state.
/// * `emergency_retain` — one atomic frame. `None` -> `Armed`. Identical
///   obligation while `Armed` -> idempotent Ok. `Stopped` with a DIFFERENT
///   `operation_id` -> replace with new `Armed`. Anything else (StopPending, or
///   same ID after Stopped, or a changed obligation while Armed/StopPending) ->
///   `conflict`. Must reject an `operation_id` already used in `operations` or by
///   the install receipt (existing ID-collision rule).
/// * `emergency_record_revoked` — `Armed|StopPending` -> `StopPending` (records
///   the daemon instance); idempotent; `None`/`Stopped` -> Ok without change.
/// * `emergency_record_stopped` — requires `receipt.state == "applied"` for the
///   obligation's `operation_id` AND `unresolved_attempt.is_none()`; else Err and
///   no change. Never erases historical receipts.
///
/// Open/replay must validate the record (version, obligation intent digest) and
/// fail closed on a corrupt one.
pub(crate) trait EmergencyCustody {
    fn emergency_status(&self, target: &str) -> Result<EmergencyStatus>;
    fn emergency_retain(&mut self, obligation: &EmergencyObligation) -> Result<()>;
    fn emergency_record_revoked(&mut self, target: &str, daemon_instance: &str) -> Result<()>;
    fn emergency_record_stopped(&mut self, target: &str, receipt: &Value) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn nonreading_peer_cannot_hold_revoke_or_expose_after_return() {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        let (mut writer, mut reader) = std::os::unix::net::UnixStream::pair().unwrap();
        // SAFETY: writer owns the live socket descriptor.
        let original_flags = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_GETFL) };
        assert!(original_flags >= 0);
        reader
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let gate = OutputGate::new_closed();
        gate.enable().unwrap();
        let bytes = [42u8; 4096];
        let started = std::time::Instant::now();
        let mut writes = 0;
        while gate.send(&mut writer, &bytes).is_ok() {
            writes += 1;
            // SAFETY: writer still owns this live descriptor.
            assert_eq!(
                unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_GETFL) },
                original_flags
            );
            assert!(writes < 4096, "socket buffer never reached backpressure");
        }
        // Failed/backpressured publication also restores flags before reads.
        // SAFETY: writer still owns this live descriptor.
        assert_eq!(
            unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_GETFL) },
            original_flags
        );
        assert!(writes > 0, "authorized pre-revoke publication control");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "send blocked on a nonreading peer"
        );
        gate.revoke().unwrap();
        assert!(gate.send(&mut writer, b"post-return").is_err());
        drop(writer);
        let mut received = Vec::new();
        reader.read_to_end(&mut received).unwrap();
        assert!(received.len() >= writes * bytes.len());
        assert!(received.iter().all(|b| *b == 42));
        assert!(!gate.is_open());
    }

    #[test]
    fn outbound_deadline_is_rechecked_after_publication_lock_wait() {
        use std::io::Read;
        let gate = OutputGate::new_closed();
        gate.enable().unwrap();
        let (mut writer, mut reader) = std::os::unix::net::UnixStream::pair().unwrap();
        let held = gate.publication.lock().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_millis(100);
        let other = gate.clone();
        let worker =
            std::thread::spawn(move || other.send_before(&mut writer, b"expired", Some(deadline)));
        std::thread::sleep(Duration::from_millis(150));
        drop(held);
        assert_eq!(
            worker.join().unwrap(),
            Err("adapter session deadline expired".into())
        );
        assert_eq!(reader.read(&mut [0]).unwrap(), 0);
        // The expired attempt did not mutate the shared lease.
        assert!(gate.is_open());
    }

    #[test]
    fn publication_preserves_an_already_nonblocking_stream() {
        use std::os::fd::AsRawFd;
        let (mut writer, _reader) = std::os::unix::net::UnixStream::pair().unwrap();
        writer.set_nonblocking(true).unwrap();
        // SAFETY: writer owns this live socket descriptor.
        let flags = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_GETFL) };
        assert!(flags >= 0);
        assert_ne!(flags & libc::O_NONBLOCK, 0);
        let gate = OutputGate::new_closed();
        gate.enable().unwrap();
        gate.send(&mut writer, b"authorized").unwrap();
        // SAFETY: writer still owns this live descriptor.
        assert_eq!(
            unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_GETFL) },
            flags
        );
    }

    #[test]
    fn gate_boots_closed_and_refuses_publication() {
        let gate = OutputGate::new_closed();
        assert_eq!(gate.state(), LeaseState::Closed);
        assert!(gate.publish(|| unreachable!()).is_err());
        gate.enable().unwrap();
        assert_eq!(gate.publish(|| 7).unwrap(), 7);
        assert!(gate.enable().is_err(), "no double enable");
    }

    #[test]
    #[cfg(all(unix, feature = "device"))]
    fn browser_channel_expiry_is_rechecked_after_publication_guard_wait() {
        use std::io::Read;
        use std::task::Poll;
        use std::time::Instant;
        let gate = OutputGate::new_closed();
        gate.enable().unwrap();
        let (mut stream, mut peer) = std::os::unix::net::UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        peer.set_nonblocking(true).unwrap();
        let held = gate.publication.lock().unwrap();
        let (entered, ready) = std::sync::mpsc::channel();
        let deadline = Instant::now() + Duration::from_millis(30);
        let writer = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                entered.send(()).unwrap();
                let result =
                    gate.poll_browser_write(&mut stream, b"expired original bytes", deadline);
                // Publish EOF before returning the thread result. Relying on
                // eventual capture destruction can race a nonblocking peer read
                // even after join; that is not an expired-byte publication.
                stream.shutdown(std::net::Shutdown::Both).unwrap();
                drop(stream);
                result
            })
        };
        ready.recv_timeout(Duration::from_secs(1)).unwrap();
        std::thread::sleep(
            deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1),
        );
        drop(held);
        assert!(
            matches!(writer.join().unwrap(), Poll::Ready(Err(e)) if e.kind() == std::io::ErrorKind::TimedOut)
        );
        // The writer's descriptor has closed; no expired bytes preceded EOF.
        let mut byte = [0];
        assert_eq!(peer.read(&mut byte).unwrap(), 0);
    }

    #[test]
    fn revoke_is_sticky_and_blocks_later_publication() {
        let gate = OutputGate::new_closed();
        gate.enable().unwrap();
        gate.revoke().unwrap();
        assert_eq!(gate.state(), LeaseState::Revoked);
        assert!(gate.publish(|| unreachable!()).is_err());
        assert!(gate.enable().is_err(), "revoked gate cannot be re-enabled");
        gate.mark_uncertain();
        assert_eq!(gate.state(), LeaseState::Uncertain);
        gate.revoke().unwrap();
        assert_eq!(
            gate.state(),
            LeaseState::Uncertain,
            "uncertain is preserved"
        );
        let closed = OutputGate::new_closed();
        closed.revoke().unwrap();
        assert!(closed.enable().is_err(), "revoke before enable is sticky");
    }

    #[test]
    fn revoke_waits_for_started_write_and_nothing_follows() {
        let gate = OutputGate::new_closed();
        gate.enable().unwrap();
        let started = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let writer = {
            let (gate, started, finished) = (gate.clone(), started.clone(), finished.clone());
            std::thread::spawn(move || {
                gate.publish(|| {
                    started.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(150));
                    finished.store(true, Ordering::SeqCst);
                })
                .unwrap();
            })
        };
        while !started.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        gate.revoke().unwrap();
        assert!(
            finished.load(Ordering::SeqCst),
            "revoke returned only after the pre-revoke exposure completed"
        );
        writer.join().unwrap();
        let exposed_after = AtomicBool::new(false);
        assert!(
            gate.publish(|| exposed_after.store(true, Ordering::SeqCst))
                .is_err()
        );
        assert!(!exposed_after.load(Ordering::SeqCst));
    }

    #[test]
    fn concurrent_publishers_never_expose_after_revoke_returns() {
        let gate = OutputGate::new_closed();
        gate.enable().unwrap();
        let revoked = Arc::new(AtomicBool::new(false));
        let violations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let (gate, revoked, violations) =
                    (gate.clone(), revoked.clone(), violations.clone());
                std::thread::spawn(move || {
                    for _ in 0..20_000 {
                        let _ = gate.publish(|| {
                            if revoked.load(Ordering::SeqCst) {
                                violations.fetch_add(1, Ordering::SeqCst);
                            }
                        });
                    }
                })
            })
            .collect();
        std::thread::sleep(Duration::from_millis(2));
        gate.revoke().unwrap();
        revoked.store(true, Ordering::SeqCst);
        for worker in workers {
            worker.join().unwrap();
        }
        assert_eq!(violations.load(Ordering::SeqCst), 0);
    }
}
