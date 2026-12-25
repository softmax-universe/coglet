//! Native observations, never synthetic guest events. All results stay scoped to
//! the requesting coglet; correlation tombstones fence late replies and ID reuse.
use super::*;

pub(crate) struct PendingRead {
    pub coglet: String,
    pub operation: String,
    pub args: Value,
    pub deadline: u64,
    pub epoch: u64,
}

impl SurfaceSession {
    /// Bounded local diagnostics for trusted native supervision, not guest or
    /// wire data. Retains at most SURFACE_QUEUE entries, including after close.
    /// Adapter FIFO depth is null because it is not observable here.
    pub fn read_expiry_diagnostics(&self) -> impl Iterator<Item = &Value> {
        self.read_expiry_diagnostics.iter()
    }

    pub(crate) fn pump_supervisor_reads(&mut self, now: u64) -> Result<()> {
        let Some(service) = self.service.clone() else {
            return Ok(());
        };
        let requests = service
            .lock()
            .map_err(|_| "runtime service poisoned")?
            .pending_supervisor_reads(self.surface());
        for request in requests {
            if self
                .authorize(&request.coglet, &request.operation, "read", now)
                .is_err()
            {
                continue;
            }
            let deadline = now
                .checked_add(request.timeout_us)
                .ok_or("supervisor read deadline overflow")?;
            // Queue locally, commit original intent before the transport can pop bytes.
            self.request_read(
                &request.coglet,
                &request.operation,
                request.args,
                &request.correlation_id,
                deadline,
                now,
            )?;
            let persisted = service
                .lock()
                .map_err(|_| "runtime service poisoned")?
                .mark_supervisor_read_attempted(&request.correlation_id);
            if let Err(error) = persisted {
                self.disconnect();
                return Err(error);
            }
        }
        Ok(())
    }

    pub(crate) fn collects_heard(&self) -> bool {
        self.operations
            .get("speech.heard")
            .is_some_and(|v| v.contains("read"))
    }
    pub(crate) fn authorize_heard(&self, coglet: &str, now: u64) -> Result<()> {
        self.authorize(coglet, "speech.heard", "read", now)
    }
    /// Queue one native, side-effect-free observation. `deadline` is in the
    /// runtime epoch; only the outgoing envelope is translated to surface time.
    pub fn request_read(
        &mut self,
        coglet: &str,
        operation: &str,
        args: Value,
        correlation: &str,
        deadline: u64,
        now: u64,
    ) -> Result<()> {
        self.authorize(coglet, operation, "read", now)?;
        if let Some(service) = &self.service
            && service
                .lock()
                .map_err(|_| "runtime service poisoned")?
                .surface_epoch(self.surface())
                != self.epoch
        {
            return Err("stale surface grant epoch".into());
        }
        self.catalog.check(operation, "read", false, &args)?;
        if operation == "speech.heard" {
            let service = self
                .service
                .as_ref()
                .ok_or("heard read requires durable item ownership")?;
            service
                .lock()
                .map_err(|_| "runtime service poisoned")?
                .check_heard_owner(
                    self,
                    coglet,
                    args["item"].as_str().ok_or("missing heard item")?,
                )?;
        }
        let remaining = deadline
            .checked_sub(now)
            .filter(|v| *v > 0)
            .ok_or("deadline_exceeded")?;
        if remaining > 60_000_000 {
            return Err("invalid_argument: deadline exceeds 60 seconds".into());
        }
        if self.read_ids.contains(correlation) {
            return Err("conflict: read correlation ID reused".into());
        }
        // Include unconsumed results: a slow caller cannot create an unbounded
        // completion queue. Bound tombstones separately, never evict live IDs.
        if self.read_ids.len() >= 4096
            || self.reads.len() + self.read_results.len() >= SURFACE_QUEUE
            || self.output.len() >= SURFACE_QUEUE
        {
            return Err("resource_exhausted: native read queue full".into());
        }
        let mapped = self
            .surface_now(now)?
            .checked_add(remaining)
            .ok_or("deadline overflow")?;
        #[cfg(unix)]
        let native_grant = if self.is_native_mcp() {
            let mut grant = self.native_frame_grant(coglet, now)?;
            grant.until = grant.until.min(deadline);
            Some(grant)
        } else {
            None
        };
        self.enqueue(json!({"type":"read","body":{"coglet":coglet,
            "capability":operation,"args":args,"grant_epoch":self.epoch,
            "deadline":mapped,"correlation_id":correlation}}))?;
        #[cfg(unix)]
        if let Some(frame) = self.output.back_mut() {
            frame.native_grant = native_grant;
        }
        self.read_ids.insert(correlation.to_owned());
        self.reads.insert(
            correlation.to_owned(),
            PendingRead {
                coglet: coglet.to_owned(),
                operation: operation.to_owned(),
                args,
                deadline,
                epoch: self.epoch,
            },
        );
        Ok(())
    }

