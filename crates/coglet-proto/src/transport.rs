//! Bidirectional operation transport on an authenticated iroh connection.
//! Enrollment and operation authority are supplied by the service; this module
//! never turns transport identity or negotiation into a grant.
use crate::scheduler::{Classification, PeerScheduler};
use crate::wire::{read_frame, write_frame};
use iroh::{EndpointId, endpoint::Connection};
use serde_json::{Value, json};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};
use tokio::time::{Instant, timeout, timeout_at};

pub const ALPN: &[u8] = b"coglet/hub/0";

fn version_name(version: u8) -> &'static str {
    match version {
        21 => "2.1",
        20 => "2.0",
        _ => unreachable!("only negotiated versions are stored"),
    }
}

fn version_permits(version: u8, request: &Value) -> bool {
    let presence = request["method"]
        .as_str()
        .is_some_and(|m| m.starts_with("presence."))
        || request["params"]["delegation"]["statement"]["methods"]
            .as_array()
            .is_some_and(|methods| {
                methods
                    .iter()
                    .any(|m| m.as_str().is_some_and(|m| m.starts_with("presence.")))
            });
    !presence || version == 21
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Hub,
    Device,
}

impl Role {
    fn permits(self, method: &str) -> bool {
        match method {
            "hub.receipt" | "hub.cancel" | "presence.request" => true,
            "hub.enroll" | "hub.events" | "hub.health" | "presence.get" | "presence.set" => {
                self == Role::Device
            }
            _ => self == Role::Hub,
        }
    }
    fn opposite(self) -> Self {
        if self == Role::Hub {
            Role::Device
        } else {
            Role::Hub
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("hub transport: {0}")]
pub struct TransportError(pub String);

/// Semantic failures preserve their wire error code; malformed framing and
/// transport I/O still abandon/reset the stream.
#[derive(Debug, thiserror::Error)]
pub enum ManageError {
    #[error("{0}")]
    Rejected(&'static str),
    #[error(transparent)]
    Transport(#[from] TransportError),
}
fn error(e: impl std::fmt::Display) -> TransportError {
    TransportError(e.to_string())
}

/// Authority comes only from the iroh handshake. A request cannot supply this ID.
#[derive(Clone, Debug)]
pub struct RequestContext {
    pub peer: EndpointId,
    pub local: EndpointId,
    pub deadline: Instant,
}

/// Returns a schema-valid terminal frame. Enrollment must commit its one-use
/// invite/allowlist/grants transaction before returning success. Implementors own
/// method/context/target authorization and durable side effects/receipts.
pub trait OperationHandler: Send + Sync + 'static {
    fn handle<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>>;

    /// Manage streaming is never dispatched to the unary handler. Implementors
    /// authorize each chunk and commit the original operation at its safe
    /// boundary before returning a terminal receipt; transport is not admission.
    fn handle_manage<'a>(
        &'a self,
        _context: RequestContext,
        request: Value,
        _stream: ManageStream<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ManageError>> + Send + 'a>> {
        Box::pin(async move { Ok(failure(&request, "permission_denied")) })
    }

    /// Transitional source-only API for consumers still being migrated. Current
    /// Session validation rejects removed methods and never dispatches this hook.
    /// Git dispatch retains the peer's Git permit and reset guard through this
    /// entire future, including validation and durable commit. Authorize current
    /// grants and CAS BEFORE issuing credit, and recheck in the commit transaction.
    /// `receive_push` fences the input FIN before returning raw quarantine custody.
    /// A successful push requires that helper; merely returning a receipt cannot
    /// accept an unread transfer. Returning an error stops unread input with 1.
    fn handle_git<'a>(
        &'a self,
        _context: RequestContext,
        request: Value,
        _stream: GitStream<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, TransportError>> + Send + 'a>> {
        // Never invoke a legacy unary mutation handler before receiving its
        // transfer. A post-handler success gate cannot undo those side effects.
        Box::pin(async move { Ok(failure(&request, "permission_denied")) })
    }
}

/// Guarded management input. No raw streams or partial storage escape. The
/// signed candidate is not an application receipt: the receiver still owns
/// durable authority, generation/base CAS and executable/provenance validation.
pub struct ManageStream<'a> {
    send: &'a mut iroh::endpoint::SendStream,
    recv: &'a mut iroh::endpoint::RecvStream,
    request: &'a Value,
    peer: EndpointId,
    input_finished: &'a mut bool,
    started: bool,
}
/// One bounded tail observation. Chunks contain raw logical-stream bytes, not
/// decoded JSONL entries; terminal preserves typed remote errors.
#[derive(Debug)]
pub struct TailLogResult {
    pub chunks: Vec<Vec<u8>>,
    pub terminal: Value,
}

