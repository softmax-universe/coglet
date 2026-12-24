//! Bounded host-side `CONNECT` relay in front of [`EgressGuard`].
//!
//! This is the data-path half of the hosted-worker egress design: a worker that
//! is launched with no NIC and no credentials gets exactly one channel (a Unix
//! socket or loopback TCP stream owned by the host), and [`serve_connection`]
//! turns each request on it into either a refusal or a byte tunnel to an
//! operator-allowlisted destination.
//!
//! What this module is: a library function the *caller* drives, one call per
//! accepted channel. It opens no listener, spawns no service and owns no
//! concurrency limit; the executor decides how many calls run at once.
//!
//! What it is not: it cannot observe or remove a guest NIC, and nothing here
//! proves a worker is isolated (see [`crate::egress`]). A tunnel is opaque, so
//! this relay neither injects nor strips credentials inside the tunnelled
//! stream; it forwards no request headers at all, so a `Proxy-Authorization`
//! or cookie the worker sends never leaves the host.
//!
//! Required invariants:
//! - Only `CONNECT host:port HTTP/1.0|1.1` is accepted. Every other request,
//!   malformed or oversized head, or slow head is refused, and the refusal is
//!   recorded through the guard's [`AuditSink`] before the reply is written.
//! - A destination is dialled only through [`EgressGuard::connect`], so the
//!   allowlist, non-public-address refusal and audit-before-dial rules apply
//!   unchanged. An audit failure is a `503`, never a tunnel.
//! - Refusal replies carry a status line only, never the internal detail.
//! - Every tunnel is bounded: request-head size and time, idle time, total
//!   duration and bytes per direction. The first limit hit closes both sides
//!   and is reported in [`TunnelReport::end`].
//!
//! ```
//! use coglet_worker_control::egress::{EgressGuard, EgressPolicy, MemoryAudit, TcpConnector};
//! use coglet_worker_control::egress_proxy::{ProxyLimits, ProxyOutcome, serve_connection};
//! use std::io::{Read, Write};
//! use std::os::unix::net::UnixStream;
//! use std::time::Duration;
//!
//! // Empty policy: everything is denied, and the denial is audited.
//! let guard = EgressGuard::new(
//!     EgressPolicy::new(),
//!     MemoryAudit::default(),
//!     TcpConnector::new(Duration::from_secs(1)),
//! );
//! let (host_end, mut worker_end) = UnixStream::pair().unwrap();
//! worker_end
//!     .write_all(b"CONNECT example.com:443 HTTP/1.1\r\n\r\n")
//!     .unwrap();
//! let outcome = serve_connection(&guard, "worker-1", host_end, &ProxyLimits::default());
//! assert!(matches!(outcome, ProxyOutcome::Refused { status: 403, .. }));
//! let mut reply = String::new();
//! worker_end.read_to_string(&mut reply).unwrap();
//! assert!(reply.starts_with("HTTP/1.1 403 "));
//! assert_eq!(guard.sink().records().len(), 1);
//! ```
use crate::egress::{AuditSink, Connector, EgressGuard, RejectKind, Rejection, normalize_host};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv6Addr, Shutdown, TcpStream};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::net::UnixStream;

const CHUNK: usize = 16 * 1024;

/// A bidirectional byte stream the relay can split across two threads and
/// bound with timeouts.
pub trait Channel: Read + Write + Send + Sized {
    /// Another handle to the same stream.
    fn duplicate(&self) -> io::Result<Self>;
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
    fn shutdown(&self, how: Shutdown) -> io::Result<()>;
}

macro_rules! channel {
    ($ty:ty) => {
        impl Channel for $ty {
            fn duplicate(&self) -> io::Result<Self> {
                self.try_clone()
            }
            fn set_read_timeout(&self, t: Option<Duration>) -> io::Result<()> {
                <$ty>::set_read_timeout(self, t)
            }
            fn set_write_timeout(&self, t: Option<Duration>) -> io::Result<()> {
                <$ty>::set_write_timeout(self, t)
            }
            fn shutdown(&self, how: Shutdown) -> io::Result<()> {
                <$ty>::shutdown(self, how)
            }
        }
    };
}
channel!(TcpStream);
#[cfg(unix)]
channel!(UnixStream);

/// Resource bounds for one connection. All must be non-zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyLimits {
    /// Largest request head (request line plus headers) accepted.
    pub max_request_bytes: usize,
    /// Time allowed to receive the whole request head.
    pub request_timeout: Duration,
    /// Time with no byte moving in either direction before the tunnel closes.
    pub idle_timeout: Duration,
    /// Absolute tunnel lifetime.
    pub max_duration: Duration,
    /// Bytes relayed in each direction before the tunnel closes.
    pub max_bytes_per_direction: u64,
}

