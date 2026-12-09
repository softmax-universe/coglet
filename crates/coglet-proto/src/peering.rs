//! ADR-0046 router peering transport over separate ALPN `coglet/peering/0`.
//!
//! Uses common deterministic CBOR and 4-byte length framing (`1..=1048576` bytes),
//! one request and one terminal reply per bidirectional stream, and QUIC reset
//! code 1 on malformed or trailing frames. Neither `coglet/hub/0` nor frozen
//! snapshots are altered. Enrollment installs no grants; route admission
//! requires successful enrollment in BOTH directions on this connection.
mod atomic;
pub use atomic::AtomicRouteFence;
mod binding;
pub use binding::PeeringBinding;
mod clock;
pub use clock::{PeerClockObservation, PeerClockSample};
mod work_clock;
pub use work_clock::PeerWorkClockObservation;

use crate::transport::TransportError;
use crate::wire::{encode, profile, read_frame, write_frame};
use iroh::{EndpointId, endpoint::Connection};
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};
use tokio::time::{Instant, timeout};

pub const PEERING_ALPN: &[u8] = b"coglet/peering/0";
pub const PEERING_VERSION: &str = "0.1";
const DEFAULT_STREAM_TIMEOUT: Duration = Duration::from_secs(10);

fn err(msg: impl std::fmt::Display) -> TransportError {
    TransportError(msg.to_string())
}

fn validate_common(rule: &str, value: &Value) -> Result<(), String> {
    let cbor = profile(value).map_err(|e| e.to_string())?;
    coglet_router_types::validate(rule, &cbor)
}

fn closed_object<'a>(
    value: &'a Value,
    required: &[&str],
    optional: &[&str],
) -> Result<&'a Map<String, Value>, String> {
    let obj = value
        .as_object()
        .ok_or_else(|| "expected map/object".to_owned())?;
    for key in required {
        if !obj.contains_key(*key) {
            return Err(format!("missing required field `{key}`"));
        }
    }
    for key in obj.keys() {
        if !required.contains(&key.as_str()) && !optional.contains(&key.as_str()) {
            return Err(format!("unknown field `{key}`"));
        }
    }
    Ok(obj)
}

fn require_const(obj: &Map<String, Value>, key: &str, expected: &str) -> Result<(), String> {
    if obj.get(key).and_then(Value::as_str) != Some(expected) {
        return Err(format!("field `{key}` must equal `{expected}`"));
    }
    Ok(())
}