impl ManageStream<'_> {
    /// Sample committed bytes and current authority together. The callback must
    /// hold its authority and runtime guards while sampling, and honor `limit`.
    pub async fn send_tail_log(
        &mut self,
        deadline: Instant,
        sample: &(dyn Fn(u64, usize) -> Result<(u64, Vec<u8>), &'static str> + Sync),
    ) -> Result<Value, ManageError> {
        if self.started || self.request["method"] != "manage.tail_log" {
            return Err(error("not an unused tail stream").into());
        }
        self.started = true;
        let from = self.request["params"]["from_offset"]
            .as_u64()
            .ok_or(ManageError::Rejected("invalid_argument"))?;
        let id = &self.request["correlation_id"];
        let mut next = from;
        let mut credit = 0u64;
        // Keep a partially read credit frame alive across poll ticks. Cancelling
        // and recreating read_frame would lose its framing prefix.
        loop {
            let mut incoming = Box::pin(read_frame(&mut *self.recv));
            loop {
                let used = next
                    .checked_sub(from)
                    .ok_or(ManageError::Rejected("invalid_argument"))?;
                // Observe ready FIN/reset/credit even while output is available.
                // poll_fn itself is always ready; the frame future retains any
                // partial prefix/body until its next poll.
                let ready = std::future::poll_fn(|cx| {
                    std::task::Poll::Ready(match incoming.as_mut().poll(cx) {
                        std::task::Poll::Ready(frame) => Some(frame),
                        std::task::Poll::Pending => None,
                    })
                })
                .await;
                if let Some(frame) = ready.filter(|_| Instant::now() < deadline && used < 65536) {
                    let frame = frame.map_err(error)?;
                    validate("hub-credit", &frame)
                        .map_err(|_| ManageError::Rejected("invalid_argument"))?;
                    let amount = frame["bytes"]
                        .as_u64()
                        .ok_or(ManageError::Rejected("invalid_argument"))?;
                    if frame["correlation_id"] != *id || amount < credit || amount > 65536 {
                        return Err(ManageError::Rejected("invalid_argument"));
                    }
                    credit = amount;
                    break;
                }
                let limit = credit
                    .checked_sub(used)
                    .ok_or(ManageError::Rejected("invalid_argument"))?
                    .min(32768) as usize;
                let (high, bytes) = sample(next, limit).map_err(ManageError::Rejected)?;
                if next > high || bytes.len() > limit {
                    return Err(ManageError::Rejected("invalid_argument"));
                }
                if used == 65536 || Instant::now() >= deadline {
                    if used < 65536 && next < high && used == credit {
                        return Err(ManageError::Rejected("deadline_exceeded"));
                    }
                    *self.input_finished = true;
                    return Ok(
                        json!({"type":"reply","correlation_id":id,"result":{"next_offset":next}}),
                    );
                }
                if !bytes.is_empty() {
                    let end = next
                        .checked_add(bytes.len() as u64)
                        .ok_or(ManageError::Rejected("invalid_argument"))?;
                    if end > high {
                        return Err(ManageError::Rejected("invalid_argument"));
                    }
                    let frame = json!({"type":"log","correlation_id":id,"offset":next,"hex":hex::encode(bytes)});
                    timeout_at(deadline, write_frame(self.send, &frame))
                        .await
                        .map_err(|_| ManageError::Transport(error("tail frame delivery deadline")))?
                        .map_err(error)?;
                    next = end;
                    continue;
                }
                tokio::select! {
                    frame = &mut incoming => {
                        let frame = frame.map_err(error)?;
                        validate("hub-credit", &frame).map_err(|_| ManageError::Rejected("invalid_argument"))?;
                        let amount = frame["bytes"].as_u64().ok_or(ManageError::Rejected("invalid_argument"))?;
                        if frame["correlation_id"] != *id || amount < credit || amount > 65536 {
                            return Err(ManageError::Rejected("invalid_argument"));
                        }
                        credit = amount;
                        break;
                    }
                    _ = tokio::time::sleep_until(deadline.min(Instant::now() + Duration::from_millis(10))) => {}
                }
            }
        }
    }

    pub async fn receive_patch(
        &mut self,
        root: &std::path::Path,
        authorize: &(dyn Fn() -> Result<(), TransportError> + Sync),
    ) -> Result<crate::manage_patch::Patch, ManageError> {
        if self.started || self.request["method"] != "manage.patch" {
            return Err(error("not an unused patch stream").into());
        }
        self.started = true;
        let params = &self.request["params"];
        let size = params["size"]
            .as_u64()
            .ok_or_else(|| error("missing size"))?;
        crate::manage_patch::Patch::check_size(size)
            .map_err(|e| ManageError::Rejected(e.code()))?;
        authorize().map_err(|_| ManageError::Rejected("permission_denied"))?;
        let mut sink = crate::quarantine::BundleSink::create(root, size)
            .await
            .map_err(|_| ManageError::Rejected("unavailable"))?;
        crate::transfer::receive_chunks_guarded(
            self.send,
            self.recv,
            self.request["correlation_id"].as_str().unwrap(),
            size,
            params["sha256"].as_str().unwrap(),
            &mut sink,
            &|| {
                authorize().map_err(|e| {
                    std::io::Error::new(std::io::ErrorKind::PermissionDenied, e.to_string())
                })
            },
        )
        .await
        .map_err(|e| match e {
            crate::transfer::StreamError::Io(ref io)
                if io.kind() == std::io::ErrorKind::PermissionDenied =>
            {
                ManageError::Rejected("permission_denied")
            }
            e => ManageError::Transport(error(e)),
        })?;
        if self.recv.read(&mut [0]).await.map_err(error)?.is_some() {
            return Err(error("trailing patch data").into());
        }
        authorize().map_err(|_| ManageError::Rejected("permission_denied"))?;
        let patch = sink.into_patch().await.map_err(|e| {
            let code = e
                .get_ref()
                .and_then(|e| e.downcast_ref::<crate::manage_patch::PatchError>())
                .map_or("unavailable", |e| e.code());
            ManageError::Rejected(code)
        })?;
        patch
            .verify(
                &self.peer.to_string(),
                self.request["target"].as_str().unwrap(),
            )
            .map_err(|e| ManageError::Rejected(e.code()))?;
        authorize().map_err(|_| ManageError::Rejected("permission_denied"))?;
        *self.input_finished = true;
        Ok(patch)
    }
}

