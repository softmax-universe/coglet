//! Incoming router actions are not guest ABI emissions. Retain their original
//! request and the common adapter dispatch metadata in the same receiver WAL.
//! Preparing bytes burns publication custody: retries never send them again.
use super::*;
use crate::ContractProfileExt;
use crate::execution::dispatch::Dispatch;
use crate::{SurfaceSession, TrustedExtensionCatalog};
#[path = "receiver_action_lifecycle.rs"]
mod lifecycle;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct IncomingAction {
    request: Value,
    authority_generations: (u64, u64),
    dispatch: Option<Dispatch>,
    accept: Option<Value>,
    receipt: Value,
}

impl RuntimeService {
    /// Outer Some means the action ID or operation ID is already retained;
    /// inner None means the adapter has not supplied an acceptance yet.
    pub(super) fn receiver_action_replay(
        &mut self,
        request: &Value,
    ) -> Result<Option<Option<Value>>> {
        let id = request["correlation_id"]
            .as_str()
            .ok_or("invalid_argument")?;
        let canonical = self
            .state
            .receiver
            .incoming_action_aliases
            .get(id)
            .map(String::as_str)
            .unwrap_or(id);
        let saved = self
            .state
            .receiver
            .incoming_actions
            .get(canonical)
            .or_else(|| {
                self.state.receiver.incoming_actions.values().find(|saved| {
                    saved.request["params"]["action"]["id"] == request["params"]["action"]["id"]
                })
            });
        let Some(saved) = saved.cloned() else {
            return Ok(None);
        };
        if receiver_intent(&saved.request)? != receiver_intent(request)? {
            return Err("conflict".into());
        }
        if saved.accept.is_none() && saved.receipt["state"] == "failed" {
            return Err("unavailable".into());
        }
        if saved.request["correlation_id"] != id
            && !self.state.receiver.incoming_action_aliases.contains_key(id)
        {
            if self.receiver_contains(id) || self.managed_contains_lifecycle_operation(id) {
                return Err("conflict".into());
            }
            if self.state.receiver.ledger_len() >= LEDGER_LIMIT {
                return Err("resource_exhausted".into());
            }
            let mut next = self.state.clone();
            next.receiver.incoming_action_aliases.insert(
                id.into(),
                saved.request["correlation_id"]
                    .as_str()
                    .ok_or("invalid_argument")?
                    .into(),
            );
            Self::incoming_capacity(&next)?;
            self.commit_receiver(next)?;
        }
        Ok(Some(saved.accept))
    }

    pub(super) fn receiver_action_queue(
        &mut self,
        request: &Value,
        generations: (u64, u64),
    ) -> Result<()> {
        self.require_managed_running()?;
        if self.code_pending()
            || self.state.runtime.unresolved_attempt.is_some()
            || self.state.browser_custody.contained
            || self
                .state
                .runtime
                .files
                .files()
                .contains_key("/code/browser-work/config.json")
        {
            return Err("unavailable".into());
        }
        let operation = request["params"]["action"]["capability"]
            .as_str()
            .ok_or("invalid_argument")?;
        if self.catalog.single_owner(operation)
            || operation == "speech.work_result"
            || operation == "intent.request"
        {
            return Err("permission_denied".into());
        }
        self.catalog
            .check(
                operation,
                "action",
                false,
                &request["params"]["action"]["args"],
            )
            .map_err(|_| "invalid_argument")?;
        let pending: Vec<_> = self
            .state
            .receiver
            .incoming_actions
            .values()
            .filter(|a| a.receipt["state"] == "queued")
            .collect();
        let bytes = pending.iter().try_fold(cbor(request)?.len(), |n, a| {
            n.checked_add(cbor(&a.request)?.len())
                .ok_or_else(|| "resource_exhausted".to_owned())
        })?;
        if pending.len() >= PENDING_LIMIT || bytes > PENDING_BYTES {
            return Err("resource_exhausted".into());
        }
        let id = request["correlation_id"]
            .as_str()
            .ok_or("invalid_argument")?;
        let mut next = self.state.clone();
        next.receiver.incoming_actions.insert(
            id.into(),
            IncomingAction {
                request: request.clone(),
                authority_generations: generations,
                dispatch: None,
                accept: None,
                receipt: mutation_receipt(id, "queued", None, None),
            },
        );
        Self::incoming_capacity(&next)?;
        self.commit_receiver(next)
    }

