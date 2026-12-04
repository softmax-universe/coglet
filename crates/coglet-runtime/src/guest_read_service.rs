//! Live guest read custody. The runtime ledger is derived from the immutable
//! journal. Attempted transport bindings are metadata in that same WAL.
use super::*;
use crate::{SurfaceSession, guest_read::*};
use coglet_types::staged_read::Request;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

impl RuntimeService {
    fn effective_guest_reads(&self) -> &Ledger {
        &self
            .state
            .staged_boundary
            .as_ref()
            .map_or(&self.state.runtime, |s| &s.runtime)
            .reads
    }

    pub(crate) fn has_pending_guest_reads(&self) -> bool {
        !self.effective_guest_reads().pending.is_empty()
    }

    pub(crate) fn pending_guest_reads(&self, surface: &str) -> Vec<(String, Pending)> {
        self.effective_guest_reads()
            .pending
            .iter()
            .filter(|(id, pending)| {
                pending.source.pin.surface == surface
                    && !self.state.guest_read_attempts.contains_key(*id)
            })
            .map(|(id, pending)| (id.clone(), pending.clone()))
            .collect()
    }

    fn guest_read_global_failure(
        &self,
        pending: &Pending,
        request: &Request,
        now: u64,
    ) -> Result<Option<&'static str>> {
        if now >= request.deadline {
            return Ok(Some("deadline_exceeded"));
        }
        let pin = &pending.source.pin;
        if now >= pending.source.expires
            || self.surface_epoch(&pin.surface) != pin.epoch
            || self.state.runtime.manifest["id"] != pin.coglet
            || !self.managed_running()
            || self.code_pending()
            || digest(&cbor(&self.state.runtime.manifest)?) != pending.manifest_hash
            || self
                .state
                .runtime
                .files
                .decoded_fs()?
                .blob_hash("/code/bin/step.wasm")
                .map_err(|_| "missing step code pin")?
                != pending.code_hash
        {
            return Ok(Some("permission_denied"));
        }
        Ok(None)
    }

    pub(crate) fn guest_read_failure(
        &self,
        session: &SurfaceSession,
        pending: &Pending,
        request: &Request,
        now: u64,
    ) -> Result<Option<&'static str>> {
        if let Some(code) = self.guest_read_global_failure(pending, request, now)? {
            return Ok(Some(code));
        }
        let pin = &pending.source.pin;
        if session.surface() != pin.surface
            || session.grant_epoch() != pin.epoch
            || !session.guest_read_output_enabled()
            || session
                .authorize(&pin.coglet, &request.capability, "read", now)
                .is_err()
            || session
                .execution_source(&pin.coglet, now)?
                .is_none_or(|current| {
                    current.pin != *pin
                        || !current.reads.contains(&request.capability)
                        || now >= current.until
                })
        {
            return Ok(Some("permission_denied"));
        }
        if request.capability == "speech.heard" {
            let args = crate::guest_read::request_args(request)?;
            if args["item"]
                .as_str()
                .is_none_or(|item| self.check_heard_owner(session, &pin.coglet, item).is_err())
            {
                return Ok(Some("permission_denied"));
            }
        }
        Ok(None)
    }

    pub(crate) fn persist_guest_read_attempt(
        &mut self,
        session: &SurfaceSession,
        id: &str,
        attempt: Attempt,
        live: Arc<AtomicBool>,
    ) -> Result<bool> {
        let Some(pending) = self.effective_guest_reads().pending.get(id) else {
            return Ok(false);
        };
        if self.state.guest_read_attempts.contains_key(id) {
            return Ok(false);
        }
        let now = self.read_publication_now(attempt.sent_at)?;
        if self
            .guest_read_failure(session, pending, &pending.request()?, now)?
            .is_some()
        {
            return Ok(false);
        }
        attempt.validate(pending)?;
        let mut next = self.state.clone();
        next.guest_read_attempts.insert(id.into(), attempt);
        self.commit_dispatch(next)?;
        self.guest_read_live.insert(id.into(), live);
        Ok(true)
    }

    pub(crate) fn guest_read_terminal(&mut self, id: &str, payload: Value, now: u64) -> Result<()> {
        if self.state.runtime.unresolved_attempt.is_some() || self.state.runtime.sealed {
            return Err(crate::surface::OBSERVATION_BACKPRESSURE.into());
        }
        let Some(pending) = self.effective_guest_reads().pending.get(id) else {
            return Ok(());
        };
        let request = pending.request()?;
        let mut next = self.state.clone();
        let now = now.max(next.runtime.time);
        let event = json!({"source":next.runtime.manifest["id"],"kind":REPLY,
            "seq":next.runtime.next_source_seq,"logical_time":now,"payload":payload,
            "correlation_id":request.correlation_id});
        if next.router.is_full() {
            return Err(crate::surface::OBSERVATION_BACKPRESSURE.into());
        }
        Self::stage_owned_inbox(&mut next, event, now, REPLY)?;
        next.guest_read_attempts.remove(id);
        self.commit_dispatch(next)?;
        self.guest_read_live.remove(id);
        Ok(())
    }

    pub(super) fn terminalize_reopened_guest_reads(&mut self) -> Result<()> {
        let ids: Vec<_> = self.state.guest_read_attempts.keys().cloned().collect();
        for id in ids {
            match self.guest_read_terminal(
                &id,
                failure(&json!(id), "unavailable"),
                self.state.runtime.time,
            ) {
                Err(error) if error == crate::surface::OBSERVATION_BACKPRESSURE => break,
                result => result?,
            }
        }
        Ok(())
    }

    pub(crate) fn sweep_guest_reads(&mut self, session: &SurfaceSession, now: u64) -> Result<()> {
        let ids: Vec<_> = self
            .effective_guest_reads()
            .pending
            .keys()
            .cloned()
            .collect();
        for id in ids {
            let pending = &self.effective_guest_reads().pending[&id];
            let request = pending.request()?;
            let code = if self.state.guest_read_attempts.contains_key(&id)
                && self
                    .guest_read_live
                    .get(&id)
                    .is_none_or(|live| !live.load(Ordering::SeqCst))
            {
                Some("unavailable")
            } else if pending.source.pin.surface == session.surface()
                && pending.source.pin.epoch == session.grant_epoch()
                && session.has_guest_read_grant()
            {
                self.guest_read_failure(session, pending, &request, now)?
            } else {
                self.guest_read_global_failure(pending, &request, now)?
            };
            if let Some(code) = code {
                match self.guest_read_terminal(&id, failure(&json!(id), code), now) {
                    Err(error) if error == crate::surface::OBSERVATION_BACKPRESSURE => break,
                    result => result?,
                }
            }
        }
        Ok(())
    }

    pub(crate) fn publish_guest_read(
        &mut self,
        session: &SurfaceSession,
        id: &str,
        body: &Value,
        entry: u64,
    ) -> Result<()> {
        let Some(pending) = self.effective_guest_reads().pending.get(id) else {
            return Ok(());
        };
        let request = pending.request()?;
        let now = self.read_publication_now(entry)?;
        if !self.state.guest_read_attempts.contains_key(id)
            || !self
                .guest_read_live
                .get(id)
                .is_some_and(|live| live.load(Ordering::SeqCst))
            || body["correlation_id"] != request.correlation_id
        {
            return Err("guest read reply has no original attempt".into());
        }
        let payload =
            if let Some(code) = self.guest_read_failure(session, pending, &request, now)? {
                failure(&json!(id), code)
            } else if body["ok"] != true {
                // The adapter controls its error message and details. They are
                // never trusted as guest-visible diagnostics.
                failure(&json!(id), "unavailable")
            } else if session
                .catalog()
                .check(&request.capability, "read", true, &body["value"])
                .is_err()
                || (request.capability == "speech.heard"
                    && (body["value"]["item"] != request_args(&request)?["item"]
                        || body["value"]["text"]
                            .as_str()
                            .is_none_or(|text| text.len() > 16_384)))
            {
                failure(&json!(id), "invalid_argument")
            } else {
                let payload =
                    json!({"id":id,"ok":true,"snapshot":body["snapshot"],"value":body["value"]});
                if validate_reply(&payload).is_ok() {
                    payload
                } else {
                    failure(&json!(id), "invalid_argument")
                }
            };
        let publication = self.read_publication_now(now)?;
        let payload = if payload["ok"] == true
            && let Some(code) = self.guest_read_failure(session, pending, &request, publication)?
        {
            failure(&json!(id), code)
        } else {
            payload
        };
        self.guest_read_terminal(id, payload, publication)
    }
}