/// Restricted responder-side streaming phase. Raw iroh streams never escape the
/// Session guard. A received file is NOT a verified Git artifact or an authority
/// grant: envelope validation, bounded Git validation and transactional acceptance
/// must still happen inside `handle_git`, before returning a success receipt.
pub struct GitStream<'a> {
    send: &'a mut iroh::endpoint::SendStream,
    recv: &'a mut iroh::endpoint::RecvStream,
    request: &'a Value,
    peer: EndpointId,
    input_finished: &'a mut bool,
    started: bool,
}
impl GitStream<'_> {
    /// Receive exactly the signed push's declared bytes into fsync-backed private
    /// storage, then require end + FIN. Caller must have authorized this request
    /// and prechecked latest CAS before calling: the first credit is emitted here.
    /// Cancellation discards all custody; no partial resume is permitted.
    pub async fn receive_push(
        &mut self,
        metadata: &crate::git_metadata::VerifiedRef,
        root: &std::path::Path,
    ) -> Result<crate::quarantine::BundleSink, TransportError> {
        if self.started || self.request["method"] != "hub.git.push" {
            return Err(error("not an unused push stream"));
        }
        self.started = true;
        if metadata.signed() != &self.request["params"]["update"]
            || metadata.signed()["statement"]["coglet"] != self.request["target"]
            || metadata.signed()["statement"]["hub"] != self.peer.to_string()
            || metadata.signed()["statement"]["ref"] != "refs/heads/hub"
        {
            return Err(error("push metadata pins mismatch"));
        }
        let params = &self.request["params"];
        let size = params["size"]
            .as_u64()
            .ok_or_else(|| error("missing size"))?;
        let mut sink = crate::quarantine::BundleSink::create(root, size)
            .await
            .map_err(error)?;
        crate::transfer::receive_chunks(
            self.send,
            self.recv,
            self.request["correlation_id"].as_str().unwrap(),
            size,
            params["sha256"].as_str().unwrap(),
            &mut sink,
        )
        .await
        .map_err(error)?;
        if self.recv.read(&mut [0]).await.map_err(error)?.is_some() {
            return Err(error("trailing push data"));
        }
        *self.input_finished = true;
        Ok(sink)
    }

    /// Send an authorized snapshot. Caller obtains current metadata and retained
    /// bundle bytes from trusted storage, not a request-supplied path. No source
    /// bytes are read before credit. Require initiator FIN after all credit and
    /// end, before allowing a terminal success. This is transport, not permission
    /// to disclose logs/code or proof that the supplied source is valid Git.
    pub async fn send_fetch<B: tokio::io::AsyncRead + Unpin>(
        &mut self,
        metadata: &crate::git_metadata::VerifiedRef,
        size: u64,
        hash: &str,
        source: &mut B,
    ) -> Result<(), TransportError> {
        self.send_fetch_guarded(metadata, size, hash, source, &|| Ok(()))
            .await
    }

    /// Fresh application authority before metadata, each chunk and end marker.
    pub async fn send_fetch_guarded<B: tokio::io::AsyncRead + Unpin>(
        &mut self,
        metadata: &crate::git_metadata::VerifiedRef,
        size: u64,
        hash: &str,
        source: &mut B,
        authorize: &(dyn Fn() -> Result<(), TransportError> + Sync),
    ) -> Result<(), TransportError> {
        if self.started || self.request["method"] != "hub.git.fetch" {
            return Err(error("not an unused fetch stream"));
        }
        self.started = true;
        if metadata.signed()["statement"]["coglet"] != self.request["target"]
            || metadata.signed()["statement"]["hub"] != self.peer.to_string()
            || metadata.signed()["statement"]["ref"] != self.request["params"]["ref"]
        {
            return Err(error("fetch metadata pins mismatch"));
        }
        let id = self.request["correlation_id"].as_str().unwrap();
        let transfer = json!({"type":"transfer", "correlation_id":id,
            "size":size,"sha256":hash,"update":metadata.signed()});
        validate("hub-transfer", &transfer)?;
        authorize()?;
        write_frame(self.send, &transfer).await.map_err(error)?;
        crate::transfer::send_chunks_guarded(self.send, self.recv, id, size, source, &|| {
            authorize().map_err(|e| std::io::Error::other(e.to_string()))
        })
        .await
        .map_err(error)?;
        if self.recv.read(&mut [0]).await.map_err(error)?.is_some() {
            return Err(error("trailing fetch credit"));
        }
        *self.input_finished = true;
        Ok(())
    }
}

/// Local fetch authority and acceptance boundary. Session verifies the signed
/// routing pins; the service must check current delegation/grants and the latest
/// durable watermark in `authorize` BEFORE credit. `accept` must validate actual
/// Git/archive/provenance and commit with current authority/CAS under one write
/// lock. Both futures run inside the original deadline and shared Git permit.
/// Blocking work must fence its own commit with a fresh clock: cancelling an
/// async future does not stop a detached blocking worker from committing.
pub trait FetchHandler: Send + Sync {
    fn authorize<'a>(
        &'a self,
        context: RequestContext,
        request: &'a Value,
        metadata: &'a crate::git_metadata::VerifiedRef,
    ) -> Pin<Box<dyn Future<Output = Result<(), TransportError>> + Send + 'a>>;

    fn accept<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
        metadata: crate::git_metadata::VerifiedRef,
        transfer: ReceivedTransfer,
        sink: crate::quarantine::BundleSink,
    ) -> Pin<Box<dyn Future<Output = Result<Value, TransportError>> + Send + 'a>>;
}

