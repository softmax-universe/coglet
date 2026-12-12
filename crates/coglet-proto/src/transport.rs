//! Bidirectional operation transport on an authenticated iroh connection.
//! Enrollment and operation authority are supplied by the service; this module
//! never turns transport identity or negotiation into a grant.
pub use crate::browser_poll_wire::BrowserPollKey;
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
        22 => "2.2",
        21 => "2.1",
        20 => "2.0",
        _ => unreachable!("only negotiated versions are stored"),
    }
}

fn version_code(version: &str) -> Option<u8> {
    match version {
        "2.2" => Some(22),
        "2.1" => Some(21),
        "2.0" => Some(20),
        _ => None,
    }
}

fn version_permits(version: u8, request: &Value) -> bool {
    if request["method"] == crate::realtime::METHOD {
        return version == 22;
    }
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
    !presence || matches!(version, 21 | 22)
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
            "hub.enroll" | "hub.events" | "hub.health" | "presence.get" | "presence.set"
            | "hub.realtime_token" | "hub.browser_work" => self == Role::Device,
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
// Unknown methods have no parameter schema. Validate the common envelope and
// profile map instead, preserving reset semantics for malformed/extra fields.
fn validate_unknown_envelope(request: &Value) -> Result<(), TransportError> {
    let fields = request.as_object().ok_or_else(|| error("request map"))?;
    if fields.keys().any(|key| {
        !matches!(
            key.as_str(),
            "method" | "target" | "correlation_id" | "timeout_ms" | "params" | "context"
        )
    }) {
        return Err(error("unknown request field"));
    }
    for (field, rule) in [
        ("method", "method-name"),
        ("target", "hub-target"),
        ("correlation_id", "correlation-id"),
        ("timeout_ms", "hub-timeout"),
        ("params", "profile-map"),
    ] {
        validate(
            rule,
            fields
                .get(field)
                .ok_or_else(|| error("missing request field"))?,
        )?;
    }
    if let Some(context) = fields.get("context") {
        validate("hub-context", context)?;
    }
    Ok(())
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
    /// Local invocation identity, never serialized or supplied by a peer. Clones
    /// preserve it so identical concurrent requests cannot exchange captures.
    pub invocation: Arc<()>,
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

    /// Optional per-reply publication fence for a SUCCESSFUL unary reply (never
    /// enrollment or streaming). Called synchronously on the reactor: it must
    /// not block, touch SQL or WAL. Default: ordinary immediate write.
    fn publication(
        &self,
        _context: &RequestContext,
        _request: &Value,
        _reply: &Value,
    ) -> Option<Arc<dyn ReplyPublication>> {
        None
    }
}

#[cfg(test)]
#[path = "tail_publication_transport_tests.rs"]
mod tail_publication_tests;

struct ResetOnDrop {
    send: iroh::endpoint::SendStream,
    armed: bool,
}
impl Drop for ResetOnDrop {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.send.reset(1u32.into());
        }
    }
}
struct Wake(tokio::sync::Notify);
impl std::task::Wake for Wake {
    fn wake(self: Arc<Self>) {
        self.0.notify_one();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.notify_one();
    }
}

// Field drop order resets BEFORE deregistration, including a cancelled or
// panicking blocking worker. One owner persists across all streaming frames.
struct Publishing {
    stream: ResetOnDrop,
    registration: Arc<dyn ReplyPublication>,
}
impl Publishing {
    fn new(send: iroh::endpoint::SendStream, registration: Arc<dyn ReplyPublication>) -> Self {
        Self {
            stream: ResetOnDrop { send, armed: true },
            registration,
        }
    }
}