/// Validate a peering frame or sub-record against the closed ADR-0046 CDDL rules
/// (`spec/messages/peering.cddl`) and common deterministic CBOR profile.
pub fn validate_peering(rule: &str, value: &Value) -> Result<(), String> {
    // Check deterministic CBOR profile first on the whole value.
    encode(value).map_err(|e| e.to_string())?;
    match rule {
        "peer-enroll" => {
            let obj = closed_object(
                value,
                &[
                    "method",
                    "correlation_id",
                    "household",
                    "sender",
                    "receiver",
                    "attending",
                    "offer",
                ],
                &[],
            )?;
            require_const(obj, "method", "peer.enroll")?;
            validate_common("correlation-id", &obj["correlation_id"])?;
            validate_common("correlation-id", &obj["household"])?;
            validate_common("hub-id", &obj["sender"])?;
            validate_common("hub-id", &obj["receiver"])?;
            validate_common("hub-id", &obj["attending"])?;
            validate_common("version-offer", &obj["offer"])?;
            Ok(())
        }
        "peer-enrolled" => {
            let obj = closed_object(value, &["method", "correlation_id", "selection"], &[])?;
            require_const(obj, "method", "peer.enrolled")?;
            validate_common("correlation-id", &obj["correlation_id"])?;
            validate_common("version-selection", &obj["selection"])?;
            Ok(())
        }
        "peer-private" => {
            let obj = closed_object(value, &["source", "owner", "epoch"], &[])?;
            validate_common("source-id", &obj["source"])?;
            validate_common("coglet-id", &obj["owner"])?;
            validate_common("uint64", &obj["epoch"])?;
            Ok(())
        }
        "peer-route" => {
            let obj = closed_object(
                value,
                &[
                    "method",
                    "correlation_id",
                    "household",
                    "sender",
                    "receiver",
                    "origin",
                    "target",
                    "actor",
                    "capability",
                    "deadline",
                    "payload",
                ],
                &["ticket", "private"],
            )?;
            require_const(obj, "method", "peer.route")?;
            validate_common("correlation-id", &obj["correlation_id"])?;
            validate_common("correlation-id", &obj["household"])?;
            validate_common("hub-id", &obj["sender"])?;
            validate_common("hub-id", &obj["receiver"])?;
            validate_common("coglet-id", &obj["origin"])?;
            validate_common("coglet-id", &obj["target"])?;
            validate_common("node-id", &obj["actor"])?;
            if let Some(ticket) = obj.get("ticket") {
                validate_common("correlation-id", ticket)?;
            }
            validate_common("capability-name", &obj["capability"])?;
            validate_common("uint64", &obj["deadline"])?;
            validate_common("profile-map", &obj["payload"])?;
            if let Some(private) = obj.get("private") {
                validate_peering("peer-private", private)?;
            }
            Ok(())
        }
        "peer-accepted" => {
            let obj = closed_object(value, &["method", "correlation_id"], &[])?;
            require_const(obj, "method", "peer.accepted")?;
            validate_common("correlation-id", &obj["correlation_id"])?;
            Ok(())
        }
        "peer-clock" => clock::validate_clock(false, value),
        "peer-clock-sample" => clock::validate_clock(true, value),
        "peer-work-clock" => work_clock::validate(false, value),
        "peer-work-clock-sample" => work_clock::validate(true, value),
        "peer-failure" => {
            let obj = closed_object(value, &["method", "correlation_id", "error"], &[])?;
            require_const(obj, "method", "peer.failure")?;
            validate_common("correlation-id", &obj["correlation_id"])?;
            validate_common("error", &obj["error"])?;
            Ok(())
        }
        "peering" => match value.get("method").and_then(Value::as_str) {
            Some("peer.enroll") => validate_peering("peer-enroll", value),
            Some("peer.enrolled") => validate_peering("peer-enrolled", value),
            Some("peer.route") => validate_peering("peer-route", value),
            Some("peer.accepted") => validate_peering("peer-accepted", value),
            Some("peer.failure") => validate_peering("peer-failure", value),
            Some("peer.clock") => clock::validate_clock(false, value),
            Some("peer.clock_sample") => clock::validate_clock(true, value),
            Some("peer.work_clock") => work_clock::validate(false, value),
            Some("peer.work_clock_sample") => work_clock::validate(true, value),
            _ => Err("unknown peering method".into()),
        },
        other => Err(format!("unknown peering rule `{other}`")),
    }
}

pub fn peer_failure(correlation_id: &str, code: &str, retryable: bool) -> Value {
    json!({
        "method": "peer.failure",
        "correlation_id": correlation_id,
        "error": {
            "code": code,
            "message": code,
            "retryable": retryable
        }
    })
}

pub fn peer_enrolled(correlation_id: &str) -> Value {
    json!({
        "method": "peer.enrolled",
        "correlation_id": correlation_id,
        "selection": {"version": PEERING_VERSION}
    })
}

pub fn peer_accepted(correlation_id: &str) -> Value {
    json!({
        "method": "peer.accepted",
        "correlation_id": correlation_id
    })
}

/// Authenticated transport context for an incoming peering stream.
#[derive(Clone, Debug)]
pub struct PeeringContext {
    pub peer: EndpointId,
    pub local: EndpointId,
    pub mutual_enrolled: bool,
    pub received_at: Instant,
}

/// Handler implemented by a router serving `coglet/peering/0`.
pub trait PeeringHandler: Send + Sync + 'static {
    /// Opt-in 0.3 exact original-emission observations. A generic current-clock
    /// callback must never be promoted into request provenance.
    fn supports_work_clock(&self) -> bool {
        false
    }

    /// Resolve the complete immutable binding against ONE committed request
    /// actually emitted by the original live native runtime. The native owner
    /// must also authorize this peer and current exact route before disclosure.
    fn handle_work_clock<'a>(
        &'a self,
        _binding: PeeringBinding,
        _coglet: &'a str,
        _request: &'a str,
        _binding_sha256: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<PeerClockSample, TransportError>> + Send + 'a>> {
        Box::pin(async { Err(err("original Work clock unavailable")) })
    }

    /// Explicit opt-in to peering 0.2. Existing handlers keep 0.1 and never
    /// expose clock metadata. Enrollment authorization remains handle_enroll.
    fn supports_clock(&self) -> bool {
        false
    }

    /// Native owner must sample its ACTUAL retained runtime source. A caller's
    /// timestamp/configuration is not evidence. The exact live connection is
    /// supplied for joining the owner's current peer/Authority checks.
    fn handle_clock<'a>(
        &'a self,
        _binding: PeeringBinding,
        _coglet: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<PeerClockSample, TransportError>> + Send + 'a>> {
        Box::pin(async { Err(err("runtime clock unavailable")) })
    }

    fn handle_enroll<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>>;

    fn handle_route<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>>;
}