    /// Trusted native caller supplies its coglet identity; no other caller's
    /// completion is dequeued. This is not a guest ABI import.
    pub fn take_read_result(&mut self, coglet: &str, now: u64) -> Option<Value> {
        self.expire_reads(now);
        let index = self
            .read_results
            .iter()
            .position(|(owner, _)| owner == coglet)?;
        self.read_results.remove(index).map(|(_, result)| {
            self.read_result_authority
                .remove(result["correlation_id"].as_str().unwrap());
            result
        })
    }

    pub(super) fn expire_reads(&mut self, now: u64) {
        let stale = self.service.as_ref().is_some_and(|service| {
            service
                .lock()
                .map(|service| service.surface_epoch(self.surface()) != self.epoch)
                .unwrap_or(true)
        });
        let expired: Vec<_> = self
            .reads
            .iter()
            .filter_map(|(id, read)| {
                #[cfg(feature = "native-engine")]
                if self.guest_reads.contains_key(id) {
                    return None;
                }
                let denied = stale
                    || read.epoch != self.epoch
                    || self
                        .authorize(&read.coglet, &read.operation, "read", now)
                        .is_err();
                (now >= read.deadline || denied).then(|| {
                    (
                        id.clone(),
                        if now >= read.deadline {
                            "deadline_exceeded"
                        } else {
                            "permission_denied"
                        },
                    )
                })
            })
            .collect();
        for (id, code) in expired {
            self.heard_reads.remove(&id);
            let read = self.reads.remove(&id).unwrap();
            if now >= read.deadline {
                // The adapter's outgoing FIFO is outside this synchronous
                // boundary. Unknown is NOT a measured zero. IDs were validated
                // by enqueue; never include private args/text/frame bytes.
                let diagnostic = json!({"event":"surface.read_expired",
                    "read_id":id,"issued_deadline":read.deadline,"expiry_tick":now,
                    "queued_inbound_frames_ahead":null});
                // Native C callers must not unwind if their stderr sink closes.
                use std::io::Write;
                if self.read_expiry_stderr {
                    let _ = writeln!(std::io::stderr().lock(), "{diagnostic}");
                }
                if self.read_expiry_diagnostics.len() == SURFACE_QUEUE {
                    self.read_expiry_diagnostics.pop_front();
                }
                self.read_expiry_diagnostics.push_back(diagnostic);
            }
            self.remove_queued_read(&id);
            // Keep the durable heard_pending fence: expiry is not a heard
            // observation and must neither release reasoning nor invent history.
            // Do not disconnect/purge before the native caller can consume this.
            self.read_results.push_back((read.coglet.clone(), json!({"correlation_id":id,
                "ok":false,"error":{"code":code,"message":"Native read expired or revoked","retryable":false}})));
            if code == "deadline_exceeded" {
                // Revocation must also fence an unconsumed negative completion.
                self.read_result_authority.insert(id, read);
            }
        }
        // A revoked owner must not receive already queued private results.
        let revoked: Vec<_> = self
            .read_result_authority
            .iter()
            .filter_map(|(id, read)| {
                (stale
                    || read.epoch != self.epoch
                    || self
                        .authorize(&read.coglet, &read.operation, "read", now)
                        .is_err())
                .then_some(id.clone())
            })
            .collect();
        for id in revoked {
            self.read_result_authority.remove(&id);
            self.read_results
                .retain(|(_, result)| result["correlation_id"] != id);
        }
    }

    fn remove_queued_read(&mut self, id: &str) {
        self.output.retain(|raw| {
            let decoded: Result<Value> =
                crate::profile_codec::decode(self.wire.rule("surface-message"), &raw.bytes)
                    .and_then(|v| v.deserialized().map_err(|e| e.to_string()));
            !decoded.is_ok_and(|v| v["type"] == "read" && v["body"]["correlation_id"] == id)
        });
    }

