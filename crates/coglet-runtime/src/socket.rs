//! Linux/Apple authenticated local transport, optionally attached to the durable
//! coordinator. Probe-only callers retain the same negotiation shell.
use crate::mcp_connector::NativeMcpConnection;
use crate::native_mcp::{NativeMcpAuthority, Publication, send_nonblocking_before};
use crate::phase_evidence::{Phase, mark};
use crate::{OutputGate, Result, SURFACE_MAX_FRAME, SurfaceBinding, SurfaceSession};
#[cfg(feature = "device")]
#[path = "browser_socket.rs"]
mod browser_work;
#[cfg(feature = "device")]
pub use browser_work::{BrowserWorkAdapterSession, BrowserWorkSocketWriter};
#[cfg(all(test, target_os = "linux"))]
#[path = "d1_socket_tests.rs"]
mod d1_tests;
#[cfg(test)]
#[path = "outbound_socket_tests.rs"]
pub(crate) mod outbound_tests;
#[cfg(test)]
#[path = "phase_socket_tests.rs"]
mod phase_tests;
use std::sync::Arc;
use std::{
    fs,
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub struct SurfaceListener {
    listener: UnixListener,
    path: PathBuf,
    inode: u64,
    device: u64,
    peer_uid: u32,
    native_mcp_only: bool,
    binding: SurfaceBinding,
    service: Option<std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>>,
    gate: Option<Arc<OutputGate>>,
}
impl SurfaceListener {
    /// The supervisor must provide a path with a private owned immediate parent,
    /// under trusted ancestors. Refuse stale sockets rather than unlinking a live
    /// listener or following a symlink. Peer UID is explicit supervisor policy.
    pub fn bind(path: &Path, peer_uid: u32, binding: SurfaceBinding) -> Result<Self> {
        if !path.is_absolute() {
            return Err("socket path must be absolute".into());
        }
        let parent = path.parent().ok_or("socket has no parent")?;
        match fs::DirBuilder::new().mode(0o700).create(parent) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.to_string()),
        }
        let meta = fs::symlink_metadata(parent).map_err(|e| e.to_string())?;
        // SAFETY: geteuid has no preconditions.
        if !meta.is_dir()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o7777 != 0o700
        {
            return Err("socket parent must be owned directory mode 0700".into());
        }
        let listener = UnixListener::bind(path).map_err(|e| e.to_string())?;
        let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        let result = Self {
            listener,
            path: path.to_owned(),
            inode: meta.ino(),
            device: meta.dev(),
            peer_uid,
            native_mcp_only: false,
            binding,
            service: None,
            gate: None,
        };
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        Ok(result)
    }
    pub fn serve_one(&self) -> Result<()> {
        self.serve_one_reporting(|_| {})
    }

    /// Report a terminal diagnostic while the accepted stream is still owned.
    /// App supervisors use this ordering so peer EOF cannot race their evidence.
    pub fn serve_one_reporting(&self, report: impl FnOnce(&str)) -> Result<()> {
        let (mut stream, _) = self.listener.accept().map_err(|e| e.to_string())?;
        let result = serve_with_service_to_until(
            &mut stream,
            self.peer_uid,
            self.binding.clone(),
            self.service.clone(),
            self.gate.clone(),
            &mut std::io::stderr(),
            None,
            self.native_mcp_only,
        );
        if let Err(error) = &result {
            report(error);
        }
        result
    }

    /// Reserve MCP for the separately authenticated, finite native attachment.
    pub fn with_native_mcp_only(mut self) -> Self {
        self.native_mcp_only = true;
        self
    }

    /// ADR-0033: every byte this listener writes passes the output gate at the
    /// moment of exposure. Without a gate the legacy behavior is unchanged.
    pub fn with_output_gate(mut self, gate: Arc<OutputGate>) -> Self {
        self.gate = Some(gate);
        self
    }
    /// Attach the durable coordinator before accepting any connection.
    pub fn with_service(
        mut self,
        service: std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>,
    ) -> Result<Self> {
        {
            let mut guard = service.lock().map_err(|_| "runtime service poisoned")?;
            guard.supervised_now()?;
            guard.enable_phase_sink();
        }
        self.service = Some(service);
        Ok(self)
    }
}
impl Drop for SurfaceListener {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.ino() == self.inode && m.dev() == self.device)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// One already-connected outbound adapter channel, owned by its supervisor.
///
/// # Authentication precondition
/// The trusted caller MUST finish native peer code-signing (including the
/// required TeamID/runtime policy) AND bearer authentication before handing over
/// this stream. Kernel UID checking here is defense in depth, NOT full adapter
/// authentication. This API neither connects nor authenticates those policies,
/// creates grants, retries, reconnects, nor attaches anything to the daemon.
///
/// No worker is spawned. The caller runs `run_for` on a thread it owns and joins;
/// dropping its stop handle shuts down both directions, including blocked I/O.
/// The output gate is mandatory and is never enabled by this driver.
#[must_use]
pub struct OutboundAdapterSession {
    stream: UnixStream,
    binding: SurfaceBinding,
    service: Arc<std::sync::Mutex<crate::RuntimeService>>,
    gate: Arc<OutputGate>,
    peer_uid: u32,
}