    pub(crate) fn next_receiver_action(
        &mut self,
        session: &SurfaceSession,
        now: u64,
        operation_id: &str,
    ) -> Result<Option<(String, Vec<u8>)>> {
        if !self.managed_running()
            || self.code_pending()
            || self.state.runtime.unresolved_attempt.is_some()
            || self.state.browser_custody.contained
        {
            return Ok(None);
        }
        if self
            .state
            .runtime
            .files
            .files()
            .contains_key("/code/browser-work/config.json")
        {
            return Ok(None);
        }
        for (operation, saved) in self.state.receiver.incoming_actions.clone() {
            if operation != operation_id {
                continue;
            }
            // A retained dispatch is an uncertain effect, never resend authority.
            if saved.dispatch.is_some() || saved.receipt["state"] != "queued" {
                continue;
            }
            let action = &saved.request["params"]["action"];
            let owner = action["coglet"].as_str().ok_or("invalid_argument")?;
            let capability = action["capability"].as_str().ok_or("invalid_argument")?;
            let fresh = self.supervised_now()?.max(now);
            if action["deadline"]
                .as_u64()
                .is_none_or(|deadline| fresh >= deadline)
            {
                let mut next = self.state.clone();
                let row = next.receiver.incoming_actions.get_mut(&operation).unwrap();
                row.accept = Some(
                    json!({"id":action["id"],"correlation_id":action["correlation_id"],
                    "accepted":false,"error":{"code":"deadline_exceeded","message":"Runtime deadline expired before admission","retryable":false}}),
                );
                row.receipt =
                    mutation_receipt(&operation, "failed", None, Some("deadline_exceeded"));
                self.commit_receiver(next)?;
                continue;
            }
            if session
                .authorize(owner, capability, "action", fresh)
                .is_err()
            {
                continue;
            }
            let prepared = self
                .check_new_provider_action(session, action)
                .and_then(|()| session.translate_action(action, fresh))
                .and_then(|envelope| cbor(&envelope));
            let raw = match prepared {
                Ok(raw) if raw.len() <= crate::SURFACE_MAX_FRAME => raw,
                Ok(_) => {
                    self.reject_receiver_action(&operation, "resource_exhausted")?;
                    continue;
                }
                Err(_) => {
                    self.reject_receiver_action(&operation, "invalid_argument")?;
                    continue;
                }
            };
            let id = action["id"].as_str().ok_or("invalid_argument")?.to_owned();
            let dispatch = Dispatch {
                intent: action.clone(),
                surface: session.surface().into(),
                browser_work: None,
                browser_origin: None,
                envelope_hex: hex::encode(&raw),
                prepared_at: fresh,
                terminal_at: None,
                accept: None,
                outcome: None,
                stopped: false,
                retention_retired_at: None,
            };
            let mut next = self.state.clone();
            next.receiver
                .incoming_actions
                .get_mut(&operation)
                .unwrap()
                .dispatch = Some(dispatch);
            // Check deadline again after serialization, before the durable burn.
            if self.supervised_now()? >= action["deadline"].as_u64().unwrap() {
                continue;
            }
            self.commit_receiver(next)?;
            return Ok(Some((id, raw)));
        }
        Ok(None)
    }

    pub(crate) fn reject_receiver_action(&mut self, operation: &str, code: &str) -> Result<()> {
        let mut next = self.state.clone();
        let row = next
            .receiver
            .incoming_actions
            .get_mut(operation)
            .ok_or("not_found")?;
        if row.receipt["state"] != "queued" || row.dispatch.is_some() {
            return Ok(());
        }
        let action = &row.request["params"]["action"];
        row.accept = Some(
            json!({"id":action["id"],"correlation_id":action["correlation_id"],"accepted":false,
            "error":{"code":code,"message":"Runtime refused before adapter admission","retryable":false}}),
        );
        row.receipt = mutation_receipt(operation, "failed", None, Some(code));
        self.commit_receiver(next)
    }

    pub(in crate::execution) fn receiver_action_id_reserved(
        state: &ServiceState,
        id: &str,
    ) -> bool {
        state
            .receiver
            .incoming_actions
            .values()
            .any(|row| row.request["params"]["action"]["id"] == id)
            || state
                .receiver
                .rejected_actions
                .values()
                .any(|row| row.request["params"]["action"]["id"] == id)
    }

