//! Durable translated envelopes and authenticated receipt reconciliation.
//!
//! This is dispatch metadata, not a replacement for the immutable ABI intent.
use super::*;
#[cfg(feature = "device")]
#[path = "browser_evidence.rs"]
mod browser_evidence;
#[path = "browser_origin.rs"]
mod browser_origin;
use crate::{SurfaceSession, TrustedExtensionCatalog};
#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod tests;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Dispatch {
    pub(super) intent: Value,
    pub(super) surface: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) browser_work: Option<crate::browser_work::BrowserAdmission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) browser_origin: Option<crate::browser_work::BrowserOriginPin>,
    pub(super) envelope_hex: String,
    pub(super) prepared_at: u64,
    pub(super) terminal_at: Option<u64>,
    pub(super) accept: Option<Value>,
    pub(super) outcome: Option<Value>,
    #[serde(default)]
    pub(super) stopped: bool,
    /// Native operator retirement, not an adapter outcome or a retention waiver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) retention_retired_at: Option<u64>,
}
impl Dispatch {
    #[cfg(feature = "device")]
    pub(super) fn browser_success_result(&self) -> Result<&Value> {
        if self.browser_work.is_none()
            || self.accept.as_ref().is_none_or(|v| v["accepted"] != true)
            || self
                .outcome
                .as_ref()
                .is_none_or(|v| v["status"] != "succeeded")
            || self.terminal_at.is_none()
        {
            return Err("unavailable: authenticated browser operation not successful".into());
        }
        Ok(&self.outcome.as_ref().unwrap()["result"])
    }
    fn retained_until(&self) -> u64 {
        self.intent["deadline"]
            .as_u64()
            .unwrap_or(0)
            .max(self.terminal_at.unwrap_or(0))
            .saturating_add(86_400_000_000)
    }
    pub(super) fn operation(&self) -> &str {
        self.intent["capability"].as_str().unwrap_or_default()
    }
    pub(super) fn matches_tool_result(&self, surface: &str, args: &Value) -> bool {
        self.surface == surface
            && self.accept.as_ref().is_none_or(|v| v["accepted"] != false)
            && self.intent["capability"] == "speech.tool_result"
            && self.intent["args"]["session"] == args["session"]
            && self.intent["args"]["call"] == args["call"]
    }
    pub(super) fn validate(
        &self,
        id: &str,
        runtime: &Runtime,
        catalog: &TrustedExtensionCatalog,
    ) -> Result<()> {
        self.validate_kind(id, runtime, catalog, false)
    }
    pub(super) fn validate_kind(
        &self,
        id: &str,
        runtime: &Runtime,
        catalog: &TrustedExtensionCatalog,
        incoming: bool,
    ) -> Result<()> {
        if self.retention_retired_at.is_some_and(|at| {
            !self.stopped
                || at < self.prepared_at
                || at
                    < self.intent["deadline"]
                        .as_u64()
                        .unwrap_or(u64::MAX)
                        .saturating_add(86_400_000_000)
        }) {
            return Err("invalid retained dispatch retirement".into());
        }
        runtime.contract_profile.validate("action", &self.intent)?;
        validate("surface-id", &json!(self.surface))?;
        if self.intent["id"] != id
            || self.intent["coglet"] != runtime.manifest["id"]
            || (!incoming && !runtime.ledger["actions"].contains(id))
        {
            return Err("invalid recovered dispatch identity".into());
        }
        if !incoming
            && runtime
                .pending_actions
                .get(id)
                .is_some_and(|action| action != &self.intent)
        {
            return Err("recovered dispatch differs from committed ABI intent".into());
        }
        let raw = hex::decode(&self.envelope_hex).map_err(|e| e.to_string())?;
        let envelope: Value =
            crate::profile_codec::decode(runtime.contract_profile.rule("surface-message"), &raw)?
                .deserialized()
                .map_err(|e| e.to_string())?;
        let mut original = envelope["body"]["action"].clone();
        original["deadline"] = self.intent["deadline"].clone();
        if envelope["type"] != "act" || original != self.intent || cbor(&envelope)? != raw {
            return Err("recovered translated envelope changed intent".into());
        }
        if let Some(accept) = &self.accept {
            self.check_accept(accept)?;
        }
        if let Some(outcome) = &self.outcome {
            self.check_outcome(outcome, catalog)?;
        }
        Ok(())
    }
    /// Retained bytes for one writer-bound continuation poll, not redispatch.
    #[cfg(feature = "device")]
    pub(super) fn browser_poll_bytes(&self, request: &str, now: u64) -> Result<Vec<u8>> {
        self.check_browser_poll_authority(request, now)?;
        hex::decode(&self.envelope_hex).map_err(|_| "invalid retained browser envelope".into())
    }
    /// Read-only final native authority check: do not decode/allocate the
    /// already-validated envelope while physical publication custody is held.
    #[cfg(feature = "device")]
    pub(super) fn check_browser_poll_authority(&self, request: &str, now: u64) -> Result<()> {
        if self.stopped
            || self.accept.is_some()
            || self.terminal_at.is_some()
            || self
                .browser_work
                .as_ref()
                .is_none_or(|w| w.request["request"] != request)
            || self.intent["deadline"].as_u64().is_none_or(|d| now >= d)
        {
            return Err("permission_denied: browser dispatch publication fenced".into());
        }
        Ok(())
    }
    #[cfg(feature = "device")]
    pub(super) fn check_receipt_link(
        &self,
        session: &SurfaceSession,
        catalog: &TrustedExtensionCatalog,
    ) -> Result<()> {
        if self.surface != session.surface()
            || !session.permits_transport_operation(self.operation())
        {
            return Err("receipt from wrong authenticated adapter/operation".into());
        }
        if !session.extensions_enabled() && catalog.is_extension_operation(self.operation()) {
            return Err("extension receipt unavailable at negotiated 0.1".into());
        }
        if catalog.single_owner(self.operation()) {
            session.check_single_owner(self.intent["coglet"].as_str().ok_or("missing owner")?)?;
        }
        Ok(())
    }
    pub(super) fn check_accept(&self, body: &Value) -> Result<()> {
        validate("action-accept", body)?;
        if body["id"] != self.intent["id"]
            || body["correlation_id"] != self.intent["correlation_id"]
        {
            return Err("accept identity/correlation mismatch".into());
        }
        Ok(())
    }
    pub(super) fn check_outcome(
        &self,
        body: &Value,
        catalog: &TrustedExtensionCatalog,
    ) -> Result<()> {
        validate("action-outcome", body)?;
        if self.accept.as_ref().is_none_or(|a| a["accepted"] != true)
            || body["id"] != self.intent["id"]
            || body["correlation_id"] != self.intent["correlation_id"]
        {
            return Err("outcome has no authenticated admission".into());
        }
        if body["status"] == "succeeded" {
            let op = self.intent["capability"].as_str().unwrap();
            catalog.check(op, "action", true, &body["result"])?;
        }
        Ok(())
    }
}
#[path = "retention_restart.rs"]
mod retention_restart;