/// Supervisor-owned cancellation capability. Dropping it also cancels the
/// channel. Cancellation closes both socket directions. On policy disable,
/// the supervisor first revokes the managed gate or native approval, then
/// cancels and joins this channel's driver.
#[must_use]
pub struct AdapterSessionStop {
    stream: UnixStream,
}
impl AdapterSessionStop {
    pub fn cancel(&self) -> Result<()> {
        self.stream
            .shutdown(std::net::Shutdown::Both)
            .map_err(|e| e.to_string())
    }
}
impl Drop for AdapterSessionStop {
    fn drop(&mut self) {
        let _ = self.cancel();
    }
}
impl OutboundAdapterSession {
    /// See the mandatory authentication precondition on this type. Rejects a
    /// wrong kernel UID before service access or any protocol read/write.
    pub fn from_authenticated_stream(
        stream: UnixStream,
        binding: SurfaceBinding,
        service: Arc<std::sync::Mutex<crate::RuntimeService>>,
        expected_peer_uid: u32,
        gate: Arc<OutputGate>,
    ) -> Result<(Self, AdapterSessionStop)> {
        if peer_uid(&stream)? != expected_peer_uid {
            return Err("unauthenticated peer UID".into());
        }
        let stop = AdapterSessionStop {
            stream: stream.try_clone().map_err(|e| e.to_string())?,
        };
        {
            let mut guard = service.lock().map_err(|_| "runtime service poisoned")?;
            guard.supervised_now()?;
            guard.enable_phase_sink();
        }
        Ok((
            Self {
                stream,
                binding,
                service,
                gate,
                peer_uid: expected_peer_uid,
            },
            stop,
        ))
    }