/// Publish one frame, optionally the terminal frame and FIN. Custody moves into
/// each blocking worker; no borrowed stream or publication guard crosses await.
async fn publish_frame(
    mut owned: Publishing,
    reply: &Value,
    finish: bool,
) -> Result<Publishing, TransportError> {
    use std::task::{Context, Poll, Waker};
    let publication = owned.registration.clone();
    let body = crate::wire::encode(reply).map_err(error)?;
    if !(1..=crate::wire::MAX_FRAME).contains(&body.len()) {
        return Err(error("invalid frame length"));
    }
    let mut frame = (body.len() as u32).to_be_bytes().to_vec();
    frame.extend_from_slice(&body);
    let frame = Arc::new(frame);
    let wake = Arc::new(Wake(tokio::sync::Notify::new()));
    let waker = Waker::from(wake.clone());
    let refused = || error("publication refused");
    let mut written = 0;
    loop {
        let (bytes, waker, auth) = (frame.clone(), waker.clone(), publication.clone());
        // Authority/WAL checks and actual synchronous poll share ONE worker's
        // critical section. No SQL lock crosses a network await or handoff.
        let worker = tokio::task::spawn_blocking(move || {
            let mut advanced = 0;
            let mut pending = false;
            let mut finished = false;
            let result = auth.with_poll(&mut || {
                let mut cx = Context::from_waker(&waker);
                match Pin::new(&mut owned.stream.send).poll_write(&mut cx, &bytes[written..]) {
                    Poll::Ready(Ok(0)) | Poll::Ready(Err(_)) => return Err(PublicationRefused),
                    Poll::Ready(Ok(n)) => {
                        advanced = n;
                        if written + n == bytes.len() {
                            if finish {
                                owned.stream.send.finish().map_err(|_| PublicationRefused)?;
                            }
                            finished = true;
                        }
                    }
                    Poll::Pending => pending = true,
                }
                Ok(())
            });
            (owned, result, advanced, pending, finished)
        });
        let joined = tokio::select! {
            biased;
            _ = publication.cancelled() => return Err(refused()),
            result = worker => result.map_err(error)?,
        };
        owned = joined.0;
        joined.1.map_err(|_| refused())?;
        written += joined.2;
        if joined.4 {
            break;
        }
        if joined.3 {
            publication.pending();
            tokio::select! {
                _ = wake.0.notified() => {}
                _ = publication.cancelled() => return Err(refused()),
            }
        }
    }
    if !finish {
        return Ok(owned);
    }
    let stopped = tokio::select! {
        r = owned.stream.send.stopped() => r,
        _ = publication.cancelled() => return Err(refused()),
    };
    match stopped {
        Ok(None) => {
            owned.stream.armed = false;
            publication.acknowledged();
            Ok(owned)
        }
        _ => Err(error("peer stopped reply")),
    }
}

/// Uniform non-disclosing refusal at the publication boundary.
#[derive(Debug, Clone, Copy)]
pub struct PublicationRefused;

