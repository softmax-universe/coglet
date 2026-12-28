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
        23 => "2.3",
        22 => "2.2",
        21 => "2.1",
        20 => "2.0",
        _ => unreachable!("only negotiated versions are stored"),
    }
}

fn version_code(version: &str) -> Option<u8> {
    match version {
        "2.3" => Some(23),
        "2.2" => Some(22),
        "2.1" => Some(21),
        "2.0" => Some(20),
        _ => None,
    }
}

fn version_permits(version: u8, request: &Value) -> bool {
    if request["method"] == crate::provision::METHOD {
        return version == 23;
    }
    if request["method"] == crate::realtime::METHOD {
        return matches!(version, 22 | 23);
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
    !presence || matches!(version, 21..=23)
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
            "hub.enroll"
            | "hub.events"
            | "hub.health"
            | "presence.get"
            | "presence.set"
            | "hub.realtime_token"
            | "hub.browser_work"
            | crate::rpc::METHOD
            | "device.register" => self == Role::Device,
            "device.command" => self == Role::Hub,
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
pub(super) fn validate_unknown_envelope(request: &Value) -> Result<(), TransportError> {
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

pub(super) fn error(e: impl std::fmt::Display) -> TransportError {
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
    // 0 = unselected; 20/21/22/23 are negotiated router versions, never hub0.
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

pub(super) fn validate(rule: &str, value: &Value) -> Result<(), TransportError> {
    let value = crate::wire::profile(value).map_err(error)?;
    coglet_types::validate(rule, &value).map_err(error)
}

fn failure(request: &Value, code: &str) -> Value {
    json!({"type":"error", "correlation_id":request["correlation_id"],
        "error":{"code":code,"message":code,"retryable":false}})
}

#[cfg(test)]
#[path = "transport/scheduler_fixture_tests.rs"]
mod scheduler_fixture_tests;

mod incoming;
mod manage;
mod outgoing;