/// Per-poll authority/deadline fence for ONE outbound `peer.route` exchange.
///
/// `PeeringSession::route_fenced` calls [`RouteFence::permit`] synchronously
/// immediately before EVERY poll of the transport future (including the polls
/// that open the stream and write the request), and again whenever the
/// `recheck` timer fires while the transport is `Pending` (flow-control or
/// reply wait). Any refusal drops the transport future, which resets the stream
/// with QUIC application code 1 (`StreamGuard`), before the refusal is returned.
///
/// `permit` runs on the reactor: it MUST NOT block (no SQL, no mutex that can be
/// held across I/O). Implementations read a lease maintained by an off-reactor
/// monitor plus a trusted clock sample. A refusal must be sticky.
pub trait RouteFence: Send + Sync + 'static {
    fn permit(&self) -> Result<(), TransportError>;
    /// Maximum time the transport may stay `Pending` without a fence sample.
    fn recheck(&self) -> Duration;
}

/// Reset any abandoned peering stream with QUIC application code 1.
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

type EnrollHistory = Arc<Mutex<HashMap<String, (Vec<u8>, Value)>>>;

/// Authenticated bidirectional peering session on `coglet/peering/0`.
///
/// Tracks enrollment independently in both directions (`inbound_enrolled` and
/// `outbound_enrolled`). Neither direction alone enables routing, and
/// `revoke()` immediately fences existing and future streams.
#[derive(Clone)]
pub struct PeeringSession {
    connection: Connection,
    local: EndpointId,
    inbound_enrolled: Arc<AtomicU8>,
    outbound_enrolled: Arc<AtomicU8>,
    revoked: Arc<AtomicBool>,
    enroll_history: EnrollHistory,
    enroll_serial: Arc<tokio::sync::Mutex<()>>,
    // Independent of inbound authorization: bilateral enrollment must not
    // deadlock by holding the same mutex while waiting for each other's reply.
    outbound_enroll_inflight: Arc<tokio::sync::Mutex<()>>,
}

impl PeeringSession {
    pub fn new(connection: Connection, local: EndpointId) -> Result<Self, TransportError> {
        if connection.alpn() != PEERING_ALPN {
            return Err(err("wrong peering ALPN"));
        }
        connection.set_max_concurrent_bi_streams(16u32.into());
        Ok(Self {
            connection,
            local,
            inbound_enrolled: Arc::new(AtomicU8::new(0)),
            outbound_enrolled: Arc::new(AtomicU8::new(0)),
            revoked: Arc::new(AtomicBool::new(false)),
            enroll_history: Arc::new(Mutex::new(HashMap::new())),
            enroll_serial: Arc::new(tokio::sync::Mutex::new(())),
            outbound_enroll_inflight: Arc::new(tokio::sync::Mutex::new(())),
        })
    }

    pub fn peer(&self) -> EndpointId {
        self.connection.remote_id()
    }

    pub fn local(&self) -> EndpointId {
        self.local
    }

    pub fn is_mutually_enrolled(&self) -> bool {
        !self.revoked.load(Ordering::Acquire)
            && self.connection.close_reason().is_none()
            && self.inbound_enrolled.load(Ordering::Acquire) != 0
            && self.outbound_enrolled.load(Ordering::Acquire) != 0
    }