impl RuntimeService {
    /// A retained product dispatch is unavailable on a downgraded link; its
    /// stored bytes and identity stay untouched for a later 0.2 reconnect.
    fn dispatch_unavailable(&self, session: &SurfaceSession, operation: &str) -> bool {
        !session.permits_transport_operation(operation)
            || (!session.extensions_enabled() && self.catalog.is_extension_operation(operation))
    }
    pub(crate) fn admitted_pending(&self, surface: &str) -> usize {
        self.state
            .dispatches
            .values()
            .filter(|d| {
                d.surface == surface
                    && d.accept.as_ref().is_some_and(|a| a["accepted"] == true)
                    && d.terminal_at.is_none()
            })
            .count()
    }
    /// Managed retained IDs can reconcile before current grant checks. New intents
    /// without authority block later intents rather than reordering call order.
    pub(crate) fn next_dispatch(
        &mut self,
        session: &SurfaceSession,
        sent: &std::collections::BTreeSet<String>,
        now: u64,
    ) -> Result<Option<(String, Vec<u8>)>> {
        if !self.store.is_healthy() {
            return Err("runtime requires WAL recovery".into());
        }
        for id in self.state.dispatch_order.clone() {
            let action = self
                .state
                .dispatches
                .get(&id)
                .map(|d| &d.intent)
                .or_else(|| self.state.runtime.pending_actions.get(&id))
                .or_else(|| {
                    self.state
                        .staged_boundary
                        .as_ref()
                        .and_then(|s| s.runtime.pending_actions.get(&id))
                });
            // A retired publication is audit-only, not a head-of-line failure
            // or synthetic rejection wake that blocks unrelated Work.
            if action.is_some_and(|a| Self::work_publication_retired(&self.state, a)) {
                continue;
            }
            #[cfg(feature = "device")]
            if Self::receiver_action_id_reserved(&self.state, &id) {
                continue;
            }
            if sent.contains(&id) {
                continue;
            }
            if let Some(saved) = self.state.dispatches.get(&id) {
                if saved.stopped
                    || saved.terminal_at.is_some()
                    || saved.surface != session.surface()
                    || self.dispatch_unavailable(session, saved.operation())
                    || session
                        .check_transport_dispatch(
                            saved.intent["coglet"].as_str().unwrap_or_default(),
                            saved.operation(),
                            now,
                        )
                        .is_err()
                {
                    continue;
                }
            } else {
                // Keep already prepared IDs reconcilable, but do not admit a
                // new effect or materialize a terminal over an unknown attempt.
                if !self.managed_running() || self.state.runtime.unresolved_attempt.is_some() {
                    continue;
                }
                let pending = self
                    .state
                    .staged_boundary
                    .as_ref()
                    .map(|s| &s.runtime)
                    .unwrap_or(&self.state.runtime);
                let Some(action) = pending.pending_actions.get(&id).cloned() else {
                    continue;
                };
                // Unavailable here, but still pending for a later 0.2 link.
                if self.dispatch_unavailable(session, action["capability"].as_str().unwrap_or("")) {
                    continue;
                }
                if action["deadline"].as_u64().is_some_and(|d| d <= now) {
                    self.reject_undispatched(&action, now, "deadline_exceeded")?;
                    continue;
                }
                if session
                    .authorize(
                        action["coglet"].as_str().unwrap(),
                        action["capability"].as_str().unwrap(),
                        "action",
                        now,
                    )
                    .is_err()
                {
                    return Ok(None);
                }
                if session.translate_action(&action, now).is_err()
                    || self.check_new_provider_action(session, &action).is_err()
                {
                    self.reject_undispatched(&action, now, "invalid_argument")?;
                    continue;
                }
            }
            let bytes = self.prepare_dispatch(session, &id, now)?;
            return Ok(Some((id, bytes)));
        }
        Ok(None)
    }
    pub(super) fn reject_undispatched(
        &mut self,
        action: &Value,
        now: u64,
        code: &str,
    ) -> Result<()> {
        let mut next = self.state.clone();
        let payload = json!({"id":action["id"],"correlation_id":action["correlation_id"],"accepted":false,
            "error":{"code":code,"message":"Runtime dispatch refused","retryable":false}});
        let event = json!({"source":action["coglet"],"kind":"runtime.action_rejected",
            "seq":next.runtime.next_source_seq,"logical_time":now,"payload":payload,
            "correlation_id":action["correlation_id"]});
        Self::stage_terminal(&mut next, event, now)?;
        self.commit_dispatch(next)
    }
    pub(super) fn stage_terminal(next: &mut ServiceState, event: Value, now: u64) -> Result<()> {
        Self::stage_owned_inbox(next, event, now, "runtime.receipt")
    }

