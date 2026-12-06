//! Owned finite browser-work channel. This is a transport/session owner, NOT an
//! intent executor. The host still owns the Store writer, independent consent,
//! typed enrolled S4a actuator and original provider/SDK lifecycle.
use super::*;
use sha2::{Digest, Sha256};
use std::task::Poll;
#[cfg(test)]
#[path = "browser_socket_tests.rs"]
mod tests;

/// One original, externally authenticated browser-adapter connection. No worker,
/// reconnect, background flush, borrowed session clone or raw socket getter.
///
/// The supervisor MUST finish native peer signing/enrollment and bearer policy
/// before transferring the stream. Kernel UID checking is defense in depth, NOT
/// native enrollment. A local socket-pair test supplies no such deployment proof.
/// The host must not hold the runtime mutex while receiving or dropping this
/// owner: ordinary SurfaceSession admission/disconnection takes that mutex.
#[must_use]
pub struct BrowserWorkAdapterSession {
    stream: UnixStream,
    session: SurfaceSession,
    clock: Instant,
    until: Instant,
    header: [u8; 4],
    header_read: usize,
    body: Vec<u8>,
    body_read: usize,
    frame_until: Option<Instant>,
    control: Option<(Vec<u8>, usize, Instant)>,
    closed: bool,
    gate: Option<Arc<OutputGate>>,
    inflight: Option<(String, String, usize)>,
    poisoned: bool,
}

/// A borrow of ONLY the original channel's nonblocking writer. Its use belongs
/// inside work_browser_poll_dispatch's current Store/runtime/session boundary.
/// A successful write is transport progress, never receiver admission or effect.
/// No bytes are retained, and dropping this borrow starts no autonomous work.
pub struct BrowserWorkSocketWriter<'a> {
    stream: &'a mut UnixStream,
    gate: Option<&'a OutputGate>,
    until: Instant,
    inflight: &'a mut Option<(String, String, usize)>,
    poisoned: &'a mut bool,
    identity: (String, String, String, usize),
    expected: [u8; 32],
    remaining: usize,
    used: bool,
}
impl<'a> BrowserWorkSocketWriter<'a> {
    #[cfg(test)]
    pub(crate) fn for_dispatch_test(
        stream: &'a mut UnixStream,
        gate: &'a OutputGate,
        inflight: &'a mut Option<(String, String, usize)>,
        poisoned: &'a mut bool,
        attempt: &crate::browser_work::BrowserDispatchAttempt,
    ) -> Self {
        let bytes = &attempt.bytes[attempt.written..];
        Self {
            stream,
            gate: Some(gate),
            until: Instant::now() + Duration::from_secs(30),
            inflight,
            poisoned,
            identity: (
                attempt.request.clone(),
                attempt.action.clone(),
                attempt.instance.clone(),
                attempt.written,
            ),
            expected: Sha256::digest(bytes).into(),
            remaining: bytes.len(),
            used: false,
        }
    }
    #[cfg(test)]
    pub(crate) fn without_gate_for_test(mut self) -> Self {
        self.gate = None;
        self
    }
    /// The Store-created guard must be forwarded unchanged. It performs only
    /// fresh clock/bound checks and must not block, acquire application locks or
    /// re-enter SQL. It runs after physical gate acquisition, on EVERY poll.
    pub fn poll_write(
        &mut self,
        permit: &crate::browser_work::BrowserDispatchWritePermit<'_>,
        bytes: &[u8],
        store_recheck: &mut dyn FnMut() -> std::io::Result<()>,
    ) -> Poll<std::io::Result<usize>> {
        self.poll_write_inner(Some(permit), bytes, store_recheck)
    }
    #[cfg(test)]
    fn poll_write_transport_fixture(&mut self, bytes: &[u8]) -> Poll<std::io::Result<usize>> {
        self.poll_write_inner(None, bytes, &mut || Ok(()))
    }
    fn poll_write_inner(
        &mut self,
        permit: Option<&crate::browser_work::BrowserDispatchWritePermit<'_>>,
        bytes: &[u8],
        store_recheck: &mut dyn FnMut() -> std::io::Result<()>,
    ) -> Poll<std::io::Result<usize>> {
        if self.used
            || Instant::now() >= self.until
            || permit.is_some_and(|p| {
                p.request != self.identity.0
                    || p.action != self.identity.1
                    || p.instance != self.identity.2
                    || p.written != self.identity.3
                    || p.check_bytes(bytes).is_err()
            })
            || bytes.len() != self.remaining
            || <[u8; 32]>::from(Sha256::digest(bytes)) != self.expected
        {
            *self.poisoned = true;
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "original browser write fenced",
            )));
        }
        self.used = true;
        let result = match self.gate {
            Some(gate) => gate.poll_browser_dispatch_write(
                self.stream,
                bytes,
                self.until,
                permit,
                store_recheck,
            ),
            None if Instant::now() >= self.until => Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "browser channel expired",
            ))),
            None if permit.is_some_and(|p| p.check_current().is_err()) => {
                Poll::Ready(Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "original browser authority fenced",
                )))
            }
            None => match store_recheck().and_then(|()| self.stream.write(bytes)) {
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    Poll::Pending
                }
                result => Poll::Ready(result),
            },
        };
        match &result {
            Poll::Ready(Ok(n)) if *n > 0 && *n <= self.remaining => {
                if *n == self.remaining {
                    *self.inflight = None;
                } else if let Some((_, _, cursor)) = self.inflight {
                    *cursor += n;
                }
            }
            Poll::Pending => (),
            _ => {
                *self.poisoned = true;
                let _ = self.stream.shutdown(std::net::Shutdown::Both);
            }
        }
        result
    }
}

