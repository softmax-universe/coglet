//! Synchronous transport ONLY for a future trusted-local sole-Store pool owner.
//!
//! Run on a caller-owned bounded blocking worker; hold its capacity until return.
//! No tasks, reactor, DNS, TLS, proxy, redirect, reconnect or retry are involved.
//! Commit the original uncertain claim/exposure BEFORE invocation. Any error after
//! sending may be billed: this module supplies no receipt, ledger or policy logic.
//! Resolve secrets before invocation, never by an arbitrary lookup under a writer.
//!
//! `Gate` is a TRUSTED host contract, not an authentication boundary. It must own
//! the sole Store writer/transaction, acquire it with bounded cancellation-aware
//! waiting, reauthorize current policy under that SAME writer, invoke the callback
//! synchronously exactly once on success, and keep the writer through callback and
//! commit. Never implement it as check-then-unlock-then-callback. This primitive
//! does not enable the hub's private provider route or implement its policy.
//!
//! Strict HTTP/1.1 subset: 32 headers / 16 KiB header section, 1 MiB decoded body,
//! and 2 MiB + 16 KiB total response wire bytes. Requires Content-Length or plain
//! chunked framing AND EOF (the request mandates Connection: close). Chunk
//! extensions/trailers, duplicate headers, compression, upgrades, informational
//! responses and redirects are refused. Fine-grained chunks may hit the wire cap
//! before the decoded cap. Unsupported responses remain uncertain, not unbilled.
//! Limits are fixed; request bytes and error diagnostics have no Debug payload.
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const HEADER: usize = 16 * 1024;
const BODY: usize = 1024 * 1024;
const WIRE: usize = 2 * BODY + HEADER;
const STEP: usize = 4096;
const HEADERS: usize = 32;

/// Sanitized transport outcomes; no URLs, headers, body bytes or OS error text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidRequest,
    Denied,
    Cancelled,
    Deadline,
    Io,
    Framing,
    Oversize,
    Unsupported,
}
pub type Result<T> = std::result::Result<T, Error>;

/// A deadline for the WHOLE invocation, including gate acquisition and retention.
pub struct Control<'a> {
    pub deadline: Instant,
    pub cancelled: &'a AtomicBool,
}
impl Control<'_> {
    /// Also called inside every callback, AFTER writer acquisition.
    pub fn check(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            Err(Error::Cancelled)
        } else if Instant::now() >= self.deadline {
            Err(Error::Deadline)
        } else {
            Ok(())
        }
    }
    fn wait(&self) -> Result<()> {
        self.check()?;
        // No Store writer is held here. Polling avoids platform reactor drivers.
        thread::sleep(
            Duration::from_millis(1).min(self.deadline.saturating_duration_since(Instant::now())),
        );
        self.check()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Connect,
    Connected,
    Write,
    Read,
    Retain,
}