impl Default for ProxyLimits {
    fn default() -> Self {
        Self {
            max_request_bytes: 8 * 1024,
            request_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(60),
            max_duration: Duration::from_secs(3600),
            max_bytes_per_direction: 1 << 30,
        }
    }
}

impl ProxyLimits {
    fn valid(&self) -> bool {
        self.max_request_bytes > 0
            && !self.request_timeout.is_zero()
            && !self.idle_timeout.is_zero()
            && !self.max_duration.is_zero()
            && self.max_bytes_per_direction > 0
    }
}

/// Why a tunnel stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TunnelEnd {
    /// Both peers finished (or one closed and the other drained).
    Closed,
    /// A direction reached `max_bytes_per_direction`; surplus bytes were dropped.
    ByteCap,
    Idle,
    Deadline,
    /// A read or write failed.
    Io,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TunnelReport {
    /// Bytes relayed worker -> destination.
    pub to_destination: u64,
    /// Bytes relayed destination -> worker.
    pub to_worker: u64,
    pub end: TunnelEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyOutcome {
    /// The request was refused and the audit record was attempted first.
    Refused { status: u16, kind: RejectKind },
    /// A tunnel was opened and has now ended.
    Tunnel(TunnelReport),
    /// The worker channel failed before a reply could be sent.
    ClientGone,
    /// A limit was zero; nothing was read, audited or dialled.
    InvalidLimits,
}

fn status_for(kind: RejectKind) -> (u16, &'static str) {
    match kind {
        RejectKind::Malformed => (400, "Bad Request"),
        RejectKind::DialFailed => (502, "Bad Gateway"),
        RejectKind::AuditUnavailable => (503, "Service Unavailable"),
        RejectKind::NotAllowlisted
        | RejectKind::NonPublicAddress
        | RejectKind::CredentialInEnv
        | RejectKind::CredentialInMount => (403, "Forbidden"),
    }
}

fn reply<C: Channel>(client: &mut C, status: u16, text: &str) -> io::Result<()> {
    // A 2xx reply to CONNECT starts the tunnel, so it carries no headers.
    let headers = if status == 200 {
        ""
    } else {
        "Connection: close\r\nContent-Length: 0\r\n"
    };
    let head = format!("HTTP/1.1 {status} {text}\r\n{headers}\r\n");
    client.write_all(head.as_bytes())?;
    client.flush()
}

enum HeadError {
    TooLarge,
    TimedOut,
    /// The channel ended before any byte of a request.
    Closed,
    /// The channel ended part-way through a head.
    Truncated,
}

/// Read up to and including the blank line, one byte at a time so no tunnel
/// byte is consumed. Bounded by size and by one absolute deadline.
fn read_head<C: Channel>(client: &mut C, limits: &ProxyLimits) -> Result<Vec<u8>, HeadError> {
    let started = Instant::now();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    let ended = |head: &[u8]| {
        if head.is_empty() {
            HeadError::Closed
        } else {
            HeadError::Truncated
        }
    };
    loop {
        let remaining = limits.request_timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(HeadError::TimedOut);
        }
        if bound_read(client, remaining).is_err() {
            return Err(ended(&head));
        }
        match client.read(&mut byte) {
            Ok(0) => return Err(ended(&head)),
            Ok(_) => {
                head.push(byte[0]);
                if head.ends_with(b"\r\n\r\n") {
                    return Ok(head);
                }
                if head.len() >= limits.max_request_bytes {
                    return Err(HeadError::TooLarge);
                }
            }
            Err(e) if is_timeout(&e) => return Err(HeadError::TimedOut),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Err(ended(&head)),
        }
    }
}

/// Set the timeout for the next read; `timeout` must be non-zero.
///
/// macOS answers `InvalidInput` once a socket is shut down both ways, with bytes
/// possibly still queued. A read cannot block then, so it must still happen.
fn bound_read<C: Channel>(src: &C, timeout: Duration) -> io::Result<()> {
    match src.set_read_timeout(Some(timeout)) {
        Err(e) if e.kind() != ErrorKind::InvalidInput => Err(e),
        _ => Ok(()),
    }
}

