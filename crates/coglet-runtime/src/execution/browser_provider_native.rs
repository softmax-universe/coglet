//! Default-off, runtime-owned original provider TLS/WebSocket connection.
//!
//! No network task owns this socket. In particular, TLS plaintext acceptance is
//! NOT final publication: only the guarded ciphertext syscall below is progress.
//! This API is for the installed composition to use FROM SESSION CREATION; it
//! cannot adopt/replace an existing Foundation connection or transfer its calls.
use crate::browser_work::{BrowserProviderDestination, BrowserProviderWriter};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rustls::{ClientConfig, ClientConnection};
use sha1::{Digest as _, Sha1};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read, Write},
    net::{Shutdown, TcpStream, ToSocketAddrs},
    sync::Arc,
    task::{Context, Poll},
    time::{Duration, Instant},
};

const LIMIT: usize = 1_048_576;
#[cfg(test)]
#[path = "../browser_provider_native_fixture.rs"]
pub(crate) mod fixture;
const OPENAI: &str = "wss://api.openai.com/v1/realtime";
const GEMINI: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1alpha.GenerativeService.BidiGenerateContentConstrained";
fn failure() -> io::Error {
    io::Error::other("provider connection unavailable")
}
#[derive(Debug)]
struct CredentialRejected;
impl std::fmt::Display for CredentialRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("provider credential rejected")
    }
}
impl std::error::Error for CredentialRejected {}
fn atom(s: &str) -> bool {
    (1..=256).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
}
fn random() -> io::Result<[u8; 16]> {
    let mut bytes = [0; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}
fn quoted(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Authenticated original TLS observation. Cannot be forged, cloned, serialized,
/// or rebound to another provider connection. Its call ID is receiver-generated.
/// ```compile_fail
/// use coglet_runtime::NativeBrowserOriginalCall;
/// fn duplicate(call: NativeBrowserOriginalCall) { let _ = call.clone(); }
/// ```
pub struct NativeBrowserOriginalCall {
    pub(crate) destination: BrowserProviderDestination,
    pub(crate) arguments: serde_json::Value,
    pub(crate) local_call: String,
}
impl NativeBrowserOriginalCall {
    pub fn call(&self) -> &str {
        &self.local_call
    }
}
/// Sole socket/TLS owner. Not Clone, serializable, reopenable or Debug.
/// A connection incarnation and its observed calls are never reused on restart.
/// Credentials are used only for the initial upgrade and never retained here.
pub struct NativeBrowserProviderConnection {
    inner: Option<Inner>,
    provider: String,
    endpoint: String,
    session: String,
    incarnation: String,
    input: Vec<u8>,
    calls: BTreeMap<String, NativeBrowserOriginalCall>,
    bound: BTreeSet<String>,
    issued: BTreeSet<String>,
    media_configured: bool,
}
struct Inner {
    tls: ClientConnection,
    socket: TcpStream,
    #[cfg(test)]
    max_write: usize,
    #[cfg(test)]
    last_would_block: bool,
    #[cfg(test)]
    ciphertext_written: usize,
}
impl NativeBrowserProviderConnection {
    // This explicit integration fixture must not enter shipping release builds.
    // Unit-only TLS fixtures remain cfg(test) and do not need this constructor.
    /// Integration-fixture ONLY: original TLS upgrade against a loopback peer
    /// with an explicit ephemeral fixture CA. Never built into release artifacts;
    /// this proves neither platform trust nor live provider service acceptance.
    #[cfg(feature = "integration-test-support")]
    pub fn fixture_openai_loopback(
        socket: TcpStream,
        config: Arc<ClientConfig>,
    ) -> io::Result<Self> {
        if !socket.peer_addr()?.ip().is_loopback() || !socket.local_addr()?.ip().is_loopback() {
            return Err(failure());
        }
        Self::upgrade(
            "openai",
            "localhost",
            "/fixture",
            None,
            "fixture-session",
            socket,
            config,
        )
    }

    /// Initial original OpenAI session. Uses the EXISTING ephemeral token flow;
    /// no credential minting, persistent keys, enrollment or reconnect is added.
    pub fn connect_openai(token: &str, model: &str, session: &str) -> io::Result<Self> {
        if model.is_empty() || model.len() > 256 {
            return Err(failure());
        }
        Self::connect(
            "openai",
            "api.openai.com",
            &format!("/v1/realtime?model={}", quoted(model)),
            Some(token),
            session,
        )
    }
    /// Initial original Gemini constrained session, not a result-only connection.
    pub fn connect_gemini(token: &str, session: &str) -> io::Result<Self> {
        if !credential(token) {
            return Err(failure());
        }
        Self::connect(
            "gemini",
            "generativelanguage.googleapis.com",
            &format!(
                "/ws/google.ai.generativelanguage.v1alpha.GenerativeService.BidiGenerateContentConstrained?access_token={}",
                quoted(token)
            ),
            None,
            session,
        )
    }
    /// True only when the provider answered the upgrade with HTTP 401 or 403.
    /// Other refusals and transport errors stay one indistinct failure.
    pub fn credential_rejected(error: &io::Error) -> bool {
        error
            .get_ref()
            .is_some_and(|e| e.is::<CredentialRejected>())
    }
    fn connect(
        provider: &str,
        host: &str,
        path: &str,
        bearer: Option<&str>,
        session: &str,
    ) -> io::Result<Self> {
        use rustls_platform_verifier::BuilderVerifierExt;
        if !atom(session) || bearer.is_some_and(|t| !credential(t)) {
            return Err(failure());
        }
        let config =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(|_| failure())?
                .with_platform_verifier()
                .map_err(|_| failure())?
                .with_no_client_auth();
        let address = (host, 443).to_socket_addrs()?.next().ok_or_else(failure)?;
        let socket = TcpStream::connect_timeout(&address, Duration::from_secs(5))?;
        Self::upgrade(
            provider,
            host,
            path,
            bearer,
            session,
            socket,
            Arc::new(config),
        )
        .map_err(|e| {
            if Self::credential_rejected(&e) {
                e
            } else {
                failure()
            }
        })
    }
    fn upgrade(
        provider: &str,
        host: &str,
        path: &str,
        bearer: Option<&str>,
        session: &str,
        socket: TcpStream,
        config: Arc<ClientConfig>,
    ) -> io::Result<Self> {
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        let name =
            rustls::pki_types::ServerName::try_from(host.to_owned()).map_err(|_| failure())?;
        let mut tls = ClientConnection::new(config, name).map_err(|_| failure())?;
        tls.set_buffer_limit(Some(LIMIT));
        let mut stream = rustls::StreamOwned::new(tls, socket);
        let deadline = Instant::now() + Duration::from_secs(10);
        while stream.conn.is_handshaking() {
            if Instant::now() >= deadline {
                return Err(failure());
            }
            stream.conn.complete_io(&mut stream.sock)?;
        }
        let key = STANDARD.encode(random()?);
        let auth = bearer
            .map(|t| format!("Authorization: Bearer {t}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n{auth}\r\n"
        );
        stream.write_all(request.as_bytes())?;
        stream.flush()?;
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            if header.len() >= 16_384 || Instant::now() >= deadline {
                return Err(failure());
            }
            let mut byte = [0];
            stream.read_exact(&mut byte)?;
            header.push(byte[0]);
        }
        check_upgrade(&header, &key)?;
        stream.sock.set_read_timeout(None)?;
        stream.sock.set_write_timeout(None)?;
        stream.sock.set_nonblocking(true)?;
        Ok(Self {
            inner: Some(Inner {
                tls: stream.conn,
                socket: stream.sock,
                #[cfg(test)]
                max_write: usize::MAX,
                #[cfg(test)]
                last_would_block: false,
                #[cfg(test)]
                ciphertext_written: 0,
            }),
            provider: provider.into(),
            endpoint: if provider == "openai" { OPENAI } else { GEMINI }.into(),
            session: session.into(),
            incarnation: hex::encode(random()?),
            input: Vec::new(),
            calls: BTreeMap::new(),
            bound: BTreeSet::new(),
            issued: BTreeSet::new(),
            media_configured: false,
        })
    }
    /// Ordinary setup/audio/control only. Result bytes can enter only through
    /// the separately guarded final writer. Validation completes before I/O.
    pub fn send_media(&mut self, command: crate::NativeBrowserMediaCommand) -> crate::Result<()> {
        let envelopes = command.envelopes(&self.provider)?;
        if command.is_setup() == self.media_configured {
            return Err("permission_denied: media setup required exactly once".into());
        }
        for envelope in envelopes {
            self.send_text(&serde_json::to_string(&envelope).map_err(|_| "invalid_argument")?)
                .map_err(|_| "unavailable: original media connection")?;
        }
        self.media_configured = true;
        Ok(())
    }
    /// Readiness-only users may wait for readability/writability externally;
    /// these methods perform no autonomous I/O and schedule no background flush.
    /// Public audio/control traffic must finish before borrowing a private writer.
    pub fn send_text(&mut self, text: &str) -> io::Result<()> {
        if text.len() > LIMIT / 2 {
            return Err(failure());
        }
        let frame =
            super::browser_provider::websocket_text(text.as_bytes()).map_err(|_| failure())?;
        let result = (|| {
            let inner = self.inner.as_mut().ok_or_else(failure)?;
            if inner.tls.wants_write() {
                return Err(failure());
            }
            inner.tls.writer().write_all(&frame)?;
            while inner.tls.wants_write() {
                inner.tls.write_tls(&mut inner.socket)?;
            }
            Ok(())
        })();
        // No retry/re-encryption after an uncertain ordinary write.
        if result.is_err() {
            self.close();
        }
        result
    }
    /// Nonblocking incoming text. Call observations come ONLY from authenticated
    /// TLS input on this connection, not a caller-supplied destination object.
    /// Fragmented/binary/oversized/control frames fail closed in this bounded path.
    pub fn receive_text(&mut self) -> io::Result<Option<String>> {
        let result = self.receive_inner();
        if result.is_err() {
            self.close();
        }
        result
    }
    fn receive_inner(&mut self) -> io::Result<Option<String>> {
        let inner = self.inner.as_mut().ok_or_else(failure)?;
        match inner.tls.read_tls(&mut inner.socket) {
            Ok(0) => return Err(failure()),
            Ok(_) => {
                inner.tls.process_new_packets().map_err(|_| failure())?;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
        let mut bytes = [0; 16_384];
        loop {
            match inner.tls.reader().read(&mut bytes) {
                Ok(0) => break,
                Ok(n) => {
                    if self.input.len() + n > LIMIT {
                        return Err(failure());
                    }
                    self.input.extend_from_slice(&bytes[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        let Some(text) = take_text(&mut self.input)? else {
            return Ok(None);
        };
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|_| failure())?;
        let mut observed = Vec::new();
        if self.provider == "openai"
            && value["type"] == "response.function_call_arguments.done"
            && value["name"] == "face.do"
        {
            let args: serde_json::Value =
                serde_json::from_str(value["arguments"].as_str().ok_or_else(failure)?)
                    .map_err(|_| failure())?;
            observed.push((
                value["call_id"].as_str().ok_or_else(failure)?.to_owned(),
                args,
            ));
        }
        if self.provider == "gemini"
            && let Some(calls) = value["toolCall"]["functionCalls"].as_array()
        {
            for call in calls {
                if call["name"] == "face.do" {
                    observed.push((
                        call["id"].as_str().ok_or_else(failure)?.to_owned(),
                        call["args"].clone(),
                    ));
                }
            }
        }
        for (call, arguments) in observed {
            if !atom(&call)
                || self.calls.len() + self.bound.len() >= 128
                || self.bound.contains(&call)
                || self.calls.contains_key(&call)
            {
                return Err(failure());
            }
            if arguments.as_object().is_none_or(|a| a.len() != 2)
                || arguments["app"] != "browser"
                || !arguments["request"]
                    .as_str()
                    .is_some_and(|s| coglet_types::browser_work::command_url(s).is_some())
            {
                return Err(failure());
            }
            let destination = BrowserProviderDestination {
                provider: self.provider.clone(),
                endpoint: self.endpoint.clone(),
                session: self.session.clone(),
                call: call.clone(),
                connection: self.incarnation.clone(),
            };
            self.calls.insert(
                call,
                NativeBrowserOriginalCall {
                    destination,
                    arguments,
                    local_call: hex::encode(random()?),
                },
            );
        }
        Ok(Some(text))
    }
    /// Consume the authenticated incoming call once, including exact arguments.
    /// This handle must enter RuntimeService's authenticated ingress path.
    pub fn take_original_call(&mut self, call: &str) -> io::Result<NativeBrowserOriginalCall> {
        if self.inner.is_none() || self.bound.contains(call) {
            return Err(failure());
        }
        let observed = self.calls.remove(call).ok_or_else(failure)?;
        self.bound.insert(call.into());
        Ok(observed)
    }
    pub(super) fn single_pending_call(&self) -> crate::Result<String> {
        if self.inner.is_none() || self.calls.len() != 1 {
            return Err("permission_denied: original call ambiguous or absent".into());
        }
        Ok(self.calls.keys().next().ok_or("permission_denied")?.clone())
    }
    /// Borrow the sole egress owner only with a runtime-minted exact-request
    /// proof from this connection's ORIGINAL admitted call, never a raw call ID.
    pub fn bind_original_call(
        &mut self,
        proof: super::browser_provider_ingress::NativeBrowserRequestProof,
    ) -> io::Result<NativeBrowserProviderWriter<'_>> {
        if self.inner.as_ref().is_none_or(|i| i.tls.wants_write())
            || proof.identity.destination.provider != self.provider
            || proof.identity.destination.endpoint != self.endpoint
            || proof.identity.destination.session != self.session
            || proof.identity.destination.connection != self.incarnation
            || !self.bound.contains(&proof.identity.destination.call)
            || !self.issued.insert(proof.identity.destination.call.clone())
        {
            return Err(failure());
        }
        let destination = proof.identity.destination.clone();
        Ok(NativeBrowserProviderWriter {
            connection: self,
            destination,
            identity: proof.identity,
            plaintext: None,
            complete: false,
        })
    }
    /// Immediate TCP shutdown only. TLS close_notify/queue-drain is forbidden.
    pub fn close(&mut self) {
        if let Some(inner) = self.inner.take() {
            let _ = inner.socket.shutdown(Shutdown::Both);
        }
        self.input.clear();
        self.calls.clear();
    }
}
impl Drop for NativeBrowserProviderConnection {
    fn drop(&mut self) {
        self.close();
    }
}
fn credential(token: &str) -> bool {
    !token.is_empty() && token.len() <= 16_384 && token.bytes().all(|b| b.is_ascii_graphic())
}
fn check_upgrade(bytes: &[u8], key: &str) -> io::Result<()> {
    let header = std::str::from_utf8(bytes).map_err(|_| failure())?;
    let mut lines = header.split("\r\n");
    let status = lines.next().ok_or_else(failure)?;
    if status != "HTTP/1.1 101 Switching Protocols" {
        let mut parts = status.split(' ');
        if parts.next() == Some("HTTP/1.1") && matches!(parts.next(), Some("401" | "403")) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                CredentialRejected,
            ));
        }
        return Err(failure());
    }
    let mut accept = None;
    let mut upgrade = false;
    let mut connection = false;
    for line in lines.filter(|s| !s.is_empty()) {
        let (k, v) = line.split_once(':').ok_or_else(failure)?;
        let v = v.trim();
        match k.to_ascii_lowercase().as_str() {
            "sec-websocket-accept" => {
                if accept.replace(v).is_some() {
                    return Err(failure());
                }
            }
            "upgrade" => upgrade = v.eq_ignore_ascii_case("websocket"),
            "connection" => {
                connection = v
                    .split(',')
                    .any(|t| t.trim().eq_ignore_ascii_case("upgrade"))
            }
            "sec-websocket-extensions" | "sec-websocket-protocol" => return Err(failure()),
            _ => {}
        }
    }
    let expected = STANDARD.encode(Sha1::digest(format!(
        "{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
    )));
    if !upgrade || !connection || accept != Some(expected.as_str()) {
        return Err(failure());
    }
    Ok(())
}
fn take_text(bytes: &mut Vec<u8>) -> io::Result<Option<String>> {
    if bytes.len() < 2 {
        return Ok(None);
    }
    if bytes[0] != 0x81 || bytes[1] & 128 != 0 {
        return Err(failure());
    }
    let (n, h) = match bytes[1] {
        126 if bytes.len() < 4 => return Ok(None),
        126 => (u16::from_be_bytes([bytes[2], bytes[3]]) as usize, 4),
        127 if bytes.len() < 10 => return Ok(None),
        127 => (
            usize::try_from(u64::from_be_bytes(bytes[2..10].try_into().unwrap()))
                .map_err(|_| failure())?,
            10,
        ),
        n => (n as usize, 2),
    };
    if n > LIMIT || n.checked_add(h).is_none() {
        return Err(failure());
    }
    if bytes.len() < h + n {
        return Ok(None);
    }
    let text = std::str::from_utf8(&bytes[h..h + n])
        .map_err(|_| failure())?
        .to_owned();
    bytes.drain(..h + n);
    Ok(Some(text))
}

/// Opaque borrow of the original connection. Ordinary send/read/pong/flush APIs
/// cannot coexist with this borrow. Drop of an incomplete attempt burns socket.
pub struct NativeBrowserProviderWriter<'a> {
    connection: &'a mut NativeBrowserProviderConnection,
    destination: BrowserProviderDestination,
    identity: crate::browser_work::BrowserProviderPollIdentity,
    plaintext: Option<(usize, [u8; 32])>,
    complete: bool,
}
impl NativeBrowserProviderWriter<'_> {
    /// Readiness ONLY: never flush TLS or emit a syscall carrying payload bytes.
    /// After waking, the caller must enter RuntimeService again with fresh time
    /// and current owner/delegation guards. No permit is returned by this method.
    pub fn wait_writable(&self, timeout: Duration) -> io::Result<bool> {
        use std::os::fd::AsRawFd;
        let inner = self.connection.inner.as_ref().ok_or_else(failure)?;
        let mut fd = libc::pollfd {
            fd: inner.socket.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        let millis = timeout.as_millis().min(1000) as libc::c_int;
        // SAFETY: one initialized pollfd, valid owned fd; bounded timeout.
        let n = unsafe { libc::poll(&mut fd, 1, millis) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        if fd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(failure());
        }
        Ok(n > 0 && fd.revents & libc::POLLOUT != 0)
    }
    pub fn destination(&self) -> &BrowserProviderDestination {
        &self.destination
    }
}
struct OneWrite<'a> {
    socket: &'a mut TcpStream,
    used: bool,
    max: usize,
    blocked: bool,
    written: usize,
    gate: &'a dyn Fn() -> io::Result<()>,
}
impl Write for OneWrite<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.used {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.used = true;
        (self.gate)()?;
        let result = self.socket.write(&bytes[..bytes.len().min(self.max)]);
        self.blocked = result
            .as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock);
        if let Ok(n) = &result {
            self.written += *n;
        }
        result
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
// SAFETY: rustls has no network owner/task. The only ciphertext syscall while
// borrowed is OneWrite, under RuntimeService::poll_browser_provider_result's
// current guard. TLS ciphertext persists exclusively in this borrow and cannot
// be flushed by read/public send/drop. All uncertain/denied/drop paths TCP-abort.
unsafe impl BrowserProviderWriter for NativeBrowserProviderWriter<'_> {
    fn destination(&self) -> &BrowserProviderDestination {
        &self.destination
    }
    fn abort(&mut self) {
        self.connection.close();
        self.plaintext = None;
    }
    fn poll_write(
        &mut self,
        permit: &mut crate::browser_work::BrowserProviderWritePermit<'_>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        use sha2::Digest as _;
        let result = (|| {
            if self.identity != permit.identity
                || self.complete
                || bytes.is_empty()
                || bytes.len() > 64_000
            {
                return Err(failure());
            }
            let fingerprint: [u8; 32] = sha2::Sha256::digest(bytes).into();
            let inner = self.connection.inner.as_mut().ok_or_else(failure)?;
            if let Some(pin) = self.plaintext {
                if pin != (bytes.len(), fingerprint) {
                    return Err(failure());
                }
            } else {
                if inner.tls.wants_write() {
                    return Err(failure());
                }
                inner.tls.writer().write_all(bytes)?;
                self.plaintext = Some((bytes.len(), fingerprint));
            }
            let max = {
                #[cfg(test)]
                {
                    inner.max_write
                }
                #[cfg(not(test))]
                {
                    usize::MAX
                }
            };
            let mut wire = OneWrite {
                socket: &mut inner.socket,
                used: false,
                max,
                blocked: false,
                written: 0,
                gate: &|| permit.recheck_native_boundary().map_err(|_| failure()),
            };
            let result = inner.tls.write_tls(&mut wire);
            #[cfg(test)]
            {
                inner.last_would_block = wire.blocked;
                inner.ciphertext_written += wire.written;
            }
            match result {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(Poll::Pending),
                Err(e) => return Err(e),
                Ok(0) => return Err(failure()),
                Ok(_) => {}
            }
            if inner.tls.wants_write() {
                cx.waker().wake_by_ref();
                Ok(Poll::Pending)
            } else {
                self.complete = true;
                self.plaintext = None;
                Ok(Poll::Ready(Ok(bytes.len())))
            }
        })();
        match result {
            Ok(p) => p,
            Err(e) => {
                self.abort();
                Poll::Ready(Err(e))
            }
        }
    }
}
impl Drop for NativeBrowserProviderWriter<'_> {
    fn drop(&mut self) {
        if !self.complete {
            self.abort();
        }
    }
}
#[cfg(test)]
#[path = "../browser_provider_upgrade_tests.rs"]
mod upgrade_tests;