/// Trusted local host adapter. See module contract; `Writer` can be a transaction.
/// All refusal/commit errors must be sanitized to this module's error enum.
pub trait Gate {
    // Writer lifetime belongs to the supplied transaction, not to the Gate.
    // A Self:'writer bound here would make the retention HRTB require a
    // borrowed sole-Store owner to be 'static. No writer escapes a callback.
    type Writer<'writer>;
    fn with_writer<T>(
        &mut self,
        phase: Phase,
        control: &Control<'_>,
        callback: impl FnOnce(&mut Self::Writer<'_>) -> Result<T>,
    ) -> Result<T>;
}

/// Prepared trusted request. Deliberately no Debug/Clone and no secret accessor.
pub struct Request {
    address: SocketAddr,
    bytes: Vec<u8>,
}
impl Request {
    /// Exact body bytes; provider JSON construction/validation stays in the owner.
    /// POST only, origin path only, printable ASCII headers, no duplicate names.
    /// Framing/connection headers belong exclusively to this transport.
    pub fn post(
        address: SocketAddr,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<Self> {
        if !address.ip().is_loopback()
            || address.port() == 0
            || !path.starts_with('/')
            || path.starts_with("//")
            || !path
                .bytes()
                .all(|c| (33..=126).contains(&c) && c != b'?' && c != b'#')
            || headers.len() > HEADERS - 3
            || body.len() > BODY
            || path.len() > HEADER
        {
            return Err(Error::InvalidRequest);
        }
        let mut names = BTreeSet::new();
        let mut head = format!(
            "POST {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Length: {}\r\n",
            body.len()
        );
        for &(name, value) in headers {
            if name.len() > HEADER || value.len() > HEADER {
                return Err(Error::InvalidRequest);
            }
            let lower = name.to_ascii_lowercase();
            if name.is_empty()
                || !name.bytes().all(token)
                || !value.bytes().all(|c| (32..=126).contains(&c))
                || !names.insert(lower.clone())
                || matches!(
                    lower.as_str(),
                    "host"
                        | "connection"
                        | "content-length"
                        | "transfer-encoding"
                        | "expect"
                        | "upgrade"
                        | "trailer"
                        | "te"
                        | "proxy-authorization"
                        | "proxy-connection"
                        | "content-encoding"
                )
            {
                return Err(Error::InvalidRequest);
            }
            // Bound BEFORE copying potentially large trusted header values.
            if name
                .len()
                .saturating_add(value.len())
                .saturating_add(head.len())
                > HEADER - 6
            {
                return Err(Error::InvalidRequest);
            }
            head.push_str(name);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
        head.push_str("\r\n");
        if head.len() > HEADER {
            return Err(Error::InvalidRequest);
        }
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(body);
        Ok(Self { address, bytes })
    }
}
fn token(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c)
}

/// Borrowed only during the synchronous writer-owned retention callback.
/// Not a business/provider receipt. The owner must validate and retain atomically.
pub struct Response<'a> {
    pub status: u16,
    pub body: &'a [u8],
}

/// One connection, no retry. The ONLY overall success value is (). Neither the
/// decoded response nor a future crosses an async handoff. `retain` runs under
/// a freshly authorized writer and must finish durable retention before returning.
/// Its lifetime must not be abused by a trusted Gate to copy bytes out to a task.
/// Socket and all owned buffers are dropped before this synchronous call returns
/// (therefore before the caller can release its bounded worker capacity).
pub fn exchange<G: Gate>(
    request: Request,
    gate: &mut G,
    control: &Control<'_>,
    retain: impl for<'writer> FnOnce(&mut G::Writer<'writer>, Response<'_>) -> Result<()>,
) -> Result<()> {
    control.check()?;
    let socket = Socket::new(
        Domain::for_address(request.address),
        Type::STREAM,
        Some(Protocol::TCP),
    )
    .map_err(|_| Error::Io)?;
    socket.set_nonblocking(true).map_err(|_| Error::Io)?;
    let connected = gate.with_writer(Phase::Connect, control, |_| {
        control.check()?;
        match socket.connect(&request.address.into()) {
            Ok(()) => Ok(true),
            Err(e) if pending_connect(&e) => Ok(false),
            Err(_) => Err(Error::Io),
        }
    })?;
    let mut stream: TcpStream = socket.into();
    if !connected {
        loop {
            let ready = gate.with_writer(Phase::Connected, control, |_| {
                control.check()?;
                // One nonblocking getpeername syscall, not another connect attempt.
                match stream.peer_addr() {
                    Ok(_) => Ok(true),
                    Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(false),
                    Err(_) => Err(Error::Io),
                }
            })?;
            if ready {
                break;
            }
            control.wait()?;
        }
    }
    let mut sent = 0;
    while sent < request.bytes.len() {
        let end = (sent + STEP).min(request.bytes.len());
        let result = gate.with_writer(Phase::Write, control, |_| {
            control.check()?;
            Ok(stream.write(&request.bytes[sent..end]))
        })?;
        match result {
            Ok(0) => return Err(Error::Io),
            Ok(n) => sent += n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => control.wait()?,
            Err(_) => return Err(Error::Io),
        }
    }
    let mut raw = Vec::new();
    let mut framing = None;
    loop {
        let mut part = [0; STEP];
        let result = gate.with_writer(Phase::Read, control, |_| {
            control.check()?;
            Ok(stream.read(&mut part))
        })?;
        match result {
            Ok(0) => break,
            Ok(n) => {
                if raw.len() + n > WIRE {
                    return Err(Error::Oversize);
                }
                raw.extend_from_slice(&part[..n]);
                if framing.is_none() {
                    framing = parse_head(&raw)?;
                }
                if let Some((offset, _, Frame::Length(length))) = framing
                    && raw.len() > offset + length
                {
                    return Err(Error::Framing);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => control.wait()?,
            Err(_) => return Err(Error::Io),
        }
    }
    let (offset, status, frame) = framing.ok_or(Error::Framing)?;
    let body = match frame {
        Frame::Length(n) => {
            if raw.len() != offset + n {
                return Err(Error::Framing);
            }
            raw[offset..].to_vec()
        }
        Frame::Chunked => decode_chunks(&raw[offset..])?,
    };
    gate.with_writer(Phase::Retain, control, |writer| {
        control.check()?;
        retain(
            writer,
            Response {
                status,
                body: &body,
            },
        )
    })
}

fn pending_connect(e: &io::Error) -> bool {
    if e.kind() == io::ErrorKind::WouldBlock {
        return true;
    }
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(libc::EINPROGRESS)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[derive(Clone, Copy)]
enum Frame {
    Length(usize),
    Chunked,
}
fn parse_head(raw: &[u8]) -> Result<Option<(usize, u16, Frame)>> {
    let mut slots = [httparse::EMPTY_HEADER; HEADERS];
    let mut response = httparse::Response::new(&mut slots);
    let offset = match response.parse(raw).map_err(|_| Error::Framing)? {
        httparse::Status::Partial => {
            if raw.len() >= HEADER {
                return Err(Error::Oversize);
            }
            return Ok(None);
        }
        httparse::Status::Complete(n) => n,
    };
    if offset > HEADER {
        return Err(Error::Oversize);
    }
    let head = &raw[..offset];
    if !head.starts_with(b"HTTP/1.1 ")
        || head.iter().enumerate().any(|(i, &c)| match c {
            b'\r' => head.get(i + 1) != Some(&b'\n'),
            b'\n' => i == 0 || head[i - 1] != b'\r',
            _ => !(32..=126).contains(&c),
        })
    {
        return Err(Error::Framing);
    }
    let status = response.code.ok_or(Error::Framing)?;
    if response.version != Some(1) || !(200..600).contains(&status) || (300..400).contains(&status)
    {
        return Err(Error::Unsupported);
    }
    let mut names = BTreeSet::new();
    let mut length = None;
    let mut chunked = false;
    for header in response.headers {
        let name = header.name.to_ascii_lowercase();
        if !names.insert(name.clone()) {
            return Err(Error::Framing);
        }
        let value = std::str::from_utf8(header.value)
            .map_err(|_| Error::Framing)?
            .trim();
        if !value.bytes().all(|c| (32..=126).contains(&c)) {
            return Err(Error::Framing);
        }
        match name.as_str() {
            "content-length" => {
                if value.is_empty() || !value.bytes().all(|c| c.is_ascii_digit()) {
                    return Err(Error::Framing);
                }
                let n: usize = value.parse().map_err(|_| Error::Oversize)?;
                if n > BODY {
                    return Err(Error::Oversize);
                }
                length = Some(n);
            }
            "transfer-encoding" => {
                if !value.eq_ignore_ascii_case("chunked") {
                    return Err(Error::Unsupported);
                }
                chunked = true;
            }
            "content-encoding" if !value.eq_ignore_ascii_case("identity") => {
                return Err(Error::Unsupported);
            }
            "upgrade" | "trailer" => return Err(Error::Unsupported),
            "connection" if !value.eq_ignore_ascii_case("close") => return Err(Error::Unsupported),
            _ => (),
        }
    }
    let frame = match (length, chunked) {
        (Some(n), false) => Frame::Length(n),
        (None, true) if status != 204 => Frame::Chunked,
        _ => return Err(Error::Framing),
    };
    if status == 204 && length != Some(0) {
        return Err(Error::Framing);
    }
    Ok(Some((offset, status, frame)))
}
fn decode_chunks(mut raw: &[u8]) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let end = raw
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or(Error::Framing)?;
        if end == 0 || end > 16 || !raw[..end].iter().all(u8::is_ascii_hexdigit) {
            return Err(Error::Framing);
        }
        let n = usize::from_str_radix(
            std::str::from_utf8(&raw[..end]).map_err(|_| Error::Framing)?,
            16,
        )
        .map_err(|_| Error::Oversize)?;
        raw = &raw[end + 2..];
        if n == 0 {
            if raw != b"\r\n" {
                return Err(Error::Framing);
            }
            return Ok(body);
        }
        if n > BODY - body.len() {
            return Err(Error::Oversize);
        }
        if raw.len() < n + 2 || &raw[n..n + 2] != b"\r\n" {
            return Err(Error::Framing);
        }
        body.extend_from_slice(&raw[..n]);
        raw = &raw[n + 2..];
    }
}