    pub(super) fn stage_owned_inbox(
        next: &mut ServiceState,
        event: Value,
        now: u64,
        method: &str,
    ) -> Result<()> {
        let actor = next.runtime.manifest["id"]
            .as_str()
            .ok_or("manifest id")?
            .to_owned();
        let identity = event["payload"]["id"].clone();
        Self::stage_inbox(next, event, now, method, &actor, &identity)
    }
    pub(super) fn stage_inbox(
        next: &mut ServiceState,
        event: Value,
        now: u64,
        method: &str,
        actor: &str,
        original_id: &Value,
    ) -> Result<()> {
        Self::check_work_event(next, &event)?;
        if next.runtime.unresolved_attempt.is_some() {
            return Err("terminal receipt deferred until attempt reconciliation".into());
        }
        if next.runtime.sealed || now < next.runtime.time {
            return Err("cannot materialize terminal in sealed/past segment".into());
        }
        let mut staged = next
            .staged_boundary
            .take()
            .unwrap_or_else(|| StagedBoundary {
                changes: Vec::new(),
                runtime: next.runtime.clone(),
            });
        let runtime = &mut staged.runtime;
        let index =
            crate::boundary::inbox_with_profile(&runtime.files, runtime.contract_profile)?.len();
        let identity = digest(&cbor(&json!([
            method,
            runtime.manifest["id"],
            original_id
        ]))?)[..32]
            .to_owned();
        let message = json!({"id":identity,"index":index,"sender":event["source"],"event":event});
        let before = runtime.files.files().get("/data/inbox.jsonl").cloned();
        let mut bytes = hex::decode(before.as_deref().unwrap_or("")).map_err(|e| e.to_string())?;
        bytes.extend(serde_json::to_vec(&message).map_err(|e| e.to_string())?);
        bytes.push(b'\n');
        let change = json!({"actor":actor,"target":runtime.manifest["id"],"audit_id":identity,"ticket":null,"method":method,"path":"/data/inbox.jsonl","before":before,"after":hex::encode(bytes)});
        runtime.apply_boundary_changes(std::slice::from_ref(&change))?;
        let seq = runtime.next_source_seq;
        runtime.next_source_seq = seq.checked_add(1).ok_or("source sequence exhausted")?;
        next.router.enqueue(json!({"source":runtime.manifest["id"],"kind":"runtime.inbox","seq":seq,"logical_time":now,"payload":{"index":index,"id":identity},"correlation_id":event["correlation_id"]}))?;
        runtime.time = now;
        next.runtime.next_source_seq = runtime.next_source_seq;
        next.runtime.time = now;
        staged.changes.push(change);
        next.staged_boundary = Some(staged);
        Ok(())
    }
    pub(crate) fn surface_epoch(&self, surface: &str) -> u64 {
        self.state.surface_epochs.get(surface).copied().unwrap_or(0)
    }
    pub(crate) fn record_surface_epoch(&mut self, surface: &str, epoch: u64) -> Result<()> {
        if epoch <= self.surface_epoch(surface) {
            return Err("surface epoch did not advance".into());
        }
        self.purge_surface_events(surface, self.surface_epoch(surface))?;
        let mut next = self.state.clone();
        next.surface_epochs.insert(surface.to_owned(), epoch);
        self.commit_dispatch(next)
    }
    /// Persist BEFORE returning bytes to a transport. An old ID is reconciled
    /// before current grants/clocks are considered, never translated twice.
    pub fn prepare_dispatch(
        &mut self,
        session: &SurfaceSession,
        id: &str,
        now: u64,
    ) -> Result<Vec<u8>> {
        self.prepare_dispatch_with_browser(session, id, now, None)
    }
    pub(super) fn prepare_dispatch_with_browser(
        &mut self,
        session: &SurfaceSession,
        id: &str,
        now: u64,
        browser_work: Option<crate::browser_work::BrowserAdmission>,
    ) -> Result<Vec<u8>> {
        self.prepare_dispatch_guarded(session, id, now, browser_work, false)
    }
    pub(super) fn prepare_dispatch_guarded(
        &mut self,
        session: &SurfaceSession,
        id: &str,
        now: u64,
        browser_work: Option<crate::browser_work::BrowserAdmission>,
        browser_result: bool,
    ) -> Result<Vec<u8>> {
        #[cfg(feature = "device")]
        if Self::receiver_action_id_reserved(&self.state, id) {
            return Err("conflict: action ID belongs to router receiver".into());
        }
        if (self.state.browser_custody.contained
            || self
                .state
                .runtime
                .files
                .files()
                .contains_key("/code/browser-work/config.json"))
            && browser_work.is_none()
        {
            return Err("unavailable: browser dispatch requires joined current authority".into());
        }
        let original = self
            .state
            .dispatches
            .get(id)
            .map(|d| &d.intent)
            .or_else(|| self.state.runtime.pending_actions.get(id))
            .or_else(|| {
                self.state
                    .staged_boundary
                    .as_ref()
                    .and_then(|s| s.runtime.pending_actions.get(id))
            });
        if original.is_some_and(|a| Self::work_publication_retired(&self.state, a)) {
            return Err("permission_denied: original Work publication retired".into());
        }
        if original.is_some_and(|action| {
            action["capability"] == "speech.work_result"
                && self
                    .state
                    .browser_custody
                    .retired_reports
                    .iter()
                    .any(|request| {
                        self.state
                            .browser_custody
                            .reports
                            .get(request)
                            .is_some_and(|r| {
                                ["turn", "call", "epoch"]
                                    .iter()
                                    .all(|field| action["args"][field] == r.tuple[field])
                            })
                    })
        }) {
            return Err("permission_denied: original browser report publication retired".into());
        }
        if original.is_some_and(|a| a["capability"] == "speech.work_result")
            && self.browser_result_request(id).is_some()
            && !browser_result
        {
            return Err("permission_denied: browser result requires current joined writer".into());
        }
        if !self.store.is_healthy() {
            return Err("runtime requires WAL recovery".into());
        }
        session.check_reconciliation_binding(
            self.state.runtime.manifest["id"].as_str().unwrap(),
            now,
        )?;
        if let Some(saved) = self.state.dispatches.get(id) {
            if saved.browser_origin.is_some() {
                return Err(
                    "unavailable: original browser request is metadata-only, not redispatch".into(),
                );
            }
            if saved.stopped {
                return Err("stopped dispatch accepts historical receipts only".into());
            }
            if saved.surface != session.surface() {
                return Err("dispatch belongs to another authenticated surface".into());
            }
            if !session.permits_transport_operation(saved.operation()) {
                return Err("dispatch outside native MCP approval".into());
            }
            if !session.extensions_enabled()
                && self.catalog.is_extension_operation(saved.operation())
            {
                return Err("extension dispatch unavailable at negotiated 0.1".into());
            }
            if self.catalog.single_owner(
                saved.intent["capability"]
                    .as_str()
                    .ok_or("missing operation")?,
            ) {
                session
                    .check_single_owner(saved.intent["coglet"].as_str().ok_or("missing owner")?)?;
            }
            if session.is_native_mcp()
                && self.surface_epoch(session.surface()) != session.grant_epoch()
            {
                return Err("stale native surface grant epoch".into());
            }
            session.check_transport_dispatch(
                saved.intent["coglet"].as_str().unwrap_or_default(),
                saved.operation(),
                now,
            )?;
            // The exact retained bytes must also be valid under this link's minor.
            let retained = hex::decode(&saved.envelope_hex).map_err(|e| e.to_string())?;
            crate::profile_codec::decode(
                session.wire_profile().rule("surface-message"),
                &retained,
            )?;
            // Completed records may expire at the surface. Never silently retry
            // beyond even the minimum guaranteed retention window.
            let retained_until = saved.retained_until();
            if now < saved.prepared_at || now >= retained_until {
                return Err("dispatch requires explicit retention reconciliation".into());
            }
            return Ok(retained);
        }
        self.require_managed_running()?;
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("new dispatch deferred until attempt reconciliation".into());
        }
        let intent = self
            .state
            .runtime
            .pending_actions
            .get(id)
            .ok_or("action is not durably pending")?;
        if self.surface_epoch(session.surface()) != 0
            && self.surface_epoch(session.surface()) != session.grant_epoch()
        {
            return Err("stale surface grant epoch".into());
        }
        let envelope = session.translate_action(intent, now)?;
        self.check_new_provider_action(session, intent)?;
        let raw = cbor(&envelope)?;
        if raw.len() > crate::SURFACE_MAX_FRAME {
            return Err(
                "resource_exhausted: translated envelope exceeds surface frame bound".into(),
            );
        }
        let dispatch = Dispatch {
            browser_origin: self.browser_origin_pin(session, intent)?,
            browser_work: browser_work.clone(),
            intent: intent.clone(),
            surface: session.surface().to_owned(),
            envelope_hex: hex::encode(&raw),
            prepared_at: now,
            terminal_at: None,
            accept: None,
            outcome: None,
            stopped: false,
            retention_retired_at: None,
        };
        let mut next = self.state.clone();
        if let Some(work) = browser_work {
            let request = work.request["request"]
                .as_str()
                .ok_or("invalid browser request")?
                .to_owned();
            next.browser_custody.work.insert(request, work);
        }
        next.dispatches.insert(id.into(), dispatch);
        self.commit_dispatch(next)?;
        Ok(raw)
    }
    /// Persist authenticated admission. Positive accept is bookkeeping only;
    /// rejection atomically materializes one terminal inbox append and wake.
    pub fn record_surface_accept(
        &mut self,
        session: &SurfaceSession,
        body: &Value,
        now: u64,
    ) -> Result<()> {
        #[cfg(feature = "device")]
        if self.record_receiver_action_accept(session, body, now)? {
            return Ok(());
        }
        let now = if body["accepted"] == false {
            session.native_receive_now(self, now)?
        } else {
            now
        };
        session.check_reconciliation_binding(
            self.state.runtime.manifest["id"].as_str().unwrap(),
            now,
        )?;
        let id = body["id"].as_str().ok_or("missing action ID")?;
        let mut next = self.state.clone();
        let dispatch = next
            .dispatches
            .get_mut(id)
            .ok_or("accept without retained dispatch")?;
        if dispatch.surface != session.surface() {
            return Err("accept from wrong authenticated surface".into());
        }
        if !session.permits_transport_operation(dispatch.operation()) {
            return Err("receipt outside native MCP approval".into());
        }
        if !session.extensions_enabled()
            && self.catalog.is_extension_operation(dispatch.operation())
        {
            return Err("extension accept unavailable at negotiated 0.1".into());
        }
        if self.catalog.single_owner(
            dispatch.intent["capability"]
                .as_str()
                .ok_or("missing operation")?,
        ) {
            session
                .check_single_owner(dispatch.intent["coglet"].as_str().ok_or("missing owner")?)?;
        }
        dispatch.check_accept(body)?;
        if body["accepted"] == false && self.state.runtime.unresolved_attempt.is_some() {
            #[cfg(feature = "native-engine")]
            if self.native_observation_deferred() {
                return Err(crate::surface::OBSERVATION_BACKPRESSURE.into());
            }
        }
        if let Some(saved) = &dispatch.accept {
            return if saved == body {
                Ok(())
            } else {
                Err("conflicting historical accept".into())
            };
        }
        dispatch.accept = Some(body.clone());
        if body["accepted"] == false {
            dispatch.terminal_at = Some(now);
            let event = json!({"source":next.runtime.manifest["id"],"kind":"runtime.action_rejected","seq":next.runtime.next_source_seq,"logical_time":now,"payload":body,"correlation_id":body["correlation_id"]});
            Self::stage_terminal(&mut next, event, now)?;
        }
        #[cfg(unix)]
        if session.is_native_mcp() && body["accepted"] == false {
            let original = &self.state.dispatches[id];
            let operation = original.operation().to_owned();
            let owner = original.intent["coglet"]
                .as_str()
                .ok_or("missing owner")?
                .to_owned();
            return self.commit_native_receipt(next, |service| {
                let fresh = session.native_receive_now(service, now)?;
                session.authorize(&owner, &operation, "action", fresh)
            });
        }
        self.commit_dispatch(next)
    }
    /// Atomically retain the authenticated terminal payload, inbox append, pending
    /// removal and one wake. Ignore fresh delivery seq on identical historical
    /// retries; conflicting payloads are fatal rather than a second guest append.
    pub fn record_surface_outcome(
        &mut self,
        session: &SurfaceSession,
        event: &Value,
        now: u64,
    ) -> Result<bool> {
        #[cfg(feature = "device")]
        if let Some(changed) = self.record_receiver_action_outcome(session, event, now)? {
            return Ok(changed);
        }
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
        let id = event["payload"]["id"].as_str().ok_or("missing action ID")?;
        if self.state.runtime.unresolved_attempt.is_some() {
            #[cfg(feature = "native-engine")]
            if self.native_observation_deferred() {
                return Err(crate::surface::OBSERVATION_BACKPRESSURE.into());
            }
        }
        let mut next = self.state.clone();
        Self::advance_surface_sequence(&mut next, event)?;
        let dispatch = next
            .dispatches
            .get_mut(id)
            .ok_or("outcome without retained dispatch")?;
        if dispatch.surface != session.surface() {
            return Err("outcome from wrong authenticated surface".into());
        }
        if !session.permits_transport_operation(dispatch.operation()) {
            return Err("receipt outside native MCP approval".into());
        }
        if !session.extensions_enabled()
            && self.catalog.is_extension_operation(dispatch.operation())
        {
            return Err("extension outcome unavailable at negotiated 0.1".into());
        }
        if self.catalog.single_owner(
            dispatch.intent["capability"]
                .as_str()
                .ok_or("missing operation")?,
        ) {
            session
                .check_single_owner(dispatch.intent["coglet"].as_str().ok_or("missing owner")?)?;
        }
        dispatch.check_outcome(&event["payload"], &self.catalog)?;
        if let Some(saved) = &dispatch.outcome {
            if saved != &event["payload"] {
                return Err("conflicting terminal result".into());
            }
            self.commit_dispatch(next)?;
            return Ok(false);
        }
        // Keep late effects as durable audit, but never materialize extension
        // private results under a replacement/revoked grant. Built-in receipt
        // reconciliation deliberately retains its frozen historical semantics.
        let operation = dispatch.intent["capability"]
            .as_str()
            .ok_or("missing operation")?;
        let publish = if self.catalog.single_owner(operation) {
            let envelope: Value = crate::profile_codec::decode(
                self.state.contract_profile.rule("surface-message"),
                &hex::decode(&dispatch.envelope_hex).map_err(|e| e.to_string())?,
            )?
            .deserialized()
            .map_err(|e| e.to_string())?;
            envelope["body"]["grant_epoch"] == session.grant_epoch()
                && self.state.surface_epochs.get(session.surface()).copied()
                    == Some(session.grant_epoch())
                && session
                    .authorize(
                        dispatch.intent["coglet"].as_str().ok_or("missing owner")?,
                        operation,
                        "action",
                        now,
                    )
                    .is_ok()
        } else {
            true
        };
        let publish = publish
            && dispatch.browser_work.as_ref().is_none_or(|w| {
                #[cfg(feature = "device")]
                let private_current =
                    self.browser_private_receipt_allowed(w, operation, &event["payload"], now);
                #[cfg(not(feature = "device"))]
                let private_current = false;
                private_current
                    && !dispatch.stopped
                    && w.request["deadline"].as_u64().is_some_and(|d| now < d)
                    && self
                        .state
                        .browser_custody
                        .work
                        .get(w.request["request"].as_str().unwrap_or_default())
                        .is_some_and(|current| {
                            !current.fenced && current.registration == w.registration
                        })
            });
        dispatch.outcome = Some(event["payload"].clone());
        dispatch.terminal_at = Some(now);
        if publish {
            Self::stage_terminal(&mut next, event.clone(), now)?;
        }
        self.commit_dispatch(next)?;
        Ok(true)
    }
    #[cfg(unix)]
    pub(super) fn commit_native_receipt(
        &mut self,
        next: ServiceState,
        revalidate: impl FnOnce(&Self) -> Result<()>,
    ) -> Result<()> {
        let prepared = self
            .store
            .prepare_release(serde_json::to_value(&next).map_err(|e| e.to_string())?)?;
        revalidate(self)?;
        self.store.append_release(prepared)?;
        self.state = next;
        Ok(())
    }

    pub(super) fn commit_dispatch(&mut self, next: ServiceState) -> Result<()> {
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            None,
        )?;
        self.state = next;
        Ok(())
    }
    pub(crate) fn check_heard_owner(
        &self,
        session: &SurfaceSession,
        coglet: &str,
        id: &str,
    ) -> Result<()> {
        if let Some(provider) = self
            .state
            .speech_temporal
            .playback
            .provider(session.surface(), id)
        {
            self.state.speech_temporal.playback.check_provider_owner(
                session.surface(),
                id,
                coglet,
                session.grant_epoch(),
            )?;
            return self.check_provider_session(session, coglet, &json!(provider));
        }
        let d = self
            .state
            .dispatches
            .get(id)
            .ok_or("not_found: no retained item owner")?;
        if d.surface != session.surface()
            || d.intent["coglet"] != coglet
            || !matches!(
                d.intent["capability"].as_str(),
                Some("speech.speak_chunk" | "speech.backchannel")
            )
            || d.accept.as_ref().is_none_or(|v| v["accepted"] != true)
        {
            return Err("permission_denied: not the item's speaker owner".into());
        }
        let raw = hex::decode(&d.envelope_hex).map_err(|e| e.to_string())?;
        let envelope: Value = crate::profile_codec::decode(
            self.state.contract_profile.rule("surface-message"),
            &raw,
        )?
        .deserialized()
        .map_err(|e| e.to_string())?;
        if envelope["body"]["grant_epoch"] != session.grant_epoch() {
            return Err("permission_denied: item owner revoked".into());
        }
        Ok(())
    }
    pub(super) fn playback_owner(
        &self,
        session: &SurfaceSession,
        coglet: &str,
        payload: &Value,
    ) -> Result<Option<String>> {
        let id = payload["item"].as_str().ok_or("missing playback item")?;
        if let Some(d) = self.state.dispatches.get(id) {
            self.check_heard_owner(session, coglet, id)?;
            if d.intent["args"]["stream"] != payload["stream"]
                || (payload.get("chunk").is_some()
                    && payload["chunk"]
                        != d.intent["args"].get("chunk").cloned().unwrap_or(json!(0)))
            {
                return Err("playback does not match admitted stream/chunk".into());
            }
            return Ok(None);
        }
        if let Some(provider) = self
            .state
            .speech_temporal
            .playback
            .provider(session.surface(), id)
        {
            self.check_provider_session(session, coglet, &json!(provider))?;
            return Ok(Some(provider.to_owned()));
        }
        // Frozen playback has no session field. Only an unambiguous live retained
        // provider session may establish native ownership; never invent admission.
        let candidates: Vec<String> = self
            .state
            .dispatches
            .values()
            .filter(|d| {
                d.surface == session.surface() && d.intent["capability"] == "speech.session_open"
            })
            .filter_map(|d| d.intent["args"]["session"].as_str())
            .map(str::to_owned)
            .collect();
        if candidates.len() != 1 {
            return Err("native item has no unambiguous live provider owner".into());
        }
        let provider = candidates.into_iter().next().unwrap();
        self.check_provider_session(session, coglet, &json!(provider))?;
        Ok(Some(provider))
    }
    pub(super) fn check_new_provider_action(
        &self,
        session: &SurfaceSession,
        intent: &Value,
    ) -> Result<()> {
        if self
            .state
            .speech_temporal
            .playback
            .provider(
                session.surface(),
                intent["id"].as_str().ok_or("missing action ID")?,
            )
            .is_some()
        {
            return Err("conflict: action ID reuses a native provider item".into());
        }
        if intent["capability"] == "speech.tool_result" {
            self.check_provider_session(
                session,
                intent["coglet"].as_str().unwrap(),
                &intent["args"]["session"],
            )?;
            self.state.speech_temporal.check_tool_result(
                session.surface(),
                &intent["args"],
                &self.state.dispatches,
            )?;
        }
        Ok(())
    }
    pub(super) fn check_provider_session(
        &self,
        session: &SurfaceSession,
        coglet: &str,
        id: &Value,
    ) -> Result<()> {
        let matching = |d: &&Dispatch| {
            d.surface == session.surface()
                && d.intent["coglet"] == coglet
                && d.intent["args"]["session"] == *id
        };
        let opened = self.state.dispatches.values().filter(matching).any(|d| {
            d.intent["capability"] == "speech.session_open"
                && d.outcome
                    .as_ref()
                    .is_some_and(|v| v["status"] == "succeeded")
                && hex::decode(&d.envelope_hex)
                    .ok()
                    .and_then(|raw| {
                        crate::profile_codec::decode(
                            self.state.contract_profile.rule("surface-message"),
                            &raw,
                        )
                        .ok()
                    })
                    .and_then(|v| v.deserialized::<Value>().ok())
                    .is_some_and(|v| v["body"]["grant_epoch"] == session.grant_epoch())
        });
        let closed = self.state.dispatches.values().filter(matching).any(|d| {
            d.intent["capability"] == "speech.session_close"
                && d.accept.as_ref().is_some_and(|v| v["accepted"] == true)
        });
        if !opened || closed {
            return Err("private provider event has no live owner session".into());
        }
        Ok(())
    }
    pub(super) fn validate_dispatches(
        state: &ServiceState,
        catalog: &TrustedExtensionCatalog,
    ) -> Result<()> {
        let custody = &state.browser_custody;
        if !custody.contained
            && (!custody.work.is_empty()
                || custody.pin.is_some()
                || custody.config_sha256.is_some())
        {
            return Err("invalid recovered browser containment".into());
        }
        if custody.contained {
            let pin = custody
                .pin
                .as_ref()
                .ok_or("missing recovered browser pin")?;
            if !pin.binding.valid()
                || pin.delegation_generation == 0
                || custody
                    .config_sha256
                    .as_ref()
                    .is_none_or(|v| !coglet_types::browser_work::hex(v, 64))
                || custody.work.len() > 128
            {
                return Err("invalid recovered browser pin".into());
            }
            let mut operations = std::collections::BTreeSet::new();
            for (request, w) in &custody.work {
                catalog.check("intent.assign", "event", false, &w.request)?;
                let url = w.request["text"]
                    .as_str()
                    .and_then(coglet_types::browser_work::command_url)
                    .ok_or("invalid recovered browser vocabulary")?;
                if w.registration != *pin
                    || w.config.binding != pin.binding
                    || w.request["request"] != *request
                    || w.request_digest != digest(&cbor(&w.request)?)
                    || w.request["owner"] != w.config.owner
                    || w.request["executor"] != pin.binding.browser_executor
                    || w.request["kind"] != "do"
                    || w.request["app"] != "browser"
                    || !w.config.permits(url)
                    || w.router_epoch == 0
                    || w.browser_epoch == 0
                    || w.request["deadline"]
                        .as_u64()
                        .is_none_or(|d| d <= w.admitted_at)
                    || (w.keep.is_some() && w.open.is_none())
                {
                    return Err("invalid recovered browser admission".into());
                }
                validate("correlation-id", &json!(w.correlation))?;
                for (id, op) in [
                    (w.open.as_ref(), "browser.open"),
                    (w.keep.as_ref(), "browser.keep"),
                ] {
                    if let Some(id) = id {
                        let d = state
                            .dispatches
                            .get(id)
                            .ok_or("missing recovered browser operation")?;
                        if !operations.insert(id)
                            || d.operation() != op
                            || d.intent["correlation_id"] != w.correlation
                            || d.browser_work.as_ref().is_none_or(|original| {
                                original.request_digest != w.request_digest
                                    || original.request != w.request
                                    || original.registration != w.registration
                            })
                        {
                            return Err("invalid recovered browser operation join".into());
                        }
                    }
                }
            }
        }
        for surface in state.surface_sequences.keys() {
            validate("surface-id", &json!(surface))?;
        }
        for (surface, epoch) in &state.surface_epochs {
            validate("surface-id", &json!(surface))?;
            if *epoch == 0 {
                return Err("invalid recovered surface epoch".into());
            }
        }
        for (id, dispatch) in &state.dispatches {
            dispatch.validate(id, &state.runtime, catalog)?;
        }
        #[cfg(feature = "device")]
        Self::validate_receiver_actions(state, catalog)?;
        Ok(())
    }
}
