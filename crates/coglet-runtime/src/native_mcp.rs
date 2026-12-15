//! App-owned MCP publication authority. It is independent of the managed
//! output lease and has no durable enable state.
use crate::{OutputGate, Result, SurfaceBinding, TrustedExtensionCatalog};
use std::{
    collections::BTreeSet,
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// One connection attempt approved by the trusted native app supervisor.
#[must_use]
pub struct NativeMcpApproval {
    authority: Arc<NativeMcpAuthority>,
}

/// Sticky revocation for one approval. The supervisor must also cancel and
/// join the socket driver on disable. This handle revokes physical publication
/// synchronously, independently of service or guest work.
#[must_use]
pub struct NativeMcpRevoker {
    authority: Arc<NativeMcpAuthority>,
}

pub(crate) struct NativeMcpAuthority {
    binding: SurfaceBinding,
    operations: BTreeSet<String>,
    cutoff: Instant,
    revoked: AtomicBool,
    publication: Mutex<()>,
}

impl NativeMcpApproval {
    #[cfg(test)]
    pub(crate) fn authority(&self) -> &NativeMcpAuthority {
        &self.authority
    }

    pub(crate) fn into_authority(self) -> Arc<NativeMcpAuthority> {
        self.authority
    }

    /// Preflight the target coordinator before any bearer or protocol bytes.
    pub fn check_runtime(&self, service: &crate::RuntimeService) -> Result<()> {
        self.authority.check_live()?;
        service.check_native_mcp_service(&self.authority.binding, &self.authority)
    }

    /// Mint a single-use approval after the trusted app supervisor has obtained
    /// native approval for this installed binding, operation set and lifetime.
    /// The supervisor must source the binding and choices from trusted app
    /// state. The library validates their shape and bounds; it does not verify
    /// UI approval or replace per-invocation helper policy for MCP writes.
    /// The monotonic lifetime begins here and is capped at 300 seconds.
    pub fn from_trusted_supervisor(
        binding: SurfaceBinding,
        operations: &[&str],
        lifetime: Duration,
    ) -> Result<(Self, NativeMcpRevoker)> {
        if lifetime.is_zero() || lifetime > Duration::from_secs(300) {
            return Err("native MCP approval lifetime must be in (0, 300s]".into());
        }
        let cutoff = Instant::now()
            .checked_add(lifetime)
            .ok_or("native MCP approval lifetime overflow")?;
        Self::from_trusted_supervisor_until(binding, operations, cutoff)
    }

    /// Preserve an approval's existing monotonic cutoff through setup.
    pub fn from_trusted_supervisor_until(
        binding: SurfaceBinding,
        operations: &[&str],
        cutoff: Instant,
    ) -> Result<(Self, NativeMcpRevoker)> {
        let now = Instant::now();
        if cutoff <= now || cutoff.duration_since(now) > Duration::from_secs(300) {
            return Err("native MCP approval lifetime must be in (0, 300s]".into());
        }
        binding.native_mcp_owner()?;
        let operations = selected_operations(operations)?;
        let authority = Arc::new(NativeMcpAuthority {
            binding,
            operations,
            cutoff,
            revoked: AtomicBool::new(false),
            publication: Mutex::new(()),
        });
        Ok((
            Self {
                authority: authority.clone(),
            },
            NativeMcpRevoker { authority },
        ))
    }
}

impl NativeMcpRevoker {
    /// Permanently refuse new publication without waiting on the wire.
    /// A supervisor using this fence must cancel the driver and join it or
    /// terminate the process before acknowledging shutdown.
    pub fn begin_revocation(&self) {
        self.authority.revoked.store(true, Ordering::SeqCst);
    }

    /// Refuse queued and future sends, and drain any one send already in the
    /// publication section before returning. Repeated revocation is harmless.
    pub fn revoke(&self) {
        self.authority.revoke();
    }
}

impl NativeMcpAuthority {
    pub(crate) fn revoke(&self) {
        self.revoked.store(true, Ordering::SeqCst);
        let _drained = self
            .publication
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }

    pub(crate) fn has_operations(&self, operations: &[serde_json::Value]) -> bool {
        operations.len() == self.operations.len()
            && operations
                .iter()
                .all(|op| op.as_str().is_some_and(|op| self.operations.contains(op)))
    }

    pub(crate) fn cutoff(&self) -> Instant {
        self.cutoff
    }

    pub(crate) fn check_live(&self) -> Result<()> {
        if self.revoked.load(Ordering::SeqCst) {
            return Err("native MCP approval revoked".into());
        }
        if Instant::now() >= self.cutoff {
            return Err("native MCP approval expired".into());
        }
        Ok(())
    }

    pub(crate) fn matches(&self, binding: &SurfaceBinding, operations: &[&str]) -> Result<()> {
        if &self.binding != binding || self.operations != selected_operations(operations)? {
            return Err("native MCP approval binding or operations mismatch".into());
        }
        self.check_live()
    }

    pub(crate) fn permits_operation(&self, operation: &str) -> bool {
        self.operations.contains(operation)
    }

    pub(crate) fn check_catalog(&self, catalog: &TrustedExtensionCatalog) -> Result<()> {
        for operation in &self.operations {
            let (entry, direction) = mcp_operation(operation).ok_or("invalid MCP operation")?;
            if catalog.binding(operation, direction)?.0 != entry
                || !catalog.single_owner(operation)
                || !catalog.resources(operation).is_empty()
            {
                return Err("native MCP operation disagrees with the trusted catalog".into());
            }
        }
        Ok(())
    }

    pub(crate) fn send_before(
        &self,
        stream: &UnixStream,
        bytes: &[u8],
        deadline: Option<Instant>,
    ) -> Result<()> {
        self.send_with_grant_before(stream, bytes, deadline, None)
    }

    pub(crate) fn send_with_grant_before(
        &self,
        stream: &UnixStream,
        bytes: &[u8],
        deadline: Option<Instant>,
        grant_cutoff: Option<u64>,
    ) -> Result<()> {
        self.send_with_grant_checked(stream, bytes, deadline, grant_cutoff, &|| Ok(()))
    }

    pub(crate) fn send_with_grant_checked(
        &self,
        stream: &UnixStream,
        bytes: &[u8],
        deadline: Option<Instant>,
        grant_cutoff: Option<u64>,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let deadline = deadline.map_or(self.cutoff, |limit| limit.min(self.cutoff));
        let _held = self
            .publication
            .lock()
            .map_err(|_| "native MCP publication poisoned")?;
        self.check_live()?;
        // Only concrete descriptor operations under the lock. The helper
        // checks time again after setting O_NONBLOCK, immediately before send.
        send_nonblocking_checked(stream, bytes, || {
            check()?;
            if let Some(cutoff) = grant_cutoff
                && crate::execution::continuous_micros()? >= cutoff
            {
                return Err("queued native grant expired".into());
            }
            self.check_live()?;
            check_send_deadline(Some(deadline))
        })
    }
}

fn selected_operations(operations: &[&str]) -> Result<BTreeSet<String>> {
    if operations.is_empty() || operations.len() > 5 {
        return Err("invalid native MCP operation selection".into());
    }
    let mut selected = BTreeSet::new();
    for operation in operations {
        if mcp_operation(operation).is_none() || !selected.insert((*operation).to_owned()) {
            return Err("invalid native MCP operation selection".into());
        }
    }
    Ok(selected)
}

pub(crate) fn mcp_operation(operation: &str) -> Option<(&'static str, &'static str)> {
    Some(match operation {
        "mcp.accounts" | "mcp.catalog" => ("mcp.bridge", "read"),
        "mcp.call" => ("mcp.bridge", "action"),
        "mcp.catalog_changed" => ("mcp.bridge", "event"),
        "mcp.write_call" => ("mcp.write", "action"),
        _ => return None,
    })
}

/// Sealed transport dispatch. Incoming-action checks retain the enclosing
/// Authority/coordinator guard through final publication.
#[derive(Clone, Copy)]
pub(crate) enum Publication<'a> {
    Managed(&'a OutputGate),
    Native(&'a NativeMcpAuthority),
}

impl Publication<'_> {
    #[cfg(feature = "device")]
    pub(crate) fn send_incoming_action(
        self,
        stream: &mut UnixStream,
        bytes: &[u8],
        deadline: Option<Instant>,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        match self {
            Self::Managed(gate) => gate.send_before_checked(stream, bytes, deadline, check),
            Self::Native(authority) => {
                let _held = authority
                    .publication
                    .lock()
                    .map_err(|_| "native MCP publication poisoned")?;
                send_nonblocking_checked(stream, bytes, || {
                    authority.check_live()?;
                    check()?;
                    authority.check_live()?;
                    check_send_deadline(deadline)
                })
            }
        }
    }
    pub(crate) fn send(
        self,
        stream: &mut UnixStream,
        bytes: &[u8],
        deadline: Option<Instant>,
    ) -> Result<()> {
        match self {
            Self::Managed(gate) => match deadline {
                Some(limit) => gate.send_before(stream, bytes, Some(limit)),
                None => gate.send(stream, bytes),
            },
            Self::Native(authority) => authority.send_before(stream, bytes, deadline),
        }
    }

    pub(crate) fn send_checked(
        self,
        stream: &mut UnixStream,
        bytes: &[u8],
        deadline: Option<Instant>,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        match self {
            Self::Managed(gate) => gate.send_before_checked(stream, bytes, deadline, check),
            Self::Native(authority) => {
                authority.send_with_grant_checked(stream, bytes, deadline, None, check)
            }
        }
    }

    pub(crate) fn check_native_live(self) -> Result<()> {
        match self {
            Self::Managed(_) => Ok(()),
            Self::Native(authority) => authority.check_live(),
        }
    }
}

pub(crate) fn send_nonblocking_before(
    stream: &UnixStream,
    frame: &[u8],
    deadline: Option<Instant>,
) -> Result<()> {
    send_nonblocking_checked(stream, frame, || check_send_deadline(deadline))
}

fn check_send_deadline(deadline: Option<Instant>) -> Result<()> {
    if deadline.is_some_and(|limit| Instant::now() >= limit) {
        return Err("adapter session deadline expired".into());
    }
    Ok(())
}

pub(crate) fn send_nonblocking_checked(
    stream: &UnixStream,
    frame: &[u8],
    check: impl FnOnce() -> Result<()>,
) -> Result<()> {
    // Darwin Unix sockets require O_NONBLOCK even with MSG_DONTWAIT. Preserve
    // the flags for subsequent timed reads. A short send ends the connection.
    let fd = stream.as_raw_fd();
    // SAFETY: the transport exclusively owns publication on this live socket.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: F_SETFL takes the original flags plus O_NONBLOCK.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let result = check().and_then(|()| {
        // SAFETY: fd is nonblocking and frame is readable for frame.len().
        let sent = unsafe {
            libc::send(
                fd,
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
    });
    // SAFETY: fd is still live and flags came from F_GETFL.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags) } < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, sync::mpsc, thread};

    const WAIT: Duration = Duration::from_secs(4);

    fn approval(lifetime: Duration) -> Result<(NativeMcpApproval, NativeMcpRevoker)> {
        let binding = SurfaceBinding::new(
            format!("surface:{}", "b".repeat(64)),
            vec![format!("coglet:{}", "a".repeat(64))],
        )?;
        NativeMcpApproval::from_trusted_supervisor(binding, &["mcp.accounts"], lifetime)
    }

    #[test]
    fn app_native_authority_has_private_bounded_deadline() {
        assert!(approval(Duration::ZERO).is_err());
        assert!(approval(Duration::from_secs(300) + Duration::from_nanos(1)).is_err());
        let before = Instant::now();
        let (approval, _) = approval(Duration::from_secs(300)).unwrap();
        let after = Instant::now();
        assert!(approval.authority().cutoff() >= before + Duration::from_secs(300));
        assert!(approval.authority().cutoff() <= after + Duration::from_secs(300));
    }

    #[test]
    fn app_native_authority_checks_expiry_after_publication_wait() {
        let (approval, _) = approval(Duration::from_millis(200)).unwrap();
        let (writer, mut peer) = UnixStream::pair().unwrap();
        let authority = approval.into_authority();
        let held = authority.publication.lock().unwrap();
        let publisher = authority.clone();
        let worker = thread::spawn(move || publisher.send_before(&writer, b"expired", None));
        thread::sleep(authority.cutoff().saturating_duration_since(Instant::now()));
        drop(held);
        assert_eq!(
            worker.join().unwrap(),
            Err("native MCP approval expired".into())
        );
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn app_native_authority_revoke_refuses_blocked_publication() {
        let (approval, revoker) = approval(WAIT).unwrap();
        let (writer, mut peer) = UnixStream::pair().unwrap();
        let authority = approval.into_authority();
        authority.send_before(&writer, b"before", None).unwrap();
        let held = authority.publication.lock().unwrap();
        let (ready_tx, ready_rx) = mpsc::channel();
        let publisher = authority.clone();
        let worker = thread::spawn(move || {
            ready_tx.send(()).unwrap();
            publisher.send_before(&writer, b"blocked", None)
        });
        ready_rx.recv_timeout(WAIT).unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        let revoke = thread::spawn(move || {
            revoker.revoke();
            done_tx.send(()).unwrap();
            revoker
        });
        let wait_until = Instant::now() + WAIT;
        while !authority.revoked.load(Ordering::SeqCst) && Instant::now() < wait_until {
            thread::yield_now();
        }
        let signalled = authority.revoked.load(Ordering::SeqCst);
        let returned_early = done_rx.recv_timeout(Duration::from_millis(30)).is_ok();
        drop(held);
        assert!(signalled, "revocation never signalled");
        assert!(!returned_early, "revoke returned before draining custody");
        assert_eq!(
            worker.join().unwrap(),
            Err("native MCP approval revoked".into())
        );
        revoke.join().unwrap().revoke();
        let mut all = Vec::new();
        peer.read_to_end(&mut all).unwrap();
        assert_eq!(all, b"before");
    }

    #[test]
    fn app_native_authority_nonreading_peer_cannot_hold_publication() {
        let (approval, revoker) = approval(WAIT).unwrap();
        let authority = approval.into_authority();
        let (writer, mut peer) = UnixStream::pair().unwrap();
        let started = Instant::now();
        let mut writes = 0;
        let bytes = [42; 4096];
        while authority.send_before(&writer, &bytes, None).is_ok() {
            writes += 1;
            assert!(writes < 4096, "socket buffer never filled");
        }
        revoker.revoke();
        assert!(started.elapsed() < WAIT, "backpressure held publication");
        assert_eq!(
            authority.send_before(&writer, b"after", None),
            Err("native MCP approval revoked".into())
        );
        drop(writer);
        let mut received = Vec::new();
        peer.read_to_end(&mut received).unwrap();
        assert!(writes > 0 && received.len() >= writes * bytes.len());
        assert!(received.iter().all(|byte| *byte == 42));
    }
}

#[cfg(test)]
mod task_scope_tests {
    use super::*;
    use crate::task_scope::{TaskBudget, TaskScopeRouter};
    use std::{io::Read, sync::mpsc, thread};

    #[test]
    fn task_scope_check_retains_native_revocation_guard() {
        let binding = SurfaceBinding::new(
            format!("surface:{}", "b".repeat(64)),
            vec![format!("coglet:{}", "a".repeat(64))],
        )
        .unwrap();
        let (approval, revoker) = NativeMcpApproval::from_trusted_supervisor(
            binding,
            &["mcp.accounts"],
            Duration::from_secs(60),
        )
        .unwrap();
        let authority = approval.into_authority();
        let (writer, mut peer) = UnixStream::pair().unwrap();
        assert!(
            authority
                .send_with_grant_checked(&writer, b"revoked", None, None, &|| {
                    revoker.begin_revocation();
                    Ok(())
                })
                .is_err()
        );
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            peer.read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn task_scope_cancel_after_publication_lock() {
        let mut router = TaskScopeRouter::<()>::new(10).unwrap();
        let (_, scope) = router
            .root(
                "root".into(),
                ["adapter.act".into()].into(),
                TaskBudget {
                    max_calls: 5,
                    max_tokens: 0,
                    deadline: Instant::now() + Duration::from_secs(60),
                },
                1,
            )
            .unwrap();
        scope.admit_outbound("adapter.act", 0).unwrap();
        let binding = SurfaceBinding::new(
            format!("surface:{}", "b".repeat(64)),
            vec![format!("coglet:{}", "a".repeat(64))],
        )
        .unwrap();
        let (approval, _revoker) = NativeMcpApproval::from_trusted_supervisor(
            binding,
            &["mcp.accounts"],
            Duration::from_secs(60),
        )
        .unwrap();
        let authority = approval.into_authority();
        let (writer, mut peer) = UnixStream::pair().unwrap();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let task = scope.clone();
        let worker = thread::spawn(move || {
            authority.send_with_grant_checked(&writer, b"must not publish", None, None, &|| {
                // This callback runs with publication custody, after descriptor setup.
                ready_tx.send(()).unwrap();
                resume_rx.recv().unwrap();
                task.check_active()
                    .map_err(|e| format!("task scope: {e:?}"))
            })
        });
        ready_rx.recv_timeout(Duration::from_secs(4)).unwrap();
        scope.cancel().unwrap();
        resume_tx.send(()).unwrap();
        assert_eq!(worker.join().unwrap(), Err("task scope: Cancelled".into()));
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        assert_eq!(scope.usage().unwrap().calls, 1);
    }
}