    pub(crate) fn receiver_action_requests(&self) -> Vec<(Value, (u64, u64))> {
        self.state
            .receiver
            .incoming_actions
            .values()
            .filter(|row| row.receipt["state"] == "queued" && row.dispatch.is_none())
            .map(|row| (row.request.clone(), row.authority_generations))
            .collect()
    }

    pub(crate) fn receiver_action_frame_request(
        &self,
        action_id: &str,
    ) -> Option<(Value, (u64, u64))> {
        self.state
            .receiver
            .incoming_actions
            .values()
            .find(|row| row.request["params"]["action"]["id"] == action_id)
            .map(|row| (row.request.clone(), row.authority_generations))
    }

    pub(crate) fn receiver_action_publication(
        &mut self,
        session: &SurfaceSession,
        raw: &[u8],
        request: &Value,
    ) -> Result<std::time::Instant> {
        self.require_managed_running()?;
        if !self.store.is_healthy()
            || self.code_pending()
            || self.state.browser_custody.contained
            || self
                .state
                .runtime
                .files
                .files()
                .contains_key("/code/browser-work/config.json")
        {
            return Err("unavailable".into());
        }
        let now = self.supervised_now()?;
        let id = request["correlation_id"]
            .as_str()
            .ok_or("invalid_argument")?;
        let row = self
            .state
            .receiver
            .incoming_actions
            .get(id)
            .ok_or("unavailable")?;
        let dispatch = row.dispatch.as_ref().ok_or("unavailable")?;
        if row.receipt["state"] != "queued"
            || dispatch.stopped
            || dispatch.surface != session.surface()
            || hex::encode(raw) != dispatch.envelope_hex
            || now
                >= dispatch.intent["deadline"]
                    .as_u64()
                    .ok_or("invalid_argument")?
        {
            return Err("unavailable".into());
        }
        session.authorize(
            dispatch.intent["coglet"].as_str().unwrap(),
            dispatch.operation(),
            "action",
            now,
        )?;
        let envelope: Value = coglet_types::decode_profile(raw)?
            .deserialized()
            .map_err(|e| e.to_string())?;
        if envelope["body"]["grant_epoch"] != session.grant_epoch() {
            return Err("permission_denied".into());
        }
        let deadline = dispatch.intent["deadline"]
            .as_u64()
            .ok_or("invalid_argument")?;
        let owner = dispatch.intent["coglet"]
            .as_str()
            .ok_or("invalid_argument")?
            .to_owned();
        let operation = dispatch.operation().to_owned();
        let started = std::time::Instant::now();
        let fresh = self.supervised_now()?;
        let remaining = deadline
            .checked_sub(fresh)
            .filter(|v| *v > 0)
            .ok_or("unavailable")?
            .min(session.action_publication_remaining(&owner, &operation, fresh)?);
        started
            .checked_add(std::time::Duration::from_micros(remaining))
            .ok_or("unavailable".into())
    }

    pub(in crate::execution) fn record_receiver_action_accept(
        &mut self,
        session: &SurfaceSession,
        body: &Value,
        now: u64,
    ) -> Result<bool> {
        let Some(operation) = self
            .state
            .receiver
            .incoming_actions
            .iter()
            .find(|(_, row)| row.request["params"]["action"]["id"] == body["id"])
            .map(|(id, _)| id.clone())
        else {
            return Ok(false);
        };
        session.check_reconciliation_binding(
            self.state.runtime.manifest["id"].as_str().unwrap(),
            now,
        )?;
        let mut next = self.state.clone();
        let row = next.receiver.incoming_actions.get_mut(&operation).unwrap();
        let dispatch = row
            .dispatch
            .as_mut()
            .ok_or("accept without retained dispatch")?;
        if dispatch.surface != session.surface() {
            return Err("accept from wrong authenticated surface".into());
        }
        dispatch.check_accept(body)?;
        dispatch.check_receipt_link(session, &self.catalog)?;
        if let Some(saved) = &row.accept {
            return if saved == body {
                Ok(true)
            } else {
                Err("conflicting historical accept".into())
            };
        }
        // Reopened unknown custody cannot be rewritten by a late acceptance.
        if row.receipt["state"] != "queued" {
            return Err("unavailable".into());
        }
        dispatch.accept = Some(body.clone());
        row.accept = Some(body.clone());
        if body["accepted"] == false {
            dispatch.terminal_at = Some(now);
            row.receipt = mutation_receipt(
                &operation,
                "failed",
                None,
                Some(body["error"]["code"].as_str().ok_or("invalid_argument")?),
            );
        }
        self.commit_receiver(next)?;
        Ok(true)
    }