/// Handler-owned publication fence for one unary reply or an entire tail stream
/// installed by `ManageStream::guard_tail`. The default unary publication hook
/// and unguarded manage streams preserve ordinary writes. The transport runs
/// `with_poll` on a blocking worker with ownership of
/// the actual stream. Fresh Authority/WAL checks and ONE synchronous write poll
/// share its critical section; Ready or Pending releases every lock before any
/// network await. A cancelled worker retains registration until its stream is
/// reset: timing out the caller does not constitute a drain acknowledgment.
///
/// * `cancelled` resolves when the handler revokes publication (e.g. an owner
///   prepare). The transport then resets the stream (code 1) and stops. The
///   publication object is dropped only AFTER the reset, so a handler can wait
///   for its registrations to drain before acknowledging a fence.
/// * Bytes written but not yet acknowledged by the peer stay resettable: the
///   transport waits for the peer's acknowledgment of the finished stream
///   before it releases the publication. Drop of the stream would otherwise
///   let quinn deliver queued bytes.
pub trait ReplyPublication: Send + Sync + 'static {
    /// Run one synchronous poll inside the same fresh Authority/WAL critical
    /// section on a blocking worker. Pending must end that critical section.
    fn with_poll(
        &self,
        poll: &mut dyn FnMut() -> Result<(), PublicationRefused>,
    ) -> Result<(), PublicationRefused>;
    /// Notification after an actual Pending write poll, with all checks' guards
    /// released. Implementations must not block; useful for bounded accounting.
    fn pending(&self) {}
    /// Notification only after peer acknowledgement of the complete frame/FIN
    /// disarms the reset guard. Never called on timeout, refusal, reset or drop;
    /// this is observation, not authorization or an application receipt.
    fn acknowledged(&self) {}
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// Guarded management input. No raw streams or partial storage escape. The
/// signed candidate is not an application receipt: the receiver still owns
/// durable authority, generation/base CAS and executable/provenance validation.
pub struct ManageStream<'a> {
    send: &'a mut SendSlot,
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
    /// Install stream-wide publication custody before sampling any tail data.
    /// Sticky through terminal/error delivery and FIN acknowledgment. This is a
    /// local handler hook, not a request field or a new protocol method.
    pub fn guard_tail(
        &mut self,
        publication: Arc<dyn ReplyPublication>,
    ) -> Result<(), ManageError> {
        if self.started || self.request["method"] != "manage.tail_log" || self.send.1.is_some() {
            return Err(error("not an unused tail stream").into());
        }
        let send = self.send.0.take().ok_or_else(|| error("stream custody"))?;
        self.send.1 = Some(Publishing::new(send, publication));
        Ok(())
    }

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
                    timeout_at(deadline, self.send.write_tail_frame(&frame))
                        .await
                        .map_err(|_| {
                            ManageError::Transport(error("tail frame delivery deadline"))
                        })??;
                    next = end;
                    continue;
                }
                let publication = self.send.1.as_ref().map(|p| p.registration.clone());
                tokio::select! {
                    biased;
                    _ = async {
                        match publication {
                            Some(p) => p.cancelled().await,
                            None => std::future::pending::<()>().await,
                        }
                    } => return Err(error("publication refused").into()),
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

/// Every offered entry names exactly the already selected version.
fn only_selected(offers: &Value, selected: u8) -> bool {
    let expected = version_name(selected);
    offers
        .as_array()
        .is_some_and(|o| !o.is_empty() && o.iter().all(|v| v == expected))
}

#[derive(Clone)]
pub struct Session {
    connection: Connection,
    local: EndpointId,
    role: Role,
    // 0 = unselected; 20/21/22 are negotiated router versions, never hub0.
    selected: Arc<AtomicU8>,
    enrollment: Arc<tokio::sync::Mutex<()>>,
    clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    scheduler: PeerScheduler,
}

/// Iroh defaults to application reset 0 on Drop. Every abandoned operation,
/// including a cancelled future or a handler panic, must instead use code 1.
struct SendSlot(Option<iroh::endpoint::SendStream>, Option<Publishing>);
impl SendSlot {
    async fn write_tail_frame(&mut self, frame: &Value) -> Result<(), TransportError> {
        if let Some(owned) = self.1.take() {
            // Error/cancellation leaves no raw stream that could fall back to an
            // unguarded terminal response; the worker resets before release.
            self.1 = Some(publish_frame(owned, frame, false).await?);
            Ok(())
        } else {
            write_frame(self, frame).await.map_err(error)
        }
    }
}
impl std::ops::Deref for SendSlot {
    type Target = iroh::endpoint::SendStream;
    fn deref(&self) -> &Self::Target {
        self.0
            .as_ref()
            .or_else(|| self.1.as_ref().map(|p| &p.stream.send))
            .expect("stream custody")
    }
}
impl std::ops::DerefMut for SendSlot {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0
            .as_mut()
            .or_else(|| self.1.as_mut().map(|p| &mut p.stream.send))
            .expect("stream custody")
    }
}
impl tokio::io::AsyncWrite for SendSlot {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        tokio::io::AsyncWrite::poll_write(Pin::new(&mut **self), cx, bytes)
    }
    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut **self).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut **self).poll_shutdown(cx)
    }
}
struct StreamGuard {
    send: SendSlot,
    recv: iroh::endpoint::RecvStream,
    completed: bool,
}
impl StreamGuard {
    fn new(send: iroh::endpoint::SendStream, recv: iroh::endpoint::RecvStream) -> Self {
        Self {
            send: SendSlot(Some(send), None),
            recv,
            completed: false,
        }
    }
}
impl Drop for StreamGuard {
    fn drop(&mut self) {
        if !self.completed {
            if let Some(send) = self.send.0.as_mut() {
                let _ = send.reset(1u32.into());
            }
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

#[cfg(test)]
#[path = "transport/scheduler_fixture_tests.rs"]
mod scheduler_fixture_tests;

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
    /// Local identity supplied by the trusted endpoint owner at construction.
    pub fn local(&self) -> EndpointId {
        self.local
    }

    /// Local transport role chosen by the owning endpoint.
    pub fn role(&self) -> Role {
        self.role
    }

    /// Public connection identifier, NOT an authorization grant or secret.
    /// Uses TLS exporter secrets; stable across clones, fresh on reconnect.
    /// The constructor's local ID must be the actual owning endpoint's ID.
    /// Enrollment must have selected a version and the connection must be live.
    pub fn channel_binding(&self) -> Result<[u8; 32], TransportError> {
        let version = self
            .selected_version()
            .ok_or_else(|| error("session not enrolled"))?;
        if self.connection.close_reason().is_some() {
            return Err(error("session closed"));
        }
        let mut identities = [self.local, self.peer()];
        identities.sort();
        // Fixed-width identities, fixed ALPN domain and selected version. Sorting
        // makes the context identical at both authenticated TLS endpoints.
        let mut context = b"coglet/session-channel-binding/v1\0".to_vec();
        context.extend_from_slice(identities[0].as_bytes());
        context.extend_from_slice(identities[1].as_bytes());
        context.extend_from_slice(ALPN);
        context.push(0);
        context.extend_from_slice(version.as_bytes());
        let mut binding = [0; 32];
        self.connection
            .export_keying_material(
                &mut binding,
                b"EXPORTER-coglet-session-channel-binding-v1",
                &context,
            )
            .map_err(|_| error("session exporter unavailable"))?;
        if self.connection.close_reason().is_some() {
            return Err(error("session closed"));
        }
        Ok(binding)
    }

    pub fn peer(&self) -> EndpointId {
        self.connection.remote_id()
    }
    /// Version selected by this connection's verified hub.enroll, if any.
    pub fn selected_version(&self) -> Option<&'static str> {
        match self.selected.load(Ordering::Acquire) {
            v @ 20..=22 => Some(version_name(v)),
            _ => None,
        }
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
        let current = self.selected.load(Ordering::Acquire);
        if request["method"] == "hub.enroll"
            && current != 0
            && !only_selected(&request["params"]["offer"]["versions"], current)
        {
            return Err(error("re-enrollment must offer only the selected version"));
        }
        if !version_permits(current, &request) {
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

    fn check_reply(&self, request: &Value, reply: &Value) -> Result<(), TransportError> {
        if request["method"] == "hub.browser_work" && reply["type"] == "reply" {
            if reply.as_object().is_none_or(|o| o.len() != 3)
                || reply["correlation_id"] != request["correlation_id"]
                || !reply["result"].is_object()
                || !crate::browser_poll_wire::valid_reply(&request["params"], &reply["result"])
            {
                return Err(error("browser work reply shape"));
            }
            return validate("profile-map", &reply["result"]);
        }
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
            "hub.health" => "hub-empty",
            crate::realtime::METHOD => "hub-realtime-token-result",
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
            let offers = &request["params"]["offer"]["versions"];
            let version = &reply["result"]["selection"]["version"];
            let chosen = version.as_str().and_then(version_code);
            if chosen.is_none() || !offers.as_array().unwrap().contains(version) {
                return Err(error("unoffered selection"));
            }
            let current = self.selected.load(Ordering::Acquire);
            if current != 0 && (Some(current) != chosen || !only_selected(offers, current)) {
                return Err(error("selection changed on an enrolled connection"));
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
        [22, 21, 20]
            .into_iter()
            .find(|v| offers.contains(&json!(version_name(*v))))
    }

    fn validate_request(&self, request: &Value) -> Result<(), TransportError> {
        if request["method"] == "hub.browser_work" {
            validate_unknown_envelope(request)?;
            validate("coglet-id", &request["target"])?;
            if request.get("context").is_some()
                || request["params"].as_object().is_none_or(|p| p.len() != 2)
                || !matches!(request["params"]["operation"].as_str(), Some(
                    "open" | "intent.request" | "intent.complete" | "intent.cancel"
                    | "intent.assign.ack" | "intent.report.ack" | "poll.begin" | "poll.resolve"
                ))
                || !request["params"]["body"].is_object()
                || !crate::browser_poll_wire::valid(&request["params"]["operation"], &request["params"]["body"])
            {
                return Err(error("browser work request shape"));
            }
            Ok(())
        } else if request["method"] == "hub.install" {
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
            Some("2.2") => 22,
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
            let invocation = Arc::new(());
            let arrival_version = self.selected.load(Ordering::Acquire);
            // Classify unknown/expired names before method-specific schema
            // validation. Only a closed, well-framed envelope may receive a
            // correlated refusal; it is never passed to an operation handler.
            let unknown_method = request["method"].as_str().is_some_and(|method| {
                if method == "hub.browser_work" {
                    return false;
                }
                crate::manage_names::canonical_method(method, (self.clock)())
                    .map_or(true, |name| validate("hub-method", &json!(name)).is_err())
            });
            // Install signature validation is stricter than the closed wire
            // schema. A schema-valid envelope with a bad proof is bad arguments,
            // not malformed framing: refuse before handler/authority admission.
            // Retain resets for unknown fields, malformed signatures and shape.
            let invalid_install_proof = request["method"] == "hub.install"
                && validate("hub-request", &request).is_ok()
                && self.validate_request(&request).is_err();
            if unknown_method || invalid_install_proof {
                if invalid_install_proof {
                    validate("hub-request", &request)?;
                } else {
                    validate_unknown_envelope(&request)?;
                }
                let bytes = serde_json::to_vec(&request).map_err(error)?.len() * 2;
                // A complete envelope is classified bulk work even while FIN
                // is outstanding. Never retain the two provisional slots for
                // a caller-controlled operation timeout and starve control RPCs.
                let _permit = classification
                    .admit(request["method"].as_str().unwrap(), bytes)
                    .map_err(error)?;
                let duration = Duration::from_millis(request["timeout_ms"].as_u64().unwrap());
                timeout_at(received + duration, async {
                    if recv.read(&mut [0]).await.map_err(error)?.is_some() {
                        return Err(error("trailing request"));
                    }
                    write_frame(send, &failure(&request, "invalid_argument"))
                        .await
                        .map_err(error)?;
                    send.finish().map_err(error)?;
                    Ok::<_, TransportError>(())
                })
                .await
                .map_err(error)??;
                return Ok(());
            }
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
                                invocation: invocation.clone(),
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
                                invocation: invocation.clone(),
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
                let publication = if !enroll && !streaming && reply["type"] == "reply" {
                    handler.publication(
                        &RequestContext {
                            peer: self.peer(),
                            local: self.local,
                            deadline,
                            invocation: invocation.clone(),
                        },
                        &request,
                        &reply,
                    )
                } else {
                    None
                };
                if let Some(owned) = send.1.take() {
                    publish_frame(owned, &reply, true).await?;
                    return Ok(());
                }
                if let Some(publication) = publication {
                    let owned = Publishing::new(
                        send.0.take().ok_or_else(|| error("stream custody"))?,
                        publication,
                    );
                    publish_frame(owned, &reply, true).await?;
                    return Ok(());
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