    pub(super) fn receive_read_reply(&mut self, body: &Value, now: u64) -> Result<()> {
        self.expire_reads(now);
        let id = body["correlation_id"]
            .as_str()
            .ok_or("missing read correlation")?;
        // Before any path below can expose the value.
        if body["ok"] == true
            && let Some(read) = self.reads.get(id)
            && let Some(service) = &self.service
        {
            service
                .lock()
                .map_err(|_| "runtime service poisoned")?
                .taint_observation(&read.operation);
        }
        #[cfg(feature = "native-engine")]
        if let Some((read_id, _)) = self.guest_reads.get(id) {
            let service = self.service.clone().ok_or("no guest read coordinator")?;
            service
                .lock()
                .map_err(|_| "runtime service poisoned")?
                .publish_guest_read(self, read_id, body, now)?;
            self.guest_reads.remove(id);
            self.reads.remove(id);
            self.remove_queued_read(id);
            return Ok(());
        }
        let Some(read) = self.reads.get(id) else {
            return if self.read_ids.contains(id) {
                Ok(())
            } else {
                Err("unknown read correlation".into())
            };
        };
        self.authorize(&read.coglet, &read.operation, "read", now)?;
        if body["ok"] == true {
            self.catalog
                .check(&read.operation, "read", true, &body["value"])?;
            if read.operation == "speech.heard" && body["value"]["item"] != read.args["item"] {
                return Err("heard read returned another item".into());
            }
            if read.operation == "speech.heard"
                && body["value"]["text"]
                    .as_str()
                    .is_some_and(|s| s.len() > 16_384)
            {
                return Err("heard text exceeds UTF-8 byte limit".into());
            }
        }
        if self.heard_reads.contains(id) {
            if body["ok"] != true {
                return Err("owner heard observation unavailable".into());
            }
            let service = self.service.clone().ok_or("no heard coordinator")?;
            service
                .lock()
                .map_err(|_| "runtime service poisoned")?
                .record_heard_read(
                    self,
                    id,
                    &body["value"],
                    body["snapshot"].as_u64().ok_or("missing read snapshot")?,
                    now,
                )?;
            self.heard_reads.remove(id);
            self.reads.remove(id);
            return Ok(());
        }
        #[cfg(all(test, unix))]
        if let Some(hook) = self.test_before_native_receipt.take() {
            hook();
        }
        if let Some(service) = &self.service {
            service
                .lock()
                .map_err(|_| "runtime service poisoned")?
                .record_supervisor_read(self, read, body, now)?;
        }
        let read = self.reads.remove(id).unwrap();
        self.read_results
            .push_back((read.coglet.clone(), body.clone()));
        self.read_result_authority.insert(id.to_owned(), read);
        Ok(())
    }
}

#[cfg(feature = "native-engine")]
impl SurfaceSession {
    pub(crate) fn has_guest_read_grant(&self) -> bool {
        !self.grants.is_empty() || self.killed
    }

    pub(crate) fn guest_read_output_enabled(&self) -> bool {
        self.check_transport_authority().is_ok()
            && self.gate.as_ref().is_none_or(|gate| gate.is_open())
    }

    pub(super) fn guest_read_frame_allowed(&self, frame: &[u8]) -> bool {
        self.with_guest_read_publication(frame, false, |_, _| ())
            .is_ok_and(|result| result.is_some())
    }