    pub(in crate::execution) fn record_receiver_action_outcome(
        &mut self,
        session: &SurfaceSession,
        event: &Value,
        now: u64,
    ) -> Result<Option<bool>> {
        let Some(operation) = self
            .state
            .receiver
            .incoming_actions
            .iter()
            .find(|(_, row)| row.request["params"]["action"]["id"] == event["payload"]["id"])
            .map(|(id, _)| id.clone())
        else {
            return Ok(None);
        };
        session.check_reconciliation_binding(
            self.state.runtime.manifest["id"].as_str().unwrap(),
            now,
        )?;
        session.wire_profile().validate("event", event)?;
        if event["source"] != session.surface()
            || event["kind"] != "action.outcome"
            || event["correlation_id"] != event["payload"]["correlation_id"]
        {
            return Err("unauthenticated outcome source/correlation".into());
        }
        let mut next = self.state.clone();
        Self::advance_surface_sequence(&mut next, event)?;
        let step = Self::last_step(&next);
        let row = next.receiver.incoming_actions.get_mut(&operation).unwrap();
        let dispatch = row
            .dispatch
            .as_mut()
            .ok_or("outcome without retained dispatch")?;
        if dispatch.surface != session.surface() {
            return Err("outcome from wrong authenticated surface".into());
        }
        dispatch.check_outcome(&event["payload"], &self.catalog)?;
        dispatch.check_receipt_link(session, &self.catalog)?;
        if let Some(saved) = &dispatch.outcome {
            if saved != &event["payload"] {
                return Err("conflicting terminal result".into());
            }
            self.commit_receiver(next)?;
            return Ok(Some(false));
        }
        if row.receipt["state"] != "queued" {
            return Err("unavailable".into());
        }
        dispatch.outcome = Some(event["payload"].clone());
        dispatch.terminal_at = Some(now);
        row.receipt = match event["payload"]["status"].as_str() {
            Some("succeeded") => mutation_receipt(&operation, "applied", Some(step), None),
            Some("cancelled") => mutation_receipt(&operation, "cancelled", None, None),
            _ => mutation_receipt(
                &operation,
                "failed",
                None,
                Some(
                    event["payload"]["error"]["code"]
                        .as_str()
                        .ok_or("invalid_argument")?,
                ),
            ),
        };
        // Remote actions never become guest pending actions or synthetic ABI
        // inbox terminals. Their original caller observes the durable receipt.
        // The router authenticates outcome.source as the registered coglet,
        // never as the local socket's surface identity. Preserve the common
        // payload and reserve a distinct runtime-source relay sequence.
        let seq = next.runtime.next_source_seq;
        next.runtime.next_source_seq = seq.checked_add(1).ok_or("source sequence exhausted")?;
        if let Some(staged) = &mut next.staged_boundary {
            staged.runtime.next_source_seq = next.runtime.next_source_seq;
        }
        next.receiver.action_events.push(json!({"source":next.runtime.manifest["id"],"kind":"action.outcome",
            "seq":seq,"logical_time":now,"payload":event["payload"],"correlation_id":event["correlation_id"]}));
        self.commit_receiver(next)?;
        Ok(Some(true))
    }

    pub(super) fn receiver_action_receipt(
        &self,
        id: &str,
        actor: &str,
        ticket: Option<&str>,
    ) -> Option<(String, Value)> {
        let canonical = self
            .state
            .receiver
            .incoming_action_aliases
            .get(id)
            .map(String::as_str)
            .unwrap_or(id);
        let row = self.state.receiver.incoming_actions.get(canonical)?;
        let scope = receiver_scope(&row.request);
        (scope.actor == actor && scope.ticket.as_deref() == ticket).then(|| {
            let mut receipt = row.receipt.clone();
            receipt["operation_id"] = json!(id);
            (scope.method, receipt)
        })
    }