/// Session-validated raw transfer binding, distinct from the signed archive
/// digest. Only Session constructs a received binding after complete transfer.
#[derive(Debug)]
pub struct ReceivedTransfer {
    size: u64,
    sha256: String,
}
impl ReceivedTransfer {
    pub fn size(&self) -> u64 {
        self.size
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

/// A remote rejection is not local acceptance. The Accepted value is supplied
/// by the local FetchHandler, not inferred from a remote terminal success.
#[derive(Debug)]
pub enum FetchResult {
    Rejected(Value),
    Accepted(Value),
}

#[derive(Clone)]
pub struct Session {
    connection: Connection,
    local: EndpointId,
    role: Role,
    // 0 = unselected; 20/21 are negotiated router versions, never hub0.
    selected: Arc<AtomicU8>,
    enrollment: Arc<tokio::sync::Mutex<()>>,
    clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    scheduler: PeerScheduler,
}

/// Iroh defaults to application reset 0 on Drop. Every abandoned operation,
/// including a cancelled future or a handler panic, must instead use code 1.
struct StreamGuard {
    send: iroh::endpoint::SendStream,
    recv: iroh::endpoint::RecvStream,
    completed: bool,
}
impl StreamGuard {
    fn new(send: iroh::endpoint::SendStream, recv: iroh::endpoint::RecvStream) -> Self {
        Self {
            send,
            recv,
            completed: false,
        }
    }
}
impl Drop for StreamGuard {
    fn drop(&mut self) {
        if !self.completed {
            let _ = self.send.reset(1u32.into());
            let _ = self.recv.stop(1u32.into());
        }
    }
}

fn validate(rule: &str, value: &Value) -> Result<(), TransportError> {
    let value = crate::wire::profile(value).map_err(error)?;
    coglet_router_types::validate(rule, &value).map_err(error)
}

fn failure(request: &Value, code: &str) -> Value {
    json!({"type":"error", "correlation_id":request["correlation_id"],
        "error":{"code":code,"message":code,"retryable":false}})
}

impl Session {
    pub fn new(
        connection: Connection,
        local: EndpointId,
        role: Role,
    ) -> Result<Self, TransportError> {
        Self::with_clock(
            connection,
            local,
            role,
            Arc::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .map(|t| t.as_secs())
            }),
        )
    }