impl BrowserWorkAdapterSession {
    pub(crate) fn from_authenticated_stream(
        stream: UnixStream,
        binding: SurfaceBinding,
        service: Arc<std::sync::Mutex<crate::RuntimeService>>,
        expected_uid: u32,
        gate: Option<Arc<OutputGate>>,
        lifetime: Duration,
    ) -> Result<Self> {
        if lifetime.is_zero() || lifetime > Duration::from_secs(86_400) {
            return Err("invalid_argument: browser channel lifetime".into());
        }
        if peer_uid(&stream)? != expected_uid {
            return Err("unauthenticated peer UID".into());
        }
        let clock = Instant::now();
        let until = clock
            .checked_add(lifetime)
            .ok_or("browser lifetime overflow")?;
        stream.set_nonblocking(true).map_err(|e| e.to_string())?;
        let mut session = SurfaceSession::with_service(binding, service)?;
        if let Some(gate) = &gate {
            session = session.with_output_gate(gate.clone());
        }
        // This owner never invokes the generic dispatch pump: browser actions
        // MUST go through the existing opaque BrowserDispatchAttempt/Store poll.
        session.buffer_read_diagnostics();
        Ok(Self {
            stream,
            session,
            clock,
            until,
            header: [0; 4],
            header_read: 0,
            body: Vec::new(),
            body_read: 0,
            frame_until: None,
            control: None,
            closed: false,
            gate,
            inflight: None,
            poisoned: false,
        })
    }

    /// Actual negotiated receiver, borrowed from its sole transport owner.
    /// No reconstructed session/hello/grants or independent copy is returned.
    pub fn session(&self) -> &SurfaceSession {
        &self.session
    }

    /// Control backpressure only, not execution authority. While an original
    /// action frame is in flight, queued control waits until that SAME frame
    /// finishes; no control bytes may interleave it.
    pub fn has_pending_control(&self) -> bool {
        self.control.is_some() || (self.inflight.is_none() && self.session.has_queued_output())
    }

    /// Split borrows for one Store-guarded dispatch poll. Pending control frames
    /// must be drained first so a control header cannot interleave an action.
    /// The caller must retain the SAME opaque dispatch attempt across Pending.
    /// Inbound Stop/revoke frames remain receivable during a partial write;
    /// control output cannot interleave the original action's frame.
    pub fn dispatch_parts(
        &mut self,
        attempt: &crate::browser_work::BrowserDispatchAttempt,
    ) -> Result<(&SurfaceSession, BrowserWorkSocketWriter<'_>)> {
        self.check_live()?;
        if self.has_pending_control() {
            return Err("unavailable: browser control output pending".into());
        }
        if attempt.finished() || attempt.surface != self.session.surface() {
            return Err(
                "permission_denied: browser attempt retired or wrong original adapter".into(),
            );
        }
        let identity = (
            attempt.request.clone(),
            attempt.action.clone(),
            attempt.written,
        );
        match &self.inflight {
            Some(original) if original != &identity => {
                return Err("permission_denied: original browser cursor mismatch".into());
            }
            None if attempt.written != 0 => {
                return Err("permission_denied: browser cursor belongs to another channel".into());
            }
            None => self.inflight = Some(identity),
            _ => (),
        }
        let bytes = &attempt.bytes[attempt.written..];
        Ok((
            &self.session,
            BrowserWorkSocketWriter {
                stream: &mut self.stream,
                gate: self.gate.as_deref(),
                until: self.until,
                inflight: &mut self.inflight,
                poisoned: &mut self.poisoned,
                identity: (
                    attempt.request.clone(),
                    attempt.action.clone(),
                    attempt.instance.clone(),
                    attempt.written,
                ),
                expected: Sha256::digest(bytes).into(),
                remaining: bytes.len(),
                used: false,
            },
        ))
    }

    fn check_live(&self) -> Result<()> {
        if self.closed || self.poisoned || self.session.is_closed() || Instant::now() >= self.until
        {
            return Err("unavailable: browser channel retired".into());
        }
        self.session.check_transport_authority()
    }
    fn retire(&mut self) {
        if !self.closed {
            self.closed = true;
            // Fence durable publication BEFORE closing the original transport.
            self.session.disconnect();
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
        }
    }

    /// On cancellation/uncertainty retire the ORIGINAL connection; never finish
    /// a partial action frame or substitute a fresh connection/attempt.
    pub fn close(&mut self) {
        self.retire();
    }