    /// Run the existing durable socket pump once, with a finite wall-clock
    /// lifetime in addition to its existing whole-frame and write timeouts.
    /// EOF may return Ok; cancellation may return EOF or an I/O error. On every
    /// normal return the durable session disconnects and the socket shuts down.
    /// Like the listener, this assumes service operations and mutex holders
    /// terminate; socket deadlines cannot interrupt an engine or mutex holder.
    pub fn run_for(mut self, max_lifetime: Duration) -> Result<()> {
        if max_lifetime.is_zero() {
            return Err("adapter session lifetime must be positive".into());
        }
        let deadline = Instant::now()
            .checked_add(max_lifetime)
            .ok_or("adapter session lifetime overflow")?;
        serve_with_service_to_until(
            &mut self.stream,
            self.peer_uid,
            self.binding.clone(),
            Some(self.service.clone()),
            Some(self.gate.clone()),
            // Never wait for stderr's lock or pipe capacity on this bounded
            // driver. The supervisor can read the service's phase sink after
            // joining; listener diagnostics retain their existing behavior.
            &mut std::io::sink(),
            Some(deadline),
            false,
        )
    }
}
impl Drop for OutboundAdapterSession {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// One app-owned MCP channel using the existing surface-service coordinator.
/// The caller owns the driver thread. On disable, revoke the approval, cancel
/// using the returned stop handle, and join. The driver never spawns threads or
/// reconnects. Service/guest calls must return before the driver can join.
#[must_use]
pub struct NativeMcpAdapterSession {
    stream: UnixStream,
    session: SurfaceSession,
    authority: Arc<NativeMcpAuthority>,
}

impl NativeMcpAdapterSession {
    /// Attach only the exact installed binding and operation selection from the
    /// consumed native approval to the supervisor's app-owned runtime WAL.
    /// Keep this app-owned coordinator in place through join. Its trusted MCP
    /// catalog must already be provisioned.
    pub fn from_connection(
        connection: NativeMcpConnection,
        binding: SurfaceBinding,
        operations: &[&str],
        service: Arc<std::sync::Mutex<crate::RuntimeService>>,
    ) -> Result<(Self, AdapterSessionStop)> {
        let (stream, authority, expected_uid) = connection.into_parts();
        authority.matches(&binding, operations)?;
        if peer_uid(&stream)? != expected_uid {
            return Err("unauthenticated peer UID".into());
        }
        let session = SurfaceSession::with_native_mcp_service(binding, service, authority.clone())?;
        let stop = AdapterSessionStop {
            stream: stream.try_clone().map_err(|e| e.to_string())?,
        };
        Ok((
            Self {
                stream,
                session,
                authority,
            },
            stop,
        ))
    }

    #[cfg(test)]
    pub(crate) fn test_session(&mut self) -> &mut SurfaceSession {
        &mut self.session
    }

    #[cfg(test)]
    pub(crate) fn test_flush(&mut self) -> Result<()> {
        flush_until(
            &mut self.stream,
            &mut self.session,
            Some(Publication::Native(&self.authority)),
            Some(self.authority.cutoff()),
        )
    }

    /// Run once using the cutoff sampled when the supervisor minted approval.
    /// The physical send checks that cutoff even after a service or lock wait.
    pub fn run(self) -> Result<()> {
        self.run_with_ready(|| {})
    }