    /// Trusted UTC seconds for the dated name-alias window. Missing time
    /// refuses aliases; canonical methods do not depend on wall time.
    pub fn with_clock(
        connection: Connection,
        local: EndpointId,
        role: Role,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Result<Self, TransportError> {
        if connection.alpn() != ALPN {
            return Err(error("wrong ALPN"));
        }
        connection.set_max_concurrent_bi_streams(16u32.into());
        Ok(Self {
            scheduler: PeerScheduler::shared(local, connection.remote_id()).map_err(error)?,
            connection,
            local,
            role,
            selected: Arc::new(AtomicU8::new(0)),
            enrollment: Arc::new(tokio::sync::Mutex::new(())),
            clock,
        })
    }
    pub fn peer(&self) -> EndpointId {
        self.connection.remote_id()
    }

    /// Opens a new stream per operation. Run `serve` concurrently to receive
    /// operations initiated by the other endpoint on the same connection.
    pub async fn request(&self, request: Value) -> Result<Value, TransportError> {
        let request = self.canonical_request(request)?;
        self.validate_request(&request)?;
        if matches!(
            request["method"].as_str(),
            Some("manage.patch" | "manage.tail_log")
        ) {
            return Err(error("manage method requires streaming API"));
        }
        if !self.role.permits(request["method"].as_str().unwrap()) {
            return Err(error("wrong method direction"));
        }
        let _enrollment = if request["method"] == "hub.enroll" {
            Some(
                self.enrollment
                    .try_lock()
                    .map_err(|_| error("enrollment in progress"))?,
            )
        } else {
            None
        };
        if !version_permits(self.selected.load(Ordering::Acquire), &request) {
            return Err(error("method is not in negotiated version"));
        }
        let duration = Duration::from_millis(request["timeout_ms"].as_u64().unwrap());
        let _permit = self
            .scheduler
            .admit(
                request["method"].as_str().unwrap(),
                serde_json::to_vec(&request).map_err(error)?.len(),
            )
            .map_err(error)?;
        timeout(duration, async {
            let (send, recv) = self.connection.open_bi().await.map_err(error)?;
            let mut streams = StreamGuard::new(send, recv);
            let StreamGuard { send, recv, .. } = &mut streams;
            write_frame(send, &request).await.map_err(error)?;
            send.finish().map_err(error)?;
            let reply = read_frame(recv).await.map_err(error)?;
            self.check_reply(&request, &reply)?;
            let mut extra = [0];
            if tokio::io::AsyncReadExt::read(recv, &mut extra)
                .await
                .map_err(error)?
                != 0
            {
                let _ = recv.stop(1u32.into());
                return Err(error("trailing reply"));
            }
            if request["method"] == "hub.enroll" && reply["type"] == "reply" {
                self.select(&reply)?;
            }
            streams.completed = true;
            Ok(reply)
        })
        .await
        .map_err(error)?
    }

    /// Push without closing the request direction before receiving credit.
    /// Returns a validated terminal receipt/error, not a local activation claim.
    /// The source is never read without credit. Cancellation resets both halves.
    pub async fn push_git<B: tokio::io::AsyncRead + Unpin>(
        &self,
        request: Value,
        source: &mut B,
    ) -> Result<Value, TransportError> {
        self.upload(request, source, "hub.git.push").await
    }

    /// Transfer signed deterministic-CBOR Patch bytes only after credit.
    /// Successful delivery is not an application receipt.
    pub async fn patch<B: tokio::io::AsyncRead + Unpin>(
        &self,
        request: Value,
        source: &mut B,
    ) -> Result<Value, TransportError> {
        self.upload(request, source, "manage.patch").await
    }

    async fn upload<B: tokio::io::AsyncRead + Unpin>(
        &self,
        request: Value,
        source: &mut B,
        method: &str,
    ) -> Result<Value, TransportError> {
        use tokio::io::AsyncReadExt;
        validate("hub-request", &request)?;
        if request["method"] != method || self.role != Role::Hub {
            return Err(error("not a router push"));
        }
        let _permit = self
            .scheduler
            .admit(method, serde_json::to_vec(&request).map_err(error)?.len())
            .map_err(error)?;
        let deadline =
            Instant::now() + Duration::from_millis(request["timeout_ms"].as_u64().unwrap());
        timeout_at(deadline, async {
            let (send, recv) = self.connection.open_bi().await.map_err(error)?;
            let mut streams = StreamGuard::new(send, recv);
            write_frame(&mut streams.send, &request)
                .await
                .map_err(error)?;
            let id = request["correlation_id"].as_str().unwrap();
            let size = request["params"]["size"].as_u64().unwrap();
            let mut state = crate::transfer::Sender::new(id, size).map_err(error)?;
            let mut remaining = size;
            let mut buffer = [0; 32768];
            while remaining > 0 {
                while state.available() == 0 {
                    let frame = read_frame(&mut streams.recv).await.map_err(error)?;
                    if frame["type"] == "error" {
                        self.check_reply(&request, &frame)?;
                        if streams.recv.read(&mut [0]).await.map_err(error)?.is_some() {
                            return Err(error("trailing rejection"));
                        }
                        let _ = streams.send.reset(1u32.into());
                        streams.completed = true;
                        return Ok(frame);
                    }
                    state.credit(&frame).map_err(error)?;
                }
                let count = state.available().min(remaining).min(buffer.len() as u64) as usize;
                source
                    .read_exact(&mut buffer[..count])
                    .await
                    .map_err(error)?;
                if let Err(cause) = write_frame(
                    &mut streams.send,
                    &state.chunk(&buffer[..count]).map_err(error)?,
                )
                .await
                {
                    return self
                        .upload_rejection(&mut streams, &request, error(cause))
                        .await;
                }
                remaining -= count as u64;
            }
            if let Err(cause) =
                write_frame(&mut streams.send, &state.finish().map_err(error)?).await
            {
                return self
                    .upload_rejection(&mut streams, &request, error(cause))
                    .await;
            }
            if let Err(cause) = streams.send.finish() {
                return self
                    .upload_rejection(&mut streams, &request, error(cause))
                    .await;
            }
            let reply = read_frame(&mut streams.recv).await.map_err(error)?;
            self.check_reply(&request, &reply)?;
            if streams.recv.read(&mut [0]).await.map_err(error)?.is_some() {
                return Err(error("trailing push reply"));
            }
            streams.completed = true;
            Ok(reply)
        })
        .await
        .map_err(error)?
    }

    // STOP_SENDING on an upload may race its typed rejection in the other
    // direction. Preserve that terminal failure, under the original deadline,
    // rather than throwing it away because a chunk write noticed STOP first.
    async fn upload_rejection(
        &self,
        streams: &mut StreamGuard,
        request: &Value,
        cause: TransportError,
    ) -> Result<Value, TransportError> {
        let Ok(reply) = read_frame(&mut streams.recv).await else {
            return Err(cause);
        };
        if reply["type"] != "error" || self.check_reply(request, &reply).is_err() {
            return Err(cause);
        }
        if !matches!(streams.recv.read(&mut [0]).await, Ok(None)) {
            return Err(cause);
        }
        let _ = streams.send.reset(1u32.into());
        streams.completed = true;
        Ok(reply)
    }

    /// Observe at most 64 KiB of raw chunks (at most 65536 nonempty frames). Credit is
    /// cumulative from the requested cursor. Keep input open until terminal:
    /// request-side FIN cancels a tail rather than granting implicit credit.
    pub async fn tail_log(&self, request: Value) -> Result<TailLogResult, TransportError> {
        self.tail_log_authorized(request, || async { Ok(()) }).await
    }

    /// Router-local authority gate immediately before issuing downstream credit.
    /// Returning an error drops StreamGuard and releases the transfer permit;
    /// it never leaves a detached tail or grants any bytes on the failed check.
    pub async fn tail_log_authorized<F, Fut>(
        &self,
        request: Value,
        authorize_credit: F,
    ) -> Result<TailLogResult, TransportError>
    where
        F: FnOnce() -> Fut + Send,
        Fut: std::future::Future<Output = Result<(), TransportError>> + Send,
    {
        let request = self.canonical_request(request)?;
        validate("hub-request", &request)?;
        if request["method"] != "manage.tail_log" || self.role != Role::Hub {
            return Err(error("not a router tail"));
        }
        let version = self.selected.load(Ordering::Acquire);
        if version == 0 || !version_permits(version, &request) {
            return Err(error("method is not in negotiated version"));
        }
        let _permit = self
            .scheduler
            .admit(
                "manage.tail_log",
                serde_json::to_vec(&request).map_err(error)?.len(),
            )
            .map_err(error)?;
        let duration = Duration::from_millis(request["timeout_ms"].as_u64().unwrap());
        // Tail's observation deadline belongs to the receiver. A bounded grace
        // permits its terminal timeout result and FIN to cross the connection.
        timeout(duration + Duration::from_secs(2), async {
            let (send, recv) = self.connection.open_bi().await.map_err(error)?;
            let mut streams = StreamGuard::new(send, recv);
            write_frame(&mut streams.send, &request)
                .await
                .map_err(error)?;
            authorize_credit().await?;
            if let Err(cause) = write_frame(
                &mut streams.send,
                &json!({"type":"credit","correlation_id":request["correlation_id"],"bytes":65536}),
            )
            .await
            {
                // A runtime may deny scope before consuming the first credit.
                // STOP on that direction must not erase its complete typed
                // refusal in the other direction. No partial data or success
                // can be accepted by this strict error+FIN recovery path.
                let terminal = self
                    .upload_rejection(&mut streams, &request, error(cause))
                    .await?;
                return Ok(TailLogResult {
                    chunks: Vec::new(),
                    terminal,
                });
            }
            let mut next = request["params"]["from_offset"].as_u64().unwrap();
            let mut total = 0usize;
            let mut chunks = Vec::new();
            loop {
                let frame = read_frame(&mut streams.recv).await.map_err(error)?;
                if frame["type"] != "log" {
                    self.check_reply(&request, &frame)?;
                    if frame["type"] == "reply" && frame["result"]["next_offset"] != next {
                        return Err(error("tail terminal cursor mismatch"));
                    }
                    if streams.recv.read(&mut [0]).await.map_err(error)?.is_some() {
                        return Err(error("trailing tail terminal"));
                    }
                    let _ = streams.send.reset(0u32.into());
                    streams.completed = true;
                    return Ok(TailLogResult {
                        chunks,
                        terminal: frame,
                    });
                }
                validate("manage-log", &frame)?;
                let encoded = frame["hex"]
                    .as_str()
                    .ok_or_else(|| error("missing log bytes"))?;
                if frame["correlation_id"] != request["correlation_id"]
                    || frame["offset"] != next
                    || encoded.is_empty()
                    || encoded.len() > 65536
                    || total + encoded.len() / 2 > 65536
                {
                    return Err(error("invalid tail chunk"));
                }
                let bytes = hex::decode(encoded).map_err(error)?;
                next = next
                    .checked_add(bytes.len() as u64)
                    .ok_or_else(|| error("tail cursor overflow"))?;
                total += bytes.len();
                chunks.push(bytes);
            }
        })
        .await
        .map_err(error)?
    }

    /// Fetch a signed snapshot. No credit or raw storage is created until current
    /// local authority/watermark authorization succeeds. Remote terminal + FIN
    /// precede local acceptance, whose future retains the permit and deadline.
    pub async fn fetch_git(
        &self,
        request: Value,
        root: &std::path::Path,
        handler: &dyn FetchHandler,
    ) -> Result<FetchResult, TransportError> {
        use crate::git_metadata::{RefKind, VerifiedRef};
        validate("hub-request", &request)?;
        if request["method"] != "hub.git.fetch" || self.role != Role::Hub {
            return Err(error("not a router fetch"));
        }
        let _permit = self
            .scheduler
            .admit(
                "hub.git.fetch",
                serde_json::to_vec(&request).map_err(error)?.len(),
            )
            .map_err(error)?;
        let deadline =
            Instant::now() + Duration::from_millis(request["timeout_ms"].as_u64().unwrap());
        let context = RequestContext {
            peer: self.peer(),
            local: self.local,
            deadline,
        };
        timeout_at(deadline, async {
            let (send, recv) = self.connection.open_bi().await.map_err(error)?;
            let mut streams = StreamGuard::new(send, recv);
            write_frame(&mut streams.send, &request)
                .await
                .map_err(error)?;
            let transfer = read_frame(&mut streams.recv).await.map_err(error)?;
            if transfer["type"] == "error" {
                self.check_reply(&request, &transfer)?;
                if streams.recv.read(&mut [0]).await.map_err(error)?.is_some() {
                    return Err(error("trailing rejection"));
                }
                let _ = streams.send.reset(1u32.into());
                streams.completed = true;
                return Ok(FetchResult::Rejected(transfer));
            }
            validate("hub-transfer", &transfer)?;
            if transfer["correlation_id"] != request["correlation_id"] {
                return Err(error("transfer correlation mismatch"));
            }
            let kind = match request["params"]["ref"].as_str().unwrap() {
                "refs/heads/hub" => RefKind::Hub,
                "refs/published/main" => RefKind::Published,
                "refs/heads/logs" => RefKind::Logs,
                _ => return Err(error("unsupported fetch ref")),
            };
            let metadata = VerifiedRef::verify(
                &transfer["update"],
                kind,
                &self.local.to_string(),
                request["target"].as_str().unwrap(),
            )
            .map_err(error)?;
            handler
                .authorize(context.clone(), &request, &metadata)
                .await?;
            let size = transfer["size"].as_u64().unwrap();
            let mut sink = crate::quarantine::BundleSink::create(root, size)
                .await
                .map_err(error)?;
            crate::transfer::receive_chunks(
                &mut streams.send,
                &mut streams.recv,
                request["correlation_id"].as_str().unwrap(),
                size,
                transfer["sha256"].as_str().unwrap(),
                &mut sink,
            )
            .await
            .map_err(error)?;
            streams.send.finish().map_err(error)?;
            let reply = read_frame(&mut streams.recv).await.map_err(error)?;
            self.check_reply(&request, &reply)?;
            if streams.recv.read(&mut [0]).await.map_err(error)?.is_some() {
                return Err(error("trailing fetch reply"));
            }
            if reply["type"] == "error" {
                streams.completed = true;
                return Ok(FetchResult::Rejected(reply));
            }
            let binding = ReceivedTransfer {
                size,
                sha256: transfer["sha256"].as_str().unwrap().to_owned(),
            };
            let accepted = handler
                .accept(context, request, metadata, binding, sink)
                .await?;
            streams.completed = true;
            Ok(FetchResult::Accepted(accepted))
        })
        .await
        .map_err(error)?
    }

    fn check_reply(&self, request: &Value, reply: &Value) -> Result<(), TransportError> {
        validate("hub-frame", reply)?;
        if reply["correlation_id"] != request["correlation_id"] {
            return Err(error("correlation mismatch"));
        }
        if reply["type"] == "error" {
            return Ok(());
        }
        if reply["type"] != "reply" {
            return Err(error("expected terminal frame"));
        }
        let rule = match request["method"].as_str().unwrap() {
            "hub.enroll" => "hub-enroll-result",
            "hub.status" => "hub-status",
            "manage.read" => "hub-read-result",
            "hub.events" => "hub-events-result",
            "hub.actions" => "action-accept",
            "manage.step" => "hub-step-result",
            "manage.tail_log" => "manage-tail-log-result",
            "presence.get" | "presence.set" => "presence-state",
            "presence.request" | "presence.changed" | "presence.check_in" => "hub-empty",
            "hub.git.fetch" | "hub.health" => "hub-empty",
            _ => "hub-mutation-receipt",
        };
        validate(rule, &reply["result"])?;
        if request["method"] == "hub.enroll" {
            let (device, hub) = if self.role == Role::Device {
                (self.local, self.peer())
            } else {
                (self.peer(), self.local)
            };
            if reply["result"]["device"] != device.to_string()
                || reply["result"]["hub"] != hub.to_string()
            {
                return Err(error("enrollment identity mismatch"));
            }
            if self.offered_version(request).map(version_name)
                != reply["result"]["selection"]["version"].as_str()
            {
                return Err(error("unoffered selection"));
            }
        }
        if request["method"] == "manage.patch" && reply["result"]["state"] == "queued" {
            return Err(error("patch success before application boundary"));
        }
        Ok(())
    }

    fn offered_version(&self, request: &Value) -> Option<u8> {
        let offers = request["params"]["offer"]["versions"].as_array()?;
        let selected = self.selected.load(Ordering::Acquire);
        if selected != 0 {
            return (offers.len() == 1 && offers[0] == version_name(selected)).then_some(selected);
        }
        [21, 20]
            .into_iter()
            .find(|v| offers.contains(&json!(version_name(*v))))
    }

    fn validate_request(&self, request: &Value) -> Result<(), TransportError> {
        if request["method"] == "hub.install" {
            crate::signing::validate_install_request(request, (self.clock)()).map_err(error)
        } else {
            validate("hub-request", request)
        }
    }

    fn canonical_request(&self, mut request: Value) -> Result<Value, TransportError> {
        if let Some(method) = request["method"].as_str() {
            let canonical =
                crate::manage_names::canonical_method(method, (self.clock)()).map_err(error)?;
            if canonical != method {
                request["method"] = json!(canonical);
            }
        }
        Ok(request)
    }

    fn select(&self, reply: &Value) -> Result<(), TransportError> {
        let selected = match reply["result"]["selection"]["version"].as_str() {
            Some("2.0") => 20,
            Some("2.1") => 21,
            _ => return Err(error("unsupported selection")),
        };
        match self
            .selected
            .compare_exchange(0, selected, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => Ok(()),
            Err(old) if old == selected => Ok(()),
            Err(_) => Err(error("connection version changed")),
        }
    }

    pub async fn serve(self, handler: Arc<dyn OperationHandler>) -> Result<(), TransportError> {
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            // Completed tasks must not accumulate behind a continuously ready
            // accept branch. At most the admitted peer budget remains in the set.
            while tasks.try_join_next().is_some() {}
            tokio::select! {
                next = self.connection.accept_bi() => {
                    let (send, recv) = next.map_err(error)?;
                    let streams = StreamGuard::new(send, recv);
                    let Ok(classification) = self.scheduler.classify() else { continue; };
                    let session = self.clone(); let handler = handler.clone();
                    tasks.spawn(async move { session.respond(streams, classification, handler).await });
                }
                _ = tasks.join_next(), if !tasks.is_empty() => {}
            }
        }
    }