    /// Admit at most one complete original frame. Each call does bounded
    /// nonblocking I/O, with one absolute 3s budget across all fragments/retries.
    /// Pending neither advances source sequence nor acknowledges a delivery.
    /// Backpressure retries the unchanged frame under a fresh supervised clock.
    pub fn poll_receive(&mut self) -> Result<Poll<()>> {
        let result = self.receive_one();
        if result.is_err() {
            self.retire();
        }
        result
    }
    fn receive_one(&mut self) -> Result<Poll<()>> {
        self.check_live()?;
        let now = self.session.transport_now(self.clock)?;
        self.session.tick(now);
        self.check_live()?;
        if self.frame_until.is_some_and(|d| Instant::now() >= d) {
            return Err("browser frame timeout".into());
        }
        if self.header_read < 4 {
            match self.stream.read(&mut self.header[self.header_read..]) {
                Ok(0) => return Err("browser channel EOF".into()),
                Ok(n) => {
                    if self.frame_until.is_none() {
                        self.frame_until =
                            Some((Instant::now() + Duration::from_secs(3)).min(self.until));
                    }
                    self.header_read += n;
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    return Ok(Poll::Pending);
                }
                Err(e) => return Err(e.to_string()),
            }
            if self.header_read < 4 {
                return Ok(Poll::Pending);
            }
            let n = u32::from_be_bytes(self.header) as usize;
            if n == 0 || n > SURFACE_MAX_FRAME {
                return Err("invalid browser frame length".into());
            }
            self.body.resize(n, 0);
        }
        if self.body_read < self.body.len() {
            match self.stream.read(&mut self.body[self.body_read..]) {
                Ok(0) => return Err("browser EOF mid-frame".into()),
                Ok(n) => self.body_read += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    return Ok(Poll::Pending);
                }
                Err(e) => return Err(e.to_string()),
            }
            if self.body_read < self.body.len() {
                return Ok(Poll::Pending);
            }
        }
        // Fresh after read, not the earlier pre-I/O clock sample.
        let now = self.session.transport_now(self.clock)?;
        if self.frame_until.is_none_or(|d| Instant::now() >= d) {
            return Err("browser frame timeout".into());
        }
        match self.session.send(&self.body, now) {
            0 => {
                self.header_read = 0;
                self.body_read = 0;
                self.body.clear();
                self.frame_until = None;
                Ok(Poll::Ready(()))
            }
            1 => Ok(Poll::Pending),
            _ => Err("fatal browser surface message".into()),
        }
    }

    /// Publish ONLY nonprivate negotiation/health/error replies, never dispatch
    /// or read payloads. The cursor survives Pending; no background writer exists.
    pub fn poll_control(&mut self) -> Result<Poll<()>> {
        let result = self.control_one();
        if result.is_err() {
            self.retire();
        }
        result
    }
    fn control_one(&mut self) -> Result<Poll<()>> {
        self.check_live()?;
        if self.inflight.is_some() {
            return Ok(Poll::Pending);
        }
        if self.control.is_none() {
            let Some(frame) = self.session.pop_queued_frame() else {
                return Ok(Poll::Ready(()));
            };
            let message: serde_json::Value = coglet_types::decode_profile(&frame.bytes)?
                .deserialized()
                .map_err(|e| format!("invalid browser control: {e}"))?;
            if !matches!(
                message["type"].as_str(),
                Some("hello_reply" | "health" | "error")
            ) {
                return Err("permission_denied: browser payload outside guarded dispatch".into());
            }
            let mut bytes = Vec::with_capacity(frame.bytes.len() + 4);
            bytes.extend_from_slice(&(frame.bytes.len() as u32).to_be_bytes());
            bytes.extend_from_slice(&frame.bytes);
            self.control = Some((
                bytes,
                0,
                (Instant::now() + Duration::from_secs(3)).min(self.until),
            ));
        }
        let (bytes, cursor, deadline) = self.control.as_mut().unwrap();
        if Instant::now() >= *deadline {
            return Err("browser control timeout".into());
        }
        // Only bounded public control bytes; private action writes use Store's
        // per-poll guards, not this metadata path. No write_all/queued flush.
        let result = match &self.gate {
            Some(gate) => gate.poll_browser_write(&mut self.stream, &bytes[*cursor..], *deadline),
            None => match self.stream.write(&bytes[*cursor..]) {
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    Poll::Pending
                }
                result => Poll::Ready(result),
            },
        };
        match result {
            Poll::Ready(Ok(0)) => Err("browser control write zero".into()),
            Poll::Ready(Ok(n)) => {
                *cursor += n;
                if *cursor == bytes.len() {
                    self.control = None;
                    Ok(Poll::Ready(()))
                } else {
                    Ok(Poll::Pending)
                }
            }
            Poll::Pending => Ok(Poll::Pending),
            Poll::Ready(Err(e)) => Err(e.to_string()),
        }
    }
}
impl Drop for BrowserWorkAdapterSession {
    fn drop(&mut self) {
        self.retire();
    }
}