fn is_timeout(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

/// `host:port` or `[v6]:port` from a `CONNECT` request head.
fn parse_connect(head: &[u8]) -> Result<(String, u16), &'static str> {
    let text = std::str::from_utf8(head).map_err(|_| "head is not UTF-8")?;
    let line = text.split("\r\n").next().unwrap_or_default();
    let mut parts = line.split(' ');
    let (Some(method), Some(authority), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("malformed request line");
    };
    if method != "CONNECT" {
        return Err("only CONNECT is supported");
    }
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err("unsupported HTTP version");
    }
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or("unterminated IPv6 literal")?;
        (host, tail.strip_prefix(':').ok_or("missing port")?)
    } else {
        let (host, port) = authority.rsplit_once(':').ok_or("missing port")?;
        if host.contains(':') {
            return Err("IPv6 literal needs brackets");
        }
        (host, port)
    };
    // The guard quotes a bad host in its audit record, so anything it would
    // reject (userinfo, path, query) is refused here with a fixed reason.
    let valid_host = if authority.starts_with('[') {
        host.parse::<Ipv6Addr>().is_ok()
    } else {
        normalize_host(host).is_ok()
    };
    if !valid_host {
        return Err("invalid host");
    }
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return Err("invalid port");
    }
    let port: u16 = port.parse().map_err(|_| "invalid port")?;
    if port == 0 {
        return Err("port 0");
    }
    Ok((host.to_string(), port))
}

/// Serve one worker channel: read a `CONNECT`, authorise it, and either refuse
/// or tunnel until a limit or a peer ends it. The returned outcome is also the
/// only report of how a tunnel ended; the guard's sink holds the decisions.
///
/// [`ProxyLimits`] does not bound the dial: DNS resolution has no timeout and
/// the connector's timeout applies to each resolved address in turn. A caller
/// that limits concurrency must allow for a call outlasting these limits.
pub fn serve_connection<S, C, W>(
    guard: &EgressGuard<S, C>,
    worker: &str,
    mut client: W,
    limits: &ProxyLimits,
) -> ProxyOutcome
where
    S: AuditSink,
    C: Connector,
    C::Stream: Channel,
    W: Channel,
{
    if !limits.valid() {
        return ProxyOutcome::InvalidLimits;
    }
    let head = match read_head(&mut client, limits) {
        Ok(head) => head,
        Err(HeadError::Closed) => return ProxyOutcome::ClientGone,
        Err(e) => {
            let what = match e {
                HeadError::TooLarge => "request head too large",
                HeadError::Truncated => "request head truncated",
                _ => "request head timed out",
            };
            return refuse_malformed(guard, worker, &mut client, what);
        }
    };
    let (host, port) = match parse_connect(&head) {
        Ok(target) => target,
        Err(why) => return refuse_malformed(guard, worker, &mut client, why),
    };
    match guard.connect(worker, &host, port) {
        Err(r) => refuse(&mut client, &r),
        Ok(upstream) => {
            if reply(&mut client, 200, "Connection Established").is_err() {
                return ProxyOutcome::ClientGone;
            }
            ProxyOutcome::Tunnel(relay(client, upstream, limits))
        }
    }
}

fn refuse<W: Channel>(client: &mut W, r: &Rejection) -> ProxyOutcome {
    let (status, text) = status_for(r.kind);
    let _ = reply(client, status, text);
    ProxyOutcome::Refused {
        status,
        kind: r.kind,
    }
}

/// Audit a request that never named a usable destination. `why` is a fixed
/// reason, never request text, which may hold credentials. The space in the
/// target and port 0 make the guard record a `Malformed` rejection.
fn refuse_malformed<S: AuditSink, C: Connector, W: Channel>(
    guard: &EgressGuard<S, C>,
    worker: &str,
    client: &mut W,
    why: &'static str,
) -> ProxyOutcome {
    let rejection = match guard.authorize(worker, &format!("invalid request: {why}"), 0) {
        Err(r) => r,
        // Unreachable: port 0 is always malformed. Refuse rather than assume.
        Ok(_) => Rejection {
            kind: RejectKind::Malformed,
            detail: "unexpected authorisation of a malformed request".into(),
        },
    };
    refuse(client, &rejection)
}

struct Shared {
    start: Instant,
    last_activity_ms: AtomicU64,
    first_end: Mutex<Option<TunnelEnd>>,
}

impl Shared {
    fn touch(&self) {
        let ms = u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.last_activity_ms.fetch_max(ms, Ordering::SeqCst);
    }
    fn idle_for(&self) -> Duration {
        let now = u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX);
        Duration::from_millis(now.saturating_sub(self.last_activity_ms.load(Ordering::SeqCst)))
    }
    fn record_end(&self, end: TunnelEnd) {
        let mut slot = self.first_end.lock().unwrap_or_else(|e| e.into_inner());
        slot.get_or_insert(end);
    }
}