    async fn respond(
        &self,
        mut streams: StreamGuard,
        mut classification: Classification,
        handler: Arc<dyn OperationHandler>,
    ) {
        let StreamGuard { send, recv, .. } = &mut streams;
        let result: Result<(), TransportError> = async {
            let request = timeout(Duration::from_secs(2), read_frame(recv))
                .await
                .map_err(error)?
                .map_err(error)?;
            let received = Instant::now();
            let arrival_version = self.selected.load(Ordering::Acquire);
            let request = self.canonical_request(request)?;
            // An otherwise-valid patch envelope exceeding the encoded cap has
            // a normative typed refusal, not a malformed-stream reset. Validate
            // every other field using a bounded size projection; never pass the
            // projected envelope to authority, a handler or receipt storage.
            let oversized_patch = request["method"] == "manage.patch"
                && request["params"]["size"]
                    .as_u64()
                    .is_some_and(|size| size > crate::manage_patch::MAX_PATCH);
            if oversized_patch {
                let mut shape = request.clone();
                shape["params"]["size"] = json!(crate::manage_patch::MAX_PATCH);
                self.validate_request(&shape)?;
            } else {
                self.validate_request(&request)?;
            }
            // Charge both retained request and the owned handler copy. Raw frame
            // buffers are separately bounded by the two classification slots.
            let bytes = serde_json::to_vec(&request).map_err(error)?.len() * 2;
            let permit = classification.admit(request["method"].as_str().unwrap(), bytes);
            let _permit = match permit {
                Ok(permit) => permit,
                Err(_) => {
                    let mut reply = failure(&request, "resource_exhausted");
                    reply["error"]["retryable"] = json!(true);
                    timeout(Duration::from_secs(2), write_frame(send, &reply))
                        .await
                        .map_err(error)?
                        .map_err(error)?;
                    send.finish().map_err(error)?;
                    // Preserve the terminal rejection while explicitly stopping
                    // unread input with the protocol error code (Drop uses 0).
                    let _ = recv.stop(1u32.into());
                    return Ok(());
                }
            };
            let deadline =
                received + Duration::from_millis(request["timeout_ms"].as_u64().unwrap());
            // Only tail owns its observation timeout and needs a bounded terminal
            // delivery grace. All other operations retain the exact old deadline.
            let delivery_deadline = if request["method"] == "manage.tail_log" {
                deadline + Duration::from_secs(1)
            } else {
                deadline
            };
            timeout_at(delivery_deadline, async {
                let enroll = request["method"] == "hub.enroll";
                // Freeze eligibility at complete request receipt, not after FIN.
                // A racing enrollment cannot authorize an earlier request.
                if !enroll && arrival_version == 0 {
                    write_frame(send, &failure(&request, "unauthenticated"))
                        .await
                        .map_err(error)?;
                    send.finish().map_err(error)?;
                    let _ = recv.stop(1u32.into());
                    return Ok(());
                }
                // Retain exclusive connection negotiation custody through the
                // enrollment handler's durable transaction and terminal FIN.
                let enrollment = if enroll {
                    Some(self.enrollment.try_lock())
                } else {
                    None
                };
                let patch = request["method"] == "manage.patch";
                let streaming = patch || request["method"] == "manage.tail_log";
                let mut input_finished = false;
                if !streaming {
                    if recv.read(&mut [0]).await.map_err(error)?.is_some() {
                        return Err(error("trailing request"));
                    }
                    input_finished = true;
                }
                let reply = if !self
                    .role
                    .opposite()
                    .permits(request["method"].as_str().unwrap())
                {
                    failure(&request, "permission_denied")
                } else if enrollment.as_ref().is_some_and(|lock| lock.is_err()) {
                    failure(&request, "resource_exhausted")
                } else if (enroll && self.offered_version(&request).is_none())
                    || !version_permits(arrival_version, &request)
                {
                    failure(&request, "unsupported_version")
                } else if oversized_patch {
                    // No upload credit, quarantine allocation or durable
                    // admission is permitted for an over-cap declaration.
                    failure(&request, "resource_exhausted")
                } else if streaming {
                    match handler
                        .handle_manage(
                            RequestContext {
                                peer: self.peer(),
                                local: self.local,
                                deadline,
                            },
                            request.clone(),
                            ManageStream {
                                send,
                                recv,
                                request: &request,
                                peer: self.peer(),
                                input_finished: &mut input_finished,
                                started: false,
                            },
                        )
                        .await
                    {
                        Ok(reply) => reply,
                        Err(ManageError::Rejected(code)) => failure(&request, code),
                        Err(ManageError::Transport(error)) => return Err(error),
                    }
                } else {
                    handler
                        .handle(
                            RequestContext {
                                peer: self.peer(),
                                local: self.local,
                                deadline,
                            },
                            request.clone(),
                        )
                        .await
                };
                self.check_reply(&request, &reply)?;
                if !input_finished {
                    if reply["type"] != "error" {
                        return Err(error("manage success before verified input FIN"));
                    }
                    let _ = recv.stop(1u32.into());
                }
                if enroll && reply["type"] == "reply" {
                    self.select(&reply)?;
                }
                write_frame(send, &reply).await.map_err(error)?;
                send.finish().map_err(error)?;
                Ok(())
            })
            .await
            .map_err(error)?
        }
        .await;
        if result.is_ok() {
            streams.completed = true;
        }
    }
}