    /// Trusted local observation, not a new wire method or private export grant.
    pub fn incoming_action_outcome(&self, operation_id: &str) -> Option<&Value> {
        let canonical = self
            .state
            .receiver
            .incoming_action_aliases
            .get(operation_id)
            .map(String::as_str)
            .unwrap_or(operation_id);
        self.state
            .receiver
            .incoming_actions
            .get(canonical)?
            .dispatch
            .as_ref()?
            .outcome
            .as_ref()
    }

    /// Exact retained events at the one target-owned relay cursor. Reading never
    /// advances it; a lost reply retries these identical bytes at this offset.
    pub(crate) fn receiver_action_event_batch(&self) -> Option<(usize, Vec<Value>)> {
        let offset = self.state.receiver.action_events_ack;
        (offset < self.state.receiver.action_events.len()).then(|| {
            (
                offset,
                self.state.receiver.action_events[offset..]
                    .iter()
                    .take(1)
                    .cloned()
                    .collect(),
            )
        })
    }

    pub(crate) fn receiver_action_event_ack(
        &mut self,
        offset: usize,
        events: &[Value],
    ) -> Result<()> {
        let end = offset.checked_add(events.len()).ok_or("invalid_argument")?;
        if self.state.receiver.action_events_ack >= end {
            return Ok(());
        }
        if self.state.receiver.action_events_ack != offset
            || self.state.receiver.action_events.get(offset..end) != Some(events)
        {
            return Err("conflict".into());
        }
        let mut next = self.state.clone();
        next.receiver.action_events_ack = end;
        self.commit_receiver(next)
    }

    pub(in crate::execution) fn receiver_action_events(state: &ServiceState) -> &[Value] {
        &state.receiver.action_events
    }

    pub(in crate::execution) fn fence_reopened_receiver_actions(&mut self) -> Result<()> {
        self.finish_receiver_actions(true)
    }

    pub(crate) fn expire_receiver_actions(&mut self) -> Result<()> {
        self.finish_receiver_actions(false)
    }

    fn finish_receiver_actions(&mut self, reopened: bool) -> Result<()> {
        if self
            .state
            .receiver
            .incoming_actions
            .values()
            .all(|row| row.receipt["state"] != "queued")
        {
            return Ok(());
        }
        let now = self.supervised_now()?;
        let mut next = self.state.clone();
        let mut changed = false;
        for (id, row) in &mut next.receiver.incoming_actions {
            let action = &row.request["params"]["action"];
            if row.receipt["state"] != "queued"
                || (!reopened && action["deadline"].as_u64().is_some_and(|d| now < d))
            {
                continue;
            }
            // Without a live receipt-reconciliation protocol, uncertain effects
            // must fail closed. In particular an act is NOT a receipt query.
            row.receipt = mutation_receipt(id, "failed", None, Some("unavailable"));
            row.receipt["error"]["message"] = json!(if row.dispatch.is_some() {
                "Unknown adapter effect after receiver restart or deadline; automatic replay fenced"
            } else {
                "Receiver restarted before adapter dispatch; automatic replay fenced"
            });
            if let Some(dispatch) = row.dispatch.as_mut()
                && dispatch
                    .accept
                    .as_ref()
                    .is_some_and(|a| a["accepted"] == true)
            {
                let outcome = json!({"id":action["id"],"correlation_id":action["correlation_id"],
                    "status":"failed","error":row.receipt["error"]});
                validate("action-outcome", &outcome)?;
                dispatch.outcome = Some(outcome.clone());
                dispatch.terminal_at = Some(now);
                let seq = next.runtime.next_source_seq;
                next.runtime.next_source_seq =
                    seq.checked_add(1).ok_or("source sequence exhausted")?;
                if let Some(staged) = &mut next.staged_boundary {
                    staged.runtime.next_source_seq = next.runtime.next_source_seq;
                }
                next.receiver.action_events.push(json!({"source":action["coglet"],"kind":"action.outcome",
                    "seq":seq,"logical_time":now,"payload":outcome,"correlation_id":action["correlation_id"]}));
            } else if row.dispatch.is_none() && !reopened {
                row.accept = Some(
                    json!({"id":action["id"],"correlation_id":action["correlation_id"],"accepted":false,
                    "error":{"code":"deadline_exceeded","message":"Runtime deadline expired before admission","retryable":false}}),
                );
                row.receipt = mutation_receipt(id, "failed", None, Some("deadline_exceeded"));
            }
            changed = true;
        }
        if changed {
            self.commit_receiver(next)?;
        }
        Ok(())
    }