    /// Immediately fence this session and close its QUIC connection.
    pub fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
        self.inbound_enrolled.store(0, Ordering::Release);
        self.outbound_enrolled.store(0, Ordering::Release);
        self.connection.close(1u32.into(), b"peering revoked");
    }

    /// Send `peer.enroll` and verify `peer.enrolled` (`0.1`) before marking
    /// the outbound direction enrolled. Installs no grants.
    pub async fn enroll(&self, request: Value) -> Result<Value, TransportError> {
        let _outbound = self.outbound_enroll_inflight.lock().await;
        if self.revoked.load(Ordering::Acquire) {
            return Err(err("peering session revoked"));
        }
        validate_peering("peer-enroll", &request).map_err(err)?;
        let expected_sender = format!("hub:{}", self.local);
        let expected_receiver = format!("hub:{}", self.peer());
        if request["sender"] != expected_sender
            || request["receiver"] != expected_receiver
            || request["sender"] == request["receiver"]
        {
            return Err(err("peer.enroll identity mismatch"));
        }
        let reply = self.exchange(&request).await?;
        match reply["method"].as_str() {
            Some("peer.enrolled") => {
                validate_peering("peer-enrolled", &reply).map_err(err)?;
                if reply["correlation_id"] != request["correlation_id"] {
                    return Err(err("peer.enrolled correlation mismatch"));
                }
                let version = clock::selected_version(&request, &reply)?;
                clock::pin_version(&self.outbound_enrolled, version)?;
                Ok(reply)
            }
            Some("peer.failure") => {
                validate_peering("peer-failure", &reply).map_err(err)?;
                if reply["correlation_id"] != request["correlation_id"] {
                    return Err(err("peer.failure correlation mismatch"));
                }
                Ok(reply)
            }
            _ => Err(err("unexpected reply to peer.enroll")),
        }
    }

    /// Send one `peer.route` request after mutual enrollment. Fails closed if
    /// mutual enrollment has not completed or the session has been revoked.
    pub async fn route(&self, request: Value) -> Result<Value, TransportError> {
        self.route_with(request, None).await
    }

    /// Like [`route`](Self::route) but every transport poll is first gated by
    /// `fence`, and a refusal resets the stream (code 1) before returning. A
    /// refusal after the first permitted poll leaves the remote effect UNKNOWN;
    /// the caller must record it as such and never assume the request was lost.
    pub async fn route_fenced(
        &self,
        request: Value,
        fence: Arc<dyn RouteFence>,
    ) -> Result<Value, TransportError> {
        self.route_with(request, Some(fence)).await
    }

    async fn route_with(
        &self,
        request: Value,
        fence: Option<Arc<dyn RouteFence>>,
    ) -> Result<Value, TransportError> {
        if !self.is_mutually_enrolled() {
            return Err(err("peering session is not mutually enrolled"));
        }
        validate_peering("peer-route", &request).map_err(err)?;
        let reply = self.exchange_with(&request, fence.as_ref()).await?;
        match reply["method"].as_str() {
            Some("peer.accepted") => {
                validate_peering("peer-accepted", &reply).map_err(err)?;
                if reply["correlation_id"] != request["correlation_id"] {
                    return Err(err("peer.accepted correlation mismatch"));
                }
                Ok(reply)
            }
            Some("peer.failure") => {
                validate_peering("peer-failure", &reply).map_err(err)?;
                if reply["correlation_id"] != request["correlation_id"] {
                    return Err(err("peer.failure correlation mismatch"));
                }
                Ok(reply)
            }
            _ => Err(err("unexpected reply to peer.route")),
        }
    }

    /// Low-level framed request-reply exchange used by `enroll` and `route`.
    async fn exchange(&self, request: &Value) -> Result<Value, TransportError> {
        self.exchange_with(request, None).await
    }

    async fn exchange_with(
        &self,
        request: &Value,
        fence: Option<&Arc<dyn RouteFence>>,
    ) -> Result<Value, TransportError> {
        let Some(fence) = fence else {
            return timeout(DEFAULT_STREAM_TIMEOUT, self.exchange_io(request))
                .await
                .map_err(err)?;
        };
        let mut io = Some(Box::pin(self.exchange_io(request)));
        let mut tick = Box::pin(tokio::time::sleep(fence.recheck()));
        timeout(
            DEFAULT_STREAM_TIMEOUT,
            std::future::poll_fn(|cx| {
                if io.is_none() {
                    return std::task::Poll::Ready(Err(err("peering route fenced")));
                }
                let gate = if self.is_mutually_enrolled() {
                    fence.permit()
                } else {
                    Err(err("peering session revoked"))
                };
                if let Err(e) = gate {
                    // Dropping the I/O future drops its StreamGuard: reset(1)/stop(1).
                    io = None;
                    return std::task::Poll::Ready(Err(e));
                }
                if let std::task::Poll::Ready(r) = io.as_mut().expect("checked").as_mut().poll(cx) {
                    io = None;
                    return std::task::Poll::Ready(r);
                }
                while tick.as_mut().poll(cx).is_ready() {
                    tick.as_mut().reset(Instant::now() + fence.recheck());
                }
                std::task::Poll::Pending
            }),
        )
        .await
        .map_err(err)?
    }

    async fn exchange_io(&self, request: &Value) -> Result<Value, TransportError> {
        let (send, recv) = self.connection.open_bi().await.map_err(err)?;
        let mut streams = StreamGuard::new(send, recv);
        write_frame(&mut streams.send, request).await.map_err(err)?;
        streams.send.finish().map_err(err)?;
        let reply = read_frame(&mut streams.recv).await.map_err(err)?;
        let mut extra = [0u8; 1];
        if tokio::io::AsyncReadExt::read(&mut streams.recv, &mut extra)
            .await
            .map_err(err)?
            != 0
        {
            return Err(err("trailing bytes after peering reply"));
        }
        streams.completed = true;
        Ok(reply)
    }

    /// Serve incoming `peer.enroll` and `peer.route` streams on this connection.
    pub async fn serve(self, handler: Arc<dyn PeeringHandler>) -> Result<(), TransportError> {
        let _serving = binding::ServingBinding(self.clone());
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            while tasks.try_join_next().is_some() {}
            tokio::select! {
                next = self.connection.accept_bi() => {
                    let (send, recv) = next.map_err(err)?;
                    let streams = StreamGuard::new(send, recv);
                    let session = self.clone();
                    let handler = handler.clone();
                    tasks.spawn(async move { session.respond(streams, handler).await });
                }
                _ = tasks.join_next(), if !tasks.is_empty() => {}
            }
        }
    }

    async fn respond(&self, mut streams: StreamGuard, handler: Arc<dyn PeeringHandler>) {
        let result: Result<(), TransportError> = async {
            let request = timeout(Duration::from_secs(2), read_frame(&mut streams.recv))
                .await
                .map_err(err)?
                .map_err(err)?;
            let received_at = Instant::now();
            // Trailing bytes after the single request frame reset with code 1.
            let mut extra = [0u8; 1];
            if tokio::io::AsyncReadExt::read(&mut streams.recv, &mut extra)
                .await
                .map_err(err)?
                != 0
            {
                return Err(err("trailing bytes in peering request"));
            }
            validate_peering("peering", &request).map_err(err)?;
            let corr = request["correlation_id"]
                .as_str()
                .ok_or_else(|| err("missing correlation_id"))?
                .to_owned();
            let method = request["method"]
                .as_str()
                .ok_or_else(|| err("missing method"))?
                .to_owned();
            // QUIC orders bytes within a stream, not across streams. A peer
            // may have processed our inbound selection and issue its first
            // application request before our outbound enroll reads its reply.
            // Wait only for an already in-flight outbound enrollment, bounded
            // independently of its I/O timeout. Acquiring an idle mutex is an
            // immediate no-op and never starts enrollment or grants authority.
            if matches!(
                method.as_str(),
                "peer.route" | "peer.clock" | "peer.work_clock"
            ) && self.inbound_enrolled.load(Ordering::Acquire) != 0
                && self.outbound_enrolled.load(Ordering::Acquire) == 0
            {
                let _ = timeout(Duration::from_secs(2), self.outbound_enroll_inflight.lock()).await;
            }
            // Recheck revocation, mutual selection and method-specific version
            // AFTER the wait, including timeout/cancel/failed enrollment.
            let reply = if self.revoked.load(Ordering::Acquire) {
                peer_failure(&corr, "unauthenticated", false)
            } else {
                match method.as_str() {
                    "peer.enroll" => {
                        self.handle_enroll_frame(request, received_at, &handler)
                            .await?
                    }
                    "peer.clock" => self.respond_clock(&request, &handler).await?,
                    "peer.work_clock" => self.respond_work_clock(&request, &handler).await?,
                    "peer.route" => {
                        if !self.is_mutually_enrolled() {
                            peer_failure(&corr, "unauthenticated", false)
                        } else {
                            let ctx = PeeringContext {
                                peer: self.peer(),
                                local: self.local,
                                mutual_enrolled: true,
                                received_at,
                            };
                            let reply = handler.handle_route(ctx, request).await;
                            match reply["method"].as_str() {
                                Some("peer.accepted") => {
                                    validate_peering("peer-accepted", &reply).map_err(err)?
                                }
                                Some("peer.failure") => {
                                    validate_peering("peer-failure", &reply).map_err(err)?
                                }
                                _ => return Err(err("handler returned invalid route reply")),
                            }
                            if reply["correlation_id"] != corr {
                                return Err(err("handler route reply correlation mismatch"));
                            }
                            reply
                        }
                    }
                    _ => return Err(err("unexpected inbound peering frame type")),
                }
            };
            write_frame(&mut streams.send, &reply).await.map_err(err)?;
            streams.send.finish().map_err(err)?;
            Ok(())
        }
        .await;
        if result.is_ok() {
            streams.completed = true;
        }
    }

    async fn handle_enroll_frame(
        &self,
        request: Value,
        received_at: Instant,
        handler: &Arc<dyn PeeringHandler>,
    ) -> Result<Value, TransportError> {
        // Serialize the authorization/history join without blocking the reactor
        // or holding a std mutex over an await. Concurrent identical or conflicting
        // correlations cannot both miss the retained reply before authorization.
        let _serial = self.enroll_serial.lock().await;
        let corr = request["correlation_id"].as_str().unwrap().to_owned();
        let canonical = encode(&request).map_err(err)?;
        // Identical correlation_id retries return exact saved reply without
        // changing version selection; conflicting reuse returns conflict.
        if let Some((old_bytes, old_reply)) = self
            .enroll_history
            .lock()
            .map_err(|_| err("enroll history lock poisoned"))?
            .get(&corr)
            .cloned()
        {
            return if old_bytes == canonical {
                Ok(old_reply)
            } else {
                Ok(peer_failure(&corr, "conflict", false))
            };
        }
        let expected_sender = format!("hub:{}", self.peer());
        let expected_receiver = format!("hub:{}", self.local);
        if request["sender"] != expected_sender
            || request["receiver"] != expected_receiver
            || request["sender"] == request["receiver"]
        {
            return Ok(peer_failure(&corr, "unauthenticated", false));
        }
        let supports_01 = request["offer"]["versions"]
            .as_array()
            .is_some_and(|versions| versions.iter().any(|v| v == PEERING_VERSION));
        let supports_02 = handler.supports_clock()
            && request["offer"]["versions"]
                .as_array()
                .is_some_and(|v| v.iter().any(|v| v == "0.2"));
        let supports_03 = handler.supports_work_clock()
            && request["offer"]["versions"]
                .as_array()
                .is_some_and(|v| v.iter().any(|v| v == "0.3"));
        if !supports_01 && !supports_02 && !supports_03 {
            return Ok(peer_failure(&corr, "unsupported_version", false));
        }
        let ctx = PeeringContext {
            peer: self.peer(),
            local: self.local,
            mutual_enrolled: self.is_mutually_enrolled(),
            received_at,
        };
        let mut reply = handler.handle_enroll(ctx, request).await;
        match reply["method"].as_str() {
            Some("peer.enrolled") => {
                validate_peering("peer-enrolled", &reply).map_err(err)?;
                if reply["correlation_id"] != corr
                    || reply["selection"]["version"] != PEERING_VERSION
                {
                    return Err(err("handler returned invalid peer.enrolled"));
                }
                if supports_03 {
                    reply["selection"]["version"] = json!("0.3");
                } else if supports_02 {
                    reply["selection"]["version"] = json!("0.2");
                }
                clock::pin_version(
                    &self.inbound_enrolled,
                    if supports_03 {
                        3
                    } else if supports_02 {
                        2
                    } else {
                        1
                    },
                )?;
            }
            Some("peer.failure") => {
                validate_peering("peer-failure", &reply).map_err(err)?;
                if reply["correlation_id"] != corr {
                    return Err(err("handler returned invalid peer.failure"));
                }
            }
            _ => return Err(err("handler returned unexpected enroll reply")),
        }
        let mut history = self
            .enroll_history
            .lock()
            .map_err(|_| err("enroll history lock poisoned"))?;
        if history.len() < 256 {
            history.insert(corr, (canonical, reply.clone()));
        }
        Ok(reply)
    }
}
