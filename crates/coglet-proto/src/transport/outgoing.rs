//! Session setup, negotiation and outgoing operations.
use super::*;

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

    /// Close the underlying QUIC connection (e.g. on peer revocation).
    pub fn close(&self, code: u32, reason: &[u8]) {
        self.connection.close(code.into(), reason);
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
            v @ 20..=23 => Some(version_name(v)),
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
    pub(super) async fn upload<B: tokio::io::AsyncRead + Unpin>(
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
    pub(super) async fn upload_rejection(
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
    pub(super) fn check_reply(&self, request: &Value, reply: &Value) -> Result<(), TransportError> {
        if request["method"] == "hub.browser_work" && reply["type"] == "reply" {
            return crate::browser_poll_wire::check_reply(request, reply);
        }
        if request["method"] == crate::rpc::METHOD && reply["type"] == "reply" {
            return crate::rpc::check_reply(request, reply);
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
            "device.register" => "device-register-result",
            "device.command" => "device-command-result",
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
    pub(super) fn offered_version(&self, request: &Value) -> Option<u8> {
        let offers = request["params"]["offer"]["versions"].as_array()?;
        let selected = self.selected.load(Ordering::Acquire);
        if selected != 0 {
            return (offers.len() == 1 && offers[0] == version_name(selected)).then_some(selected);
        }
        [23, 22, 21, 20]
            .into_iter()
            .find(|v| offers.contains(&json!(version_name(*v))))
    }
    pub(super) fn validate_request(&self, request: &Value) -> Result<(), TransportError> {
        if request["method"] == "hub.browser_work" {
            crate::browser_poll_wire::check_request(request)
        } else if request["method"] == crate::rpc::METHOD {
            crate::rpc::check_request(request)
        } else if request["method"] == "hub.install" {
            crate::signing::validate_install_request(request, (self.clock)()).map_err(error)
        } else if request["method"] == crate::provision::METHOD {
            crate::provision::validate_provision_request(request, (self.clock)()).map_err(error)
        } else {
            validate("hub-request", request)
        }
    }
    pub(super) fn canonical_request(&self, mut request: Value) -> Result<Value, TransportError> {
        if let Some(method) = request["method"].as_str() {
            let canonical =
                crate::manage_names::canonical_method(method, (self.clock)()).map_err(error)?;
            if canonical != method {
                request["method"] = json!(canonical);
            }
        }
        Ok(request)
    }

    pub(super) fn select(&self, reply: &Value) -> Result<(), TransportError> {
        let selected = match reply["result"]["selection"]["version"].as_str() {
            Some("2.0") => 20,
            Some("2.1") => 21,
            Some("2.2") => 22,
            Some("2.3") => 23,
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
}