fn relay<A: Channel, B: Channel>(client: A, upstream: B, limits: &ProxyLimits) -> TunnelReport {
    let (Ok(client_w), Ok(upstream_r)) = (client.duplicate(), upstream.duplicate()) else {
        let _ = client.shutdown(Shutdown::Both);
        let _ = upstream.shutdown(Shutdown::Both);
        return TunnelReport {
            to_destination: 0,
            to_worker: 0,
            end: TunnelEnd::Io,
        };
    };
    let shared = Shared {
        start: Instant::now(),
        last_activity_ms: AtomicU64::new(0),
        first_end: Mutex::new(None),
    };
    let (mut client_r, mut upstream_w) = (client, upstream);
    let (mut upstream_r, mut client_w) = (upstream_r, client_w);
    let (up, down) = std::thread::scope(|scope| {
        let a = scope.spawn(|| pump(&mut client_r, &mut upstream_w, &shared, limits));
        let b = scope.spawn(|| pump(&mut upstream_r, &mut client_w, &shared, limits));
        (
            a.join().unwrap_or((0, TunnelEnd::Io)),
            b.join().unwrap_or((0, TunnelEnd::Io)),
        )
    });
    let end = shared
        .first_end
        .into_inner()
        .unwrap_or_else(|e| e.into_inner())
        .unwrap_or(TunnelEnd::Closed);
    TunnelReport {
        to_destination: up.0,
        to_worker: down.0,
        end,
    }
}

/// `write_all` that counts and marks activity on every partial write. It waits
/// in slices of the idle limit, re-checking the deadline each time, and gives up
/// as idle only when neither direction has moved a byte for that long.
fn write_bounded<W: Channel>(
    dst: &mut W,
    mut data: &[u8],
    shared: &Shared,
    limits: &ProxyLimits,
    total: &mut u64,
) -> Result<(), TunnelEnd> {
    let slice = (limits.idle_timeout / 4).max(Duration::from_millis(1));
    while !data.is_empty() {
        let remaining = limits.max_duration.saturating_sub(shared.start.elapsed());
        if remaining.is_zero() {
            return Err(TunnelEnd::Deadline);
        }
        dst.set_write_timeout(Some(slice.min(remaining)))
            .map_err(|_| TunnelEnd::Io)?;
        match dst.write(data) {
            Ok(0) => return Err(TunnelEnd::Io),
            Ok(n) => {
                data = &data[n..];
                *total += n as u64;
                shared.touch();
            }
            Err(e) if is_timeout(&e) => {
                if shared.start.elapsed() >= limits.max_duration {
                    return Err(TunnelEnd::Deadline);
                }
                if shared.idle_for() >= limits.idle_timeout {
                    return Err(TunnelEnd::Idle);
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Err(TunnelEnd::Io),
        }
    }
    dst.flush().map_err(|_| TunnelEnd::Io)
}

/// Copy `src` to `dst` until EOF or a limit. An abnormal end records its cause
/// first and then shuts both sockets so the opposite pump unblocks.
fn pump<R: Channel, W: Channel>(
    src: &mut R,
    dst: &mut W,
    shared: &Shared,
    limits: &ProxyLimits,
) -> (u64, TunnelEnd) {
    let mut buf = vec![0u8; CHUNK];
    let mut total = 0u64;
    let end = loop {
        let Some(remaining) = limits.max_duration.checked_sub(shared.start.elapsed()) else {
            break TunnelEnd::Deadline;
        };
        if remaining.is_zero() {
            break TunnelEnd::Deadline;
        }
        // Wait in slices, and never past what is left of the idle limit (the
        // other direction may have moved since this one last did). Slices also
        // retry a read in case an EOF did not wake it: a suspected, unconfirmed
        // cause of a rare idle timeout seen on macOS after a half-close.
        let idle_left = limits.idle_timeout.saturating_sub(shared.idle_for());
        let wait = idle_left
            .min(limits.idle_timeout / 4)
            .max(Duration::from_millis(1));
        if bound_read(src, wait.min(remaining)).is_err() {
            break TunnelEnd::Io;
        }
        match src.read(&mut buf) {
            Ok(0) => {
                let _ = dst.shutdown(Shutdown::Write);
                break TunnelEnd::Closed;
            }
            Ok(n) => {
                shared.touch();
                let room = limits.max_bytes_per_direction.saturating_sub(total);
                let take = usize::try_from(room).map_or(n, |room| room.min(n));
                if take > 0
                    && let Err(end) = write_bounded(dst, &buf[..take], shared, limits, &mut total)
                {
                    break end;
                }
                if take < n {
                    break TunnelEnd::ByteCap;
                }
            }
            Err(e) if is_timeout(&e) => {
                if shared.start.elapsed() >= limits.max_duration {
                    break TunnelEnd::Deadline;
                }
                // The other direction may still be moving bytes.
                if shared.idle_for() >= limits.idle_timeout {
                    break TunnelEnd::Idle;
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => break TunnelEnd::Io,
        }
    };
    if end != TunnelEnd::Closed {
        shared.record_end(end);
        let _ = src.shutdown(Shutdown::Both);
        let _ = dst.shutdown(Shutdown::Both);
    }
    (total, end)
}