    pub(in crate::execution) fn validate_receiver_actions(
        state: &ServiceState,
        catalog: &TrustedExtensionCatalog,
    ) -> Result<()> {
        let mut actions = std::collections::BTreeSet::new();
        Self::validate_incoming_pending(state)?;
        Self::incoming_capacity(state)?;
        for (alias, canonical) in &state.receiver.incoming_action_aliases {
            validate("correlation-id", &json!(alias))?;
            if alias == canonical
                || (!state.receiver.incoming_actions.contains_key(canonical)
                    && !state.receiver.rejected_actions.contains_key(canonical))
                || state.receiver.incoming_actions.contains_key(alias)
                || state.receiver.rejected_actions.contains_key(alias)
                || state.receiver.operations.contains_key(alias)
                || state.receiver.cancellations.contains_key(alias)
            {
                return Err("invalid recovered action alias".into());
            }
        }
        let mut event_ids = std::collections::BTreeSet::new();
        for event in &state.receiver.action_events {
            validate("event", event)?;
            let action_id = event["payload"]["id"]
                .as_str()
                .ok_or("invalid retained action event")?;
            let dispatch = state
                .receiver
                .incoming_actions
                .values()
                .find(|row| row.request["params"]["action"]["id"] == action_id)
                .and_then(|row| row.dispatch.as_ref())
                .ok_or("orphan retained action outcome")?;
            if !event_ids.insert(action_id)
                || event["kind"] != "action.outcome"
                || event["correlation_id"] != dispatch.intent["correlation_id"]
                || dispatch.outcome.as_ref() != Some(&event["payload"])
                || (event["source"] != dispatch.surface
                    && event["source"] != state.runtime.manifest["id"])
            {
                return Err("invalid retained action outcome binding".into());
            }
        }
        for (id, row) in &state.receiver.incoming_actions {
            validate("hub-request", &row.request)?;
            validate("hub-mutation-receipt", &row.receipt)?;
            let action = &row.request["params"]["action"];
            let action_id = action["id"].as_str().ok_or("invalid recovered action")?;
            if row.request["method"] != "hub.actions"
                || row.request["correlation_id"] != *id
                || row.request["target"] != state.runtime.manifest["id"]
                || action["coglet"] != row.request["target"]
                || row.receipt["operation_id"] != *id
                || row.authority_generations.0 == 0
                || row.authority_generations.1 == 0
                || !actions.insert(action_id)
                || state.dispatches.contains_key(action_id)
                || state.receiver.operations.contains_key(id)
                || state.receiver.cancellations.contains_key(id)
                || state.receiver.rejected_actions.contains_key(id)
                || state
                    .receiver
                    .rejected_actions
                    .values()
                    .any(|r| r.request["params"]["action"]["id"] == action["id"])
            {
                return Err("invalid recovered incoming action binding".into());
            }
            if let Some(accept) = &row.accept {
                validate("action-accept", accept)?;
                if accept["id"] != action["id"]
                    || accept["correlation_id"] != action["correlation_id"]
                {
                    return Err("invalid recovered incoming acceptance".into());
                }
            }
            if let Some(dispatch) = &row.dispatch {
                dispatch.validate_kind(action_id, &state.runtime, catalog, true)?;
                if dispatch.intent != *action || dispatch.accept != row.accept {
                    return Err("invalid recovered incoming dispatch".into());
                }
                if dispatch.outcome.is_some() != event_ids.contains(action_id)
                    || (row.receipt["state"] == "applied"
                        && dispatch
                            .outcome
                            .as_ref()
                            .is_none_or(|o| o["status"] != "succeeded"))
                {
                    return Err("invalid incoming terminal receipt".into());
                }
            } else if row.accept.as_ref().is_some_and(|v| v["accepted"] == true) {
                return Err("incoming acceptance without adapter dispatch".into());
            }
        }
        Ok(())
    }
}