    /// Keep the coordinator locked until the bounded exposure returns. The
    /// exclusive session borrow also stabilizes the connection's grant/source.
    /// The callback must only send/copy already encoded bytes.
    pub(crate) fn with_guest_read_publication<T>(
        &self,
        frame: &[u8],
        wait_for_service: bool,
        expose: impl FnOnce(bool, Option<&crate::RuntimeService>) -> T,
    ) -> Result<Option<T>> {
        if self.guest_reads.is_empty() {
            return Ok(Some(expose(false, None)));
        }
        let message: Value = coglet_types::decode_profile(frame)?
            .deserialized()
            .map_err(|_| "invalid queued surface frame")?;
        if message["type"] != "read" {
            return Ok(Some(expose(false, None)));
        }
        let correlation = message["body"]["correlation_id"]
            .as_str()
            .ok_or("missing correlation")?;
        let Some((_, pending)) = self.guest_reads.get(correlation) else {
            return Ok(Some(expose(false, None)));
        };
        let request = pending.request()?;
        let coordinator = self.service.as_ref().ok_or("missing read coordinator")?;
        let service = if wait_for_service {
            coordinator.lock().map_err(|_| "runtime service poisoned")?
        } else {
            match coordinator.try_lock() {
                Ok(service) => service,
                Err(std::sync::TryLockError::WouldBlock) => return Ok(None),
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err("runtime service poisoned".into());
                }
            }
        };
        let now = service.read_publication_now(self.runtime_clock)?;
        if service
            .guest_read_failure(self, pending, &request, now)?
            .is_some()
        {
            return Ok(None);
        }
        let Some(current) = self.execution_source(&pending.source.pin.coglet, now)? else {
            return Ok(None);
        };
        // The atomic lease/gate observations are the release decision. Sample
        // time afterwards to conservatively bound expiry at that decision.
        let live = current.live.load(std::sync::atomic::Ordering::SeqCst);
        let enabled = self.guest_read_output_enabled();
        let publication = service.read_publication_now(now)?;
        if !live
            || !enabled
            || publication
                >= request
                    .deadline
                    .min(pending.source.expires)
                    .min(current.until)
        {
            return Ok(None);
        }
        let result = expose(true, Some(&service));
        drop(service);
        Ok(Some(result))
    }

    pub(super) fn prune_guest_read_output(&mut self, entry: u64) -> Result<()> {
        if self.guest_reads.is_empty() {
            return Ok(());
        }
        let service = self.service.clone().ok_or("no guest read coordinator")?;
        let service = service.lock().map_err(|_| "runtime service poisoned")?;
        let now = service.read_publication_now(entry)?;
        let mut revoked = Vec::new();
        for (correlation, (_, pending)) in &self.guest_reads {
            if service
                .guest_read_failure(self, pending, &pending.request()?, now)?
                .is_some()
            {
                revoked.push(correlation.clone());
            }
        }
        drop(service);
        for correlation in revoked {
            self.remove_queued_read(&correlation);
            self.guest_reads.remove(&correlation);
            self.reads.remove(&correlation);
        }
        Ok(())
    }

    pub(super) fn pump_guest_reads(&mut self, entry: u64) -> Result<()> {
        use crate::guest_read::{Attempt, failure, request_args};
        let Some(service) = self.service.clone() else {
            return Ok(());
        };
        let requests = {
            let mut guard = service.lock().map_err(|_| "runtime service poisoned")?;
            if !guard.has_pending_guest_reads() {
                return Ok(());
            }
            let now = guard.read_publication_now(entry)?;
            guard.sweep_guest_reads(self, now)?;
            guard.pending_guest_reads(self.surface())
        };
        for (id, pending) in requests {
            if self.reads.len() + self.read_results.len() >= SURFACE_QUEUE
                || self.output.len() >= SURFACE_QUEUE
            {
                break;
            }
            let request = pending.request()?;
            let now = {
                let guard = service.lock().map_err(|_| "runtime service poisoned")?;
                let now = guard.read_publication_now(entry)?;
                if guard
                    .guest_read_failure(self, &pending, &request, now)?
                    .is_some()
                {
                    continue;
                }
                now
            };
            let args = request_args(&request)?;
            let correlation = &request.correlation_id;
            let deadline = request.deadline.min(pending.source.expires);
            if self
                .catalog
                .check(&request.capability, "read", false, &args)
                .is_err()
                || self.read_ids.contains(correlation)
                || deadline.saturating_sub(now) > 60_000_000
            {
                let result = service
                    .lock()
                    .map_err(|_| "runtime service poisoned")?
                    .guest_read_terminal(&id, failure(&json!(id), "invalid_argument"), now);
                match result {
                    Err(error) if error == OBSERVATION_BACKPRESSURE => break,
                    other => other?,
                }
                continue;
            }
            if self.read_ids.len() >= 4096 {
                // Lifetime transport tombstones cannot be evicted or borrowed
                // by a staged guest read. Complete negatively rather than
                // leaving every future request to stall until its deadline.
                let result = service
                    .lock()
                    .map_err(|_| "runtime service poisoned")?
                    .guest_read_terminal(&id, failure(&json!(id), "unavailable"), now);
                match result {
                    Err(error) if error == OBSERVATION_BACKPRESSURE => break,
                    other => other?,
                }
                continue;
            }
            if self
                .request_read(
                    &pending.source.pin.coglet,
                    &request.capability,
                    args,
                    correlation,
                    deadline,
                    now,
                )
                .is_err()
            {
                // The grant may have changed between the service check and
                // native preparation. Nothing was exposed or persisted.
                continue;
            }
            let attempt = Attempt {
                frame: hex::encode(
                    &self
                        .output
                        .back()
                        .ok_or("missing prepared read frame")?
                        .bytes,
                ),
                sent_at: now,
                surface_at: self.surface_now(now)?,
                wire_profile: self.wire,
            };
            let saved = service
                .lock()
                .map_err(|_| "runtime service poisoned")?
                .persist_guest_read_attempt(self, &id, attempt, self.execution_live.clone());
            match saved {
                Ok(true) => {
                    self.guest_reads.insert(correlation.clone(), (id, pending));
                }
                result => {
                    self.remove_queued_read(correlation);
                    self.reads.remove(correlation);
                    self.read_ids.remove(correlation);
                    result?;
                }
            }
        }
        self.prune_guest_read_output(entry)
    }
}