    /// Notify the supervisor once the exact approved live grant has arrived.
    pub fn run_with_ready(mut self, ready: impl FnOnce()) -> Result<()> {
        self.authority.check_live()?;
        let mut ready = Some(ready);
        serve_attached_session(
            &mut self.stream,
            &mut self.session,
            Some(Publication::Native(&self.authority)),
            &mut std::io::sink(),
            Some(self.authority.cutoff()),
            &mut |session, now| {
                if session.native_mcp_ready(now)
                    && let Some(ready) = ready.take()
                {
                    ready();
                }
            },
        )
    }
}

impl Drop for NativeMcpAdapterSession {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

pub fn serve(stream: UnixStream, peer_uid: u32, binding: SurfaceBinding) -> Result<()> {
    serve_with_service(stream, peer_uid, binding, None, None)
}
fn serve_with_service(
    mut stream: UnixStream,
    peer_uid: u32,
    binding: SurfaceBinding,
    service: Option<std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>>,
    gate: Option<Arc<OutputGate>>,
) -> Result<()> {
    serve_with_service_to(
        &mut stream,
        peer_uid,
        binding,
        service,
        gate,
        &mut std::io::stderr(),
    )
}
fn serve_with_service_to(
    stream: &mut UnixStream,
    peer_uid: u32,
    binding: SurfaceBinding,
    service: Option<std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>>,
    gate: Option<Arc<OutputGate>>,
    writer: &mut dyn Write,
) -> Result<()> {
    serve_with_service_to_until(
        stream, peer_uid, binding, service, gate, writer, None, false,
    )
}
#[allow(clippy::too_many_arguments)]
fn serve_with_service_to_until(
    stream: &mut UnixStream,
    peer_uid: u32,
    binding: SurfaceBinding,
    service: Option<Arc<std::sync::Mutex<crate::RuntimeService>>>,
    gate: Option<Arc<OutputGate>>,
    writer: &mut dyn Write,
    lifetime_deadline: Option<Instant>,
    native_mcp_only: bool,
) -> Result<()> {
    // Authenticate kernel-supplied credentials, not a claimed hello identity.
    #[cfg(target_os = "linux")]
    let uid = peer_uid_linux(stream)?;
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let uid = {
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: valid socket fd and writable uid/gid storage.
        if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
            return Err("peer credential lookup failed".into());
        }
        uid
    };
    if uid != peer_uid {
        return Err("unauthenticated peer UID".into());
    }
    let mut session = if let Some(service) = service {
        SurfaceSession::with_service(binding, service)?
    } else {
        SurfaceSession::new(binding)
    };
    session.native_mcp_only = native_mcp_only;
    if let Some(gate) = &gate {
        session = session.with_output_gate(gate.clone());
    }
    serve_attached_session(
        stream,
        &mut session,
        gate.as_deref().map(Publication::Managed),
        writer,
        lifetime_deadline,
        &mut |_, _| {},
    )
}

fn serve_attached_session(
    stream: &mut UnixStream,
    session: &mut SurfaceSession,
    wire: Option<Publication<'_>>,
    writer: &mut dyn Write,
    lifetime_deadline: Option<Instant>,
    on_frame: &mut dyn FnMut(&SurfaceSession, u64),
) -> Result<()> {
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    let clock = Instant::now();
    if lifetime_deadline.is_some() {
        session.buffer_read_diagnostics();
    }
    let phase = session.phase_sink();
    mark(&phase, Phase::SessionStart);
    // The outbound owner also tears down durable session authority on unwind.
    // Keep listener unwind behavior unchanged.
    let mut disconnect = SessionDisconnect {
        session,
        armed: lifetime_deadline.is_some(),
    };
    let result = match lifetime_deadline {
        Some(deadline) => serve_session_until(
            stream,
            disconnect.session,
            clock,
            wire,
            Some(deadline),
            on_frame,
        ),
        None => serve_session(stream, disconnect.session, clock, wire),
    };
    let terminal = matches!(result, Ok(ServeEnd::Closed));
    mark(
        &phase,
        match &result {
            Err(_) => Phase::ReturnError,
            Ok(ServeEnd::Closed) => Phase::ReturnClosed,
            Ok(ServeEnd::Eof) => Phase::ReturnEof,
        },
    );
    let snapshot = phase.as_ref().map(|s| s.snapshot());
    disconnect.session.disconnect();
    disconnect.armed = false;
    crate::phase_evidence::report(result.map(|_| ()), snapshot, terminal, writer)
}
struct SessionDisconnect<'a> {
    session: &'a mut SurfaceSession,
    armed: bool,
}
impl Drop for SessionDisconnect<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.session.disconnect();
        }
    }
}
/// Kernel-supplied peer UID of a connected Unix stream (never a claimed identity).
pub(crate) fn peer_uid(stream: &UnixStream) -> Result<u32> {
    #[cfg(target_os = "linux")]
    {
        peer_uid_linux(stream)
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: valid socket fd and writable uid/gid storage.
        if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
            return Err("peer credential lookup failed".into());
        }
        Ok(uid)
    }
}
#[cfg(target_os = "linux")]
fn peer_uid_linux(stream: &UnixStream) -> Result<u32> {
    let mut cred = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the kernel writes at most len bytes to aligned credential storage.
    let status = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            cred.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if status != 0 || len as usize != std::mem::size_of::<libc::ucred>() {
        return Err("peer credential lookup failed".into());
    }
    // SAFETY: successful getsockopt returned the complete credential object.
    Ok(unsafe { cred.assume_init() }.uid)
}
enum ServeEnd {
    Eof,
    Closed,
}
#[cfg(all(test, feature = "native-engine"))]
pub(crate) fn serve_prepared_test_session(
    stream: &mut UnixStream,
    session: &mut SurfaceSession,
) -> Result<()> {
    serve_session(stream, session, Instant::now(), None).map(|_| ())
}

/// Clock for the pump's absolute deadlines. A test can hold it still on its own
/// thread and move it explicitly, so runner speed cannot expire a session.
fn deadline_now() -> Instant {
    #[cfg(test)]
    if let Some(now) = TEST_NOW.get() {
        return now;
    }
    Instant::now()
}
#[cfg(test)]
thread_local! {
    static TEST_NOW: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

fn serve_session(
    stream: &mut UnixStream,
    session: &mut SurfaceSession,
    clock: Instant,
    publication: Option<Publication<'_>>,
) -> Result<ServeEnd> {
    serve_session_until(stream, session, clock, publication, None, &mut |_, _| {})
}
fn serve_session_until(
    stream: &mut UnixStream,
    session: &mut SurfaceSession,
    clock: Instant,
    publication: Option<Publication<'_>>,
    lifetime_deadline: Option<Instant>,
    on_frame: &mut dyn FnMut(&SurfaceSession, u64),
) -> Result<ServeEnd> {
    let phase = session.phase_sink();
    loop {
        // One absolute deadline for the entire frame, not a renewed timeout for
        // each fragmented byte (a slow sender cannot hold this channel forever).
        let mut deadline = deadline_now() + Duration::from_secs(3);
        if let Some(lifetime) = lifetime_deadline {
            deadline = deadline.min(lifetime);
            if deadline_now() >= deadline {
                return Err("adapter session lifetime expired".into());
            }
        }
        let mut header = [0; 4];
        mark(&phase, Phase::HeaderEnter);
        let complete = crate::phase_evidence::returned(
            &phase,
            Phase::HeaderReturn,
            read_exact_until(
                stream,
                &mut header,
                deadline,
                true,
                session,
                clock,
                publication,
                lifetime_deadline.map(|_| deadline),
            ),
        )?;
        if !complete {
            session.disconnect();
            return Ok(ServeEnd::Eof);
        }
        let n = u32::from_be_bytes(header) as usize;
        if n == 0 || n > SURFACE_MAX_FRAME {
            session.disconnect();
            return Err("invalid surface frame length".into());
        }
        let mut raw = vec![0; n];
        mark(&phase, Phase::BodyEnter);
        crate::phase_evidence::returned(
            &phase,
            Phase::BodyReturn,
            read_exact_until(
                stream,
                &mut raw,
                deadline,
                false,
                session,
                clock,
                publication,
                lifetime_deadline.map(|_| deadline),
            ),
        )?;
        mark(&phase, Phase::ClockEnter);
        let mut now = crate::phase_evidence::returned(
            &phase,
            Phase::ClockReturn,
            session.transport_now(clock),
        )?;
        loop {
            if deadline_now() >= deadline {
                return Err("surface backpressure deadline".into());
            }
            mark(&phase, Phase::SendEnter);
            let status = session.send(&raw, now);
            #[cfg(all(test, feature = "native-engine"))]
            if let Some(counter) = &session.test_socket_sends {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            mark(&phase, Phase::SendReturn);
            match status {
                0 => break,
                1 if deadline_now() < deadline => {
                    // At most ONE bounded frame is retained. No clock/sequence
                    // admission occurred: retry unchanged bytes under a fresh
                    // runtime clock and the original whole-frame deadline.
                    flush_until(
                        stream,
                        session,
                        publication,
                        lifetime_deadline.map(|_| deadline),
                    )?;
                    std::thread::sleep(Duration::from_millis(1));
                    now = session.transport_now(clock)?;
                    session.tick(now);
                    // A full inbox drains only when a step runs.
                    if session.has_staged_inbox() {
                        session.pump_dispatch(now)?;
                    }
                }
                1 => return Err("surface backpressure deadline".into()),
                _ => return Err("fatal surface message".into()),
            }
        }
        ensure_outbound_deadline(lifetime_deadline.map(|_| deadline))?;
        mark(&phase, Phase::PumpEnter);
        crate::phase_evidence::returned(&phase, Phase::PumpReturn, session.pump_dispatch(now))?;
        flush_until(
            stream,
            session,
            publication,
            lifetime_deadline.map(|_| deadline),
        )?;
        if session.is_closed() {
            return Ok(ServeEnd::Closed);
        }
        on_frame(session, now);
    }
}
fn ensure_outbound_deadline(deadline: Option<Instant>) -> Result<()> {
    if deadline.is_some_and(|deadline| deadline_now() >= deadline) {
        return Err("adapter session deadline expired".into());
    }
    Ok(())
}
fn flush_until(
    stream: &mut UnixStream,
    session: &mut SurfaceSession,
    publication: Option<Publication<'_>>,
    deadline: Option<Instant>,
) -> Result<()> {
    let phase = session.phase_sink();
    loop {
        ensure_outbound_deadline(deadline)?;
        if let Some(publication) = publication {
            publication.check_native_live()?;
        }
        let Some(response) = session.pop_queued_frame() else {
            return Ok(());
        };
        mark(&phase, Phase::WireEnter);
        let written = match (publication, deadline) {
            (Some(Publication::Managed(gate)), None) => {
                write_dequeued_frame(stream, session, Some(gate), &response.bytes)
            }
            (None, None) => write_dequeued_frame(stream, session, None, &response.bytes),
            _ => write_dequeued_frame_before(
                stream,
                session,
                publication,
                &response.bytes,
                deadline,
                response.native_grant.as_ref(),
            ),
        };
        if let Err(error) = crate::phase_evidence::returned(&phase, Phase::WireReturn, written) {
            session.disconnect();
            return Err(error);
        }
    }
}

pub(crate) fn write_dequeued_frame(
    stream: &mut UnixStream,
    session: &SurfaceSession,
    gate: Option<&OutputGate>,
    response: &[u8],
) -> Result<()> {
    write_dequeued_frame_before(
        stream,
        session,
        gate.map(Publication::Managed),
        response,
        None,
        None,
    )
}

/// Publish complete frames under the selected authority. A refused send ends
/// the socket session while leaving previously prepared dispatches durable.
fn write_dequeued_frame_before(
    stream: &mut UnixStream,
    session: &SurfaceSession,
    publication: Option<Publication<'_>>,
    response: &[u8],
    deadline: Option<Instant>,
    native_grant: Option<&crate::surface::NativeFrameGrant>,
) -> Result<()> {
    let scope = session.outbound_task_scope()?;
    // Only act frames are outbound capability calls; replies and handshake
    // frames consume no program entitlement. Retained sends are attempts too.
    let action = crate::profile_codec::decode("surface-message", response)
        .ok()
        .is_some_and(|value| match value {
            coglet_types::Value::Map(fields) => fields.iter().any(|(k, v)| {
                k == &coglet_types::Value::Text("type".into())
                    && v == &coglet_types::Value::Text("act".into())
            }),
            _ => false,
        });
    let scope = scope.filter(|_| action);
    if let Some(scope) = &scope {
        scope
            .admit_outbound("adapter.act", 0)
            .map_err(|e| format!("task scope: {e:?}"))?;
    }
    let deadline = scope
        .as_ref()
        .map(|s| s.envelope().budget.deadline)
        .map_or(deadline, |cutoff| {
            Some(deadline.map_or(cutoff, |d| d.min(cutoff)))
        });
    let check_scope = || {
        scope.as_ref().map_or(Ok(()), |s| {
            s.check_active().map_err(|e| format!("task scope: {e:?}"))
        })
    };
    let mut frame = Vec::with_capacity(4 + response.len());
    frame.extend_from_slice(&(response.len() as u32).to_be_bytes());
    frame.extend_from_slice(response);
    #[cfg(feature = "device")]
    if session.publish_receiver_action(response, &mut |action_cutoff, check| {
        let deadline = Some(deadline.map_or(action_cutoff, |cutoff| cutoff.min(action_cutoff)));
        ensure_outbound_deadline(deadline)?;
        let checked = || {
            check()?;
            check_scope()
        };
        match publication {
            Some(publication) => {
                publication.send_incoming_action(stream, &frame, deadline, &checked)
            }
            None => crate::native_mcp::send_nonblocking_checked(stream, &frame, || {
                checked()?;
                ensure_outbound_deadline(deadline)
            }),
        }
    })? {
        return Ok(());
    }
    let write = |stream: &mut UnixStream, guest_read, held: Option<&crate::RuntimeService>| {
        // Recheck after guest-read validation/service custody: service work may
        // have consumed the outbound budget. The gate checks again while
        // holding publication custody, immediately before the physical send.
        ensure_outbound_deadline(deadline)?;
        match (publication, native_grant) {
            (Some(Publication::Native(authority)), Some(grant)) => {
                // Stabilize the current epoch through the bounded send. Guest
                // reads already hold the coordinator; reuse that custody.
                // The order is always coordinator -> native publication.
                let acquired;
                let service = if let Some(service) = held {
                    service
                } else {
                    acquired = session.lock_native_service()?;
                    &acquired
                };
                let grant_deadline = session.native_frame_deadline(service, grant)?;
                authority.send_with_grant_checked(
                    stream,
                    &frame,
                    deadline,
                    Some(grant_deadline),
                    &check_scope,
                )
            }
            (Some(publication), _) if scope.is_some() => {
                publication.send_checked(stream, &frame, deadline, &check_scope)
            }
            (Some(publication), _) => publication.send(stream, &frame, deadline),
            (None, _) if scope.is_some() => {
                crate::native_mcp::send_nonblocking_checked(stream, &frame, || {
                    check_scope()?;
                    ensure_outbound_deadline(deadline)
                })
            }
            (None, _) if guest_read => send_nonblocking_before(stream, &frame, None),
            (None, _) => stream.write_all(&frame).map_err(|e| e.to_string()),
        }
    };
    #[cfg(feature = "native-engine")]
    {
        session
            .with_guest_read_publication(response, true, |guest_read, service| {
                write(stream, guest_read, service)
            })?
            .unwrap_or(Ok(()))
    }
    #[cfg(not(feature = "native-engine"))]
    {
        write(stream, false, None)
    }
}

#[allow(clippy::too_many_arguments)]
fn read_exact_until(
    stream: &mut UnixStream,
    mut out: &mut [u8],
    deadline: Instant,
    clean_eof: bool,
    session: &mut SurfaceSession,
    clock: Instant,
    publication: Option<Publication<'_>>,
    outbound_deadline: Option<Instant>,
) -> Result<bool> {
    let phase = session.phase_sink();
    let mut first = true;
    while !out.is_empty() {
        ensure_outbound_deadline(outbound_deadline)?;
        if let Some(publication) = publication {
            publication.check_native_live()?;
        }
        mark(&phase, Phase::ClockEnter);
        let now = crate::phase_evidence::returned(
            &phase,
            Phase::ClockReturn,
            session.transport_now(clock),
        )?;
        ensure_outbound_deadline(outbound_deadline)?;
        mark(&phase, Phase::TickEnter);
        session.tick(now);
        mark(&phase, Phase::TickReturn);
        ensure_outbound_deadline(outbound_deadline)?;
        mark(&phase, Phase::PumpEnter);
        crate::phase_evidence::returned(&phase, Phase::PumpReturn, session.pump_dispatch(now))?;
        if session.is_closed() {
            return Err("surface inactivity timeout".into());
        }
        flush_until(stream, session, publication, outbound_deadline)?;
        let remaining = deadline
            .checked_duration_since(deadline_now())
            .ok_or("frame timeout")?;
        if remaining.is_zero() {
            return Err("frame timeout".into());
        }
        stream
            .set_read_timeout(Some(remaining.min(Duration::from_millis(50))))
            .map_err(|e| e.to_string())?;
        mark(&phase, Phase::ReadEnter);
        let received = stream.read(out);
        mark(&phase, Phase::ReadReturn);
        match received {
            Ok(0) if clean_eof && first => return Ok(false),
            Ok(0) => return Err("EOF mid-frame".into()),
            Ok(n) => {
                first = false;
                out = &mut out[n..];
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod task_scope_tests {
    use super::*;
    use crate::task_scope::{TaskBudget, TaskScopeRouter};
    use coglet_llm::{Admission, Completion, Gateway, Route};
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn task_scope_tree_cap_actual_writers() {
        let mut router = TaskScopeRouter::<()>::new(10).unwrap();
        let (_, root) = router
            .root(
                "root".into(),
                ["adapter.act".into(), "llm.complete".into()].into(),
                TaskBudget {
                    max_calls: 5,
                    max_tokens: 100,
                    deadline: Instant::now() + Duration::from_secs(60),
                },
                1,
            )
            .unwrap();
        let mut leaf = root.clone();
        for depth in 0..3 {
            leaf = leaf
                .child(
                    format!("child{depth}"),
                    leaf.envelope().scopes.clone(),
                    leaf.envelope().budget.clone(),
                )
                .unwrap();
        }
        let f = outbound_tests::Fixture::with_mcp(false);
        f.service
            .lock()
            .unwrap()
            .attach_task_scope(leaf.clone())
            .unwrap();
        f.gate.enable().unwrap();
        let session = SurfaceSession::with_service(
            SurfaceBinding::new(outbound_tests::S.into(), vec![outbound_tests::C.into()]).unwrap(),
            f.service.clone(),
        )
        .unwrap();
        let mut gateway = Gateway::open(
            ":memory:",
            BTreeMap::from([(
                "subscription".into(),
                Route {
                    provider: "offline".into(),
                    ceiling: 1,
                },
            )]),
        )
        .unwrap();
        let mut llm_leaf = root.clone();
        for depth in 0..3 {
            llm_leaf = llm_leaf
                .child(
                    format!("llm{depth}"),
                    llm_leaf.envelope().scopes.clone(),
                    llm_leaf.envelope().budget.clone(),
                )
                .unwrap();
        }
        gateway
            .attach_task_scope(outbound_tests::C, llm_leaf, 10)
            .unwrap();
        gateway.set_budget(outbound_tests::C, 100).unwrap();
        let (mut writer, mut peer) = UnixStream::pair().unwrap();
        let mut llm_calls = 0;
        for i in 0..4 {
            gateway.enqueue_at(Admission { coglet: outbound_tests::C, llm_complete_granted: true, llm_chat_granted: false }, &json!({"id":format!("{i:032x}"),"correlation_id":"c".repeat(32),"capability":"llm.complete","model":"subscription","input":{"prompt":"offline"}}), 0).unwrap();
            let sent = gateway.dispatch_next(|call| {
                llm_calls += 1;
                Ok(Completion { cost: 0, reply: json!({"request_id":call.request["id"],"status":"succeeded","output":{}}) })
            });
            assert_eq!(sent.is_ok(), i < 3);
            let act = crate::cbor(&json!({"type":"act","body":{"grant_epoch":1,"action":{"coglet":outbound_tests::C,"id":format!("{:032x}",i+10),"capability":"expression.set","args":{},"deadline":5000,"correlation_id":"c".repeat(32)}}})).unwrap();
            let sent = write_dequeued_frame(&mut writer, &session, Some(&f.gate), &act);
            assert_eq!(sent.is_ok(), i < 2, "{sent:?}");
            if i < 2 {
                let mut bytes = vec![0; act.len() + 4];
                peer.read_exact(&mut bytes).unwrap();
                assert_eq!(&bytes[4..], &act);
            }
        }
        assert_eq!(llm_calls, 3);
        assert_eq!(root.usage().unwrap().calls, 5);
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            peer.read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
