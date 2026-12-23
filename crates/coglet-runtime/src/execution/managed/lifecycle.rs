//! Serialized start/stop, operation receipts, recovery and status.
use super::*;

impl RuntimeService {
    /// The caller must check verified code, current grants and kill switch first.
    /// Native scheduling, when configured with enable_native, resumes without
    /// resetting its durable step or seed identity.
    pub fn managed_start(&mut self) -> Result<()> {
        self.managed_start_inner(None, None)
    }

    pub(super) fn managed_start_inner(
        &mut self,
        operation: Option<Operation<'_>>,
        recovery: Option<&StartRecovery>,
    ) -> Result<()> {
        if self.state.managed.is_none() {
            return Err("managed service is not installed".into());
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err(
                "unresolved engine attempt; authoritative outcome recovery required".into(),
            );
        }
        // The last ledger slot is reserved for a stop, so the fence stays
        // reachable and recorded when the ledger fills. No start of any kind
        // is admitted past that point: entries are never evicted, and a start
        // without a ledger entry could be reversed by a replayed stop.
        if self.state.managed.as_ref().unwrap().operations.len() >= OPERATION_LEDGER - 1 {
            return Err("resource_exhausted: lifecycle receipt ledger full".into());
        }
        let mut next = self.state.clone();
        if next.managed.as_ref().unwrap().cancellation_pending {
            let now = next
                .managed
                .as_ref()
                .unwrap()
                .stopped_at
                .max(next.runtime.time);
            Self::cancel_managed_undelivered(&mut next, now, self.messages.as_ref())?;
        }
        next.managed.as_mut().unwrap().running = true;
        next.managed.as_mut().unwrap().paused = false;
        next.managed.as_mut().unwrap().recovery = recovery.cloned();
        next.managed.as_mut().unwrap().recovery_fault = None;
        Self::record_operation(&mut next, operation, None, self.managed_last_step())?;
        self.commit_managed(next)
    }

    /// Fence new execution immediately, retaining a queued stop receipt while
    /// a detached guest still owns its attempt. Retained envelopes may escape to
    /// an adapter, so never invent outcomes for them or erase their receipts.
    pub fn managed_stop(&mut self, now: u64) -> Result<()> {
        self.managed_stop_inner(now, None)
    }

    pub(super) fn managed_stop_inner(
        &mut self,
        now: u64,
        operation: Option<Operation<'_>>,
    ) -> Result<()> {
        if self.state.managed.is_none() {
            return Err("managed service is not installed".into());
        }
        let mut next = self.state.clone();
        #[cfg(feature = "device")]
        self.retain_browser_user_stop(&mut next, now);
        // Retire even consent whose assignment has not arrived yet. START must
        // never resurrect private authority across a stop/kill boundary.
        for grant in next.browser_custody.private_execution.values_mut() {
            grant.revoked = true;
        }
        for grant in next.browser_custody.provider_disclosure.values_mut() {
            grant.revoked = true;
        }
        #[cfg(feature = "device")]
        Self::cancel_undispatched_incoming(&mut next);
        let managed = next.managed.as_mut().unwrap();
        // Prepared bytes may not have reached the adapter yet. Never retransmit
        // them after STOP, even on a later START. Original receipts remain valid;
        // there is no safe fabricated outcome for an already exposed effect.
        for dispatch in next.dispatches.values_mut() {
            dispatch.stopped = true;
        }
        managed.running = false;
        managed.paused = false;
        managed.cancellation_pending = true;
        managed.stopped_at = now.max(next.runtime.time).max(managed.stopped_at);
        let now = managed.stopped_at;
        // Even an unknown engine outcome must be durably stopped, but its exact
        // inputs and queue reservations must remain untouched for reconciliation.
        if next.runtime.unresolved_attempt.is_none() {
            let stopped = next.clone();
            if let Err(error) =
                Self::cancel_managed_undelivered(
                    &mut next,
                    now.max(self.state.runtime.time),
                    self.messages.as_ref(),
                )
            {
                // Queue pressure must never leave execution enabled. Preserve a
                // durable stop obligation and report that cancellation is pending.
                let mut stopped = stopped;
                Self::record_operation(
                    &mut stopped,
                    operation,
                    Some(&error),
                    self.managed_last_step(),
                )?;
                self.commit_managed(stopped)?;
                return Err(error);
            }
        }
        Self::record_operation(&mut next, operation, None, self.managed_last_step())?;
        if next.runtime.unresolved_attempt.is_some()
            && let Some((id, _, _)) = operation
        {
            let receipt = &mut next
                .managed
                .as_mut()
                .unwrap()
                .operations
                .get_mut(id)
                .unwrap()
                .receipt;
            receipt["state"] = json!("queued");
            receipt["step"] = Value::Null;
            validate("hub-mutation-receipt", receipt)?;
        }
        self.commit_managed(next)
    }

    /// Complete stops only in the same transition that reconciles the original
    /// guest journal. Unknown attempts retain queued receipts across reopen.
    pub(in super::super) fn finish_pending_stops(next: &mut ServiceState, step: u64) -> Result<()> {
        let Some(managed) = &next.managed else {
            return Ok(());
        };
        if !managed.cancellation_pending || next.runtime.unresolved_attempt.is_some() {
            return Ok(());
        }
        let now = managed.stopped_at.max(next.runtime.time);
        // Cancellation failure retains the durable stopped obligation, matching
        // the synchronous stop path, without partially publishing cancellation.
        let mut candidate = next.clone();
        let error = Self::cancel_managed_undelivered(&mut candidate, now, self.messages.as_ref()).err();
        if error.is_none() {
            *next = candidate;
        }
        for saved in next.managed.as_mut().unwrap().operations.values_mut() {
            if saved.scope.as_ref().is_some_and(|s| s.method == "hub.stop")
                && saved.receipt["state"] == "queued"
            {
                saved.receipt["state"] = json!(if error.is_some() { "failed" } else { "applied" });
                saved.receipt["step"] = if error.is_some() {
                    Value::Null
                } else {
                    json!(step)
                };
                saved.receipt["error"] = error.as_ref().map(|_| json!({"code":"unavailable","message":"Stop cancellation remains pending","retryable":false})).unwrap_or(Value::Null);
                validate("hub-mutation-receipt", &saved.receipt)?;
            }
        }
        Ok(())
    }

    /// Authenticated caller supplies a digest of peer/method/target/params/context,
    /// excluding timeout. Always reauthorize before this lookup.
    #[cfg(feature = "device")]
    pub(crate) fn managed_operation_receipt(
        &self,
        id: &str,
        intent: &str,
    ) -> Result<Option<Value>> {
        validate("correlation-id", &json!(id))?;
        if self.receiver_contains(id) {
            return Err("conflict: operation ID already used by receiver".into());
        }
        let managed = self.state.managed.as_ref().ok_or("not installed")?;
        if managed.install_receipt["operation_id"] == id {
            return Err("conflict: operation ID already used for install".into());
        }
        if let Some(saved) = managed.operations.get(id) {
            return if saved.intent == intent {
                Ok(Some(saved.receipt.clone()))
            } else {
                Err("conflict: operation intent differs".into())
            };
        }
        if managed.operations.len() >= OPERATION_LEDGER {
            return Err("resource_exhausted: lifecycle receipt ledger full".into());
        }
        if managed.emergency_reserved(id) && managed.operations.len() >= OPERATION_LEDGER - 1 {
            return Err("resource_exhausted: emergency stop receipt slot reserved".into());
        }
        Ok(None)
    }

    #[cfg(feature = "device")]
    pub(crate) fn managed_operation(
        &mut self,
        id: &str,
        intent: &str,
        start: bool,
        now: u64,
        scope: &ReceiptScope,
    ) -> Result<Value> {
        if self
            .state
            .managed
            .as_ref()
            .is_some_and(|m| m.emergency_id_conflicts(id, intent, scope))
        {
            return Err("conflict: emergency operation scope differs".into());
        }
        if let Some(receipt) = self.managed_operation_receipt(id, intent)? {
            return Ok(receipt);
        }
        let outcome = if start {
            self.managed_start_inner(Some((id, intent, scope)), None)
        } else {
            self.managed_stop_inner(now, Some((id, intent, scope)))
        };
        // A stop cancellation failure still commits the stopped fence and its
        // failed receipt in one frame; its retry must not stop a later start.
        if let Some(receipt) = self.managed_operation_receipt(id, intent)? {
            return Ok(receipt);
        }
        outcome?;
        Err("unavailable: lifecycle receipt missing".into())
    }

    /// Read-only start identity admission, before native engine initialization.
    /// A detached guest may make initialization unavailable, but cannot change
    /// the identity of an already retained emergency stop obligation.
    #[cfg(feature = "device")]
    pub(crate) fn managed_start_receipt(
        &self,
        id: &str,
        intent: &str,
        scope: &ReceiptScope,
    ) -> Result<Option<Value>> {
        if self
            .state
            .managed
            .as_ref()
            .is_some_and(|m| m.emergency_id_conflicts(id, intent, scope))
        {
            return Err("conflict: emergency operation scope differs".into());
        }
        self.managed_operation_receipt(id, intent)
    }

    #[cfg(feature = "device")]
    pub(crate) fn managed_start_authorized(&mut self, recovery: &StartRecovery) -> Result<Value> {
        if let Some(receipt) =
            self.managed_start_receipt(&recovery.operation_id, &recovery.intent, &recovery.scope)?
        {
            return Ok(receipt);
        }
        self.managed_start_inner(
            Some((&recovery.operation_id, &recovery.intent, &recovery.scope)),
            Some(recovery),
        )?;
        self.managed_operation_receipt(&recovery.operation_id, &recovery.intent)?
            .ok_or_else(|| "unavailable: lifecycle receipt missing".into())
    }

    #[cfg(feature = "device")]
    pub(crate) fn managed_recovery(&self) -> Result<StartRecovery> {
        let managed = self.state.managed.as_ref().ok_or("not installed")?;
        let recovery = managed
            .recovery
            .as_ref()
            .ok_or("missing start recovery context")?;
        let saved = managed
            .operations
            .get(&recovery.operation_id)
            .ok_or("missing original start receipt")?;
        if saved.intent != recovery.intent
            || saved.scope.as_ref() != Some(&recovery.scope)
            || recovery.scope.method != "hub.start"
            || saved.receipt["state"] != "applied"
        {
            return Err("invalid start recovery context".into());
        }
        let fence = if self.state.runtime.unresolved_attempt.is_some() {
            Some("unresolved engine attempt")
        } else if self.state.staged_boundary.is_some() {
            Some("staged boundary")
        } else if managed.cancellation_pending {
            Some("cancellation pending")
        } else if managed.recovery_fault.is_some() {
            Some("recovery fault")
        } else {
            None
        };
        if let Some(fence) = fence {
            return Err(format!("fenced start recovery context: {fence}"));
        }
        Ok(recovery.clone())
    }

    #[cfg(feature = "device")]
    pub(crate) fn managed_recovery_fault(&mut self) -> Result<()> {
        let mut next = self.state.clone();
        let managed = next.managed.as_mut().ok_or("not installed")?;
        managed.running = false;
        managed.recovery_fault = Some(
            json!({"code":"unavailable","message":"Restart admission refused; fresh authorized start required","retryable":false}),
        );
        self.commit_managed(next)?;
        #[cfg(feature = "native-engine")]
        {
            self.native = None;
        }
        Ok(())
    }

    /// Receipt of an operation admitted by exactly this actor/ticket, with the
    /// method it was admitted under. Unknown IDs and other scopes are `None`.
    #[cfg(feature = "device")]
    pub(crate) fn managed_receipt_for(
        &self,
        id: &str,
        actor: &str,
        ticket: Option<&str>,
    ) -> Option<(String, Value)> {
        if self.receiver_contains(id) {
            return self.receiver_receipt_for(id, actor, ticket);
        }
        let managed = self.state.managed.as_ref()?;
        let same = |s: &ReceiptScope| s.actor == actor && s.ticket.as_deref() == ticket;
        if managed.install_receipt["operation_id"] == id {
            let scope = managed.install_scope.as_ref().filter(|s| same(s))?;
            return Some((scope.method.clone(), managed.install_receipt.clone()));
        }
        let saved = managed.operations.get(id)?;
        let scope = saved.scope.as_ref().filter(|s| same(s))?;
        Some((scope.method.clone(), saved.receipt.clone()))
    }

    pub(in super::super) fn last_step(state: &ServiceState) -> u64 {
        state
            .runtime
            .records
            .heads()
            .next_back()
            .and_then(|r| r["step"].as_u64())
            .unwrap_or(0)
    }

    pub(super) fn managed_last_step(&self) -> u64 {
        // Router status/receipt steps span code revisions; ABI record steps
        // remain trace-local and restart at zero for each separately pinned code.
        self.store
            .record_heads()
            .iter()
            .filter(|r| r.get("step").is_some())
            .count()
            .saturating_sub(1) as u64
    }

    pub(super) fn record_operation(
        next: &mut ServiceState,
        operation: Option<Operation<'_>>,
        error: Option<&str>,
        step: u64,
    ) -> Result<()> {
        let Some((id, intent, scope)) = operation else {
            return Ok(());
        };

        // A failed receipt carries no step (`hub-receipt-failed`). With a step
        // it would not validate, and the `?` below would return before the
        // stopped fence and this receipt were committed.
        let receipt = json!({"operation_id":id,"state":if error.is_some() {"failed"} else {"applied"},
            "step":if error.is_some() { Value::Null } else { json!(step) },"error":error.map(|_| json!({"code":"unavailable","message":"Stop cancellation remains pending","retryable":false}))});
        validate("hub-mutation-receipt", &receipt)?;
        next.managed
            .as_mut()
            .ok_or("not installed")?
            .operations
            .insert(
                id.into(),
                OperationReceipt {
                    intent: intent.into(),
                    receipt,
                    scope: Some(scope.clone()),
                },
            );
        Ok(())
    }

    /// Frozen hub-status projection: `step`, `pending`, `error` are wire names
    /// for last committed step, pending mutations and last shared error.
    pub fn managed_status(&self) -> Value {
        let last = self
            .store
            .record_heads()
            .iter()
            .rev()
            .find(|r| r.get("step").is_some());
        let fault = self
            .state
            .managed
            .as_ref()
            .and_then(|m| m.recovery_fault.as_ref());
        let error = if let Some(fault) = fault {
            fault.clone()
        } else if self.state.runtime.unresolved_attempt.is_some() {
            json!({"code":"unavailable","message":"Unresolved engine attempt requires authoritative reconciliation","retryable":false})
        } else {
            last.and_then(|r| r.pointer("/failure/error"))
                .filter(|e| !e.is_null())
                .cloned()
                .unwrap_or(Value::Null)
        };
        let mut status = json!({"state":if fault.is_some() {"faulted"} else if self.managed_paused() {"paused"} else if self.managed_running() {"running"} else {"stopped"},
            "live_commit":self.state.managed.as_ref().map(|m| &m.live_commit),
            "step":self.managed_last_step(),
            // Event batches and adapter receipts are not router mutations.
            "pending":self.receiver_pending_count(),"error":error});
        if let Some(revision) = self
            .state
            .completed_segments
            .iter()
            .rev()
            .find_map(|s| s.code_revision.as_ref())
            && revision.patch.is_some()
        {
            status.as_object_mut().unwrap().remove("live_commit");
            status["live_tree"] = revision.code_pin().clone();
            status["generation"] = json!(revision.generation().ok());
        } else if let Some(managed) = self
            .state
            .managed
            .as_ref()
            .filter(|m| patch_identity(&m.identity))
        {
            status.as_object_mut().unwrap().remove("live_commit");
            status["live_tree"] = managed.live_commit.clone();
            status["generation"] = json!(identity_generation(&managed.identity));
        }
        status
    }

    pub(in super::super) fn managed_paused(&self) -> bool {
        self.state.managed.as_ref().is_some_and(|m| m.paused)
    }

    pub(in super::super) fn managed_running(&self) -> bool {
        if self.state.browser_custody.contained {
            let Some(pin) = self.state.browser_custody.pin.as_ref() else {
                return false;
            };
            let files = self.state.runtime.files.files();
            if self.state.runtime.manifest["id"] != pin.binding.browser_executor
                || files
                    .get("/code/bin/step.wasm")
                    .and_then(|v| hex::decode(v).ok())
                    .is_none_or(|v| digest(&v) != pin.binding.wasm_sha256)
                || files.get("/code/browser-work/config.json").is_none_or(|v| {
                    Some(digest(v.as_bytes())) != self.state.browser_custody.config_sha256
                })
            {
                return false;
            }
        }
        self.state
            .managed
            .as_ref()
            .is_none_or(|m| m.running && !m.cancellation_pending && m.recovery_fault.is_none())
    }
    #[cfg(feature = "native-engine")]
    pub(in super::super) fn receiver_pending_for_execution(&self) -> bool {
        self.receiver_pending_count() != 0
    }

    pub(super) fn receiver_pending_count(&self) -> usize {
        #[cfg(feature = "device")]
        {
            self.receiver_pending_len()
        }
        #[cfg(not(feature = "device"))]
        {
            0
        }
    }

    pub(in super::super) fn require_managed_running(&self) -> Result<()> {
        if self.managed_running() {
            Ok(())
        } else {
            Err("managed runtime is stopped".into())
        }
    }
    pub(super) fn commit_managed(&mut self, next: ServiceState) -> Result<()> {
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            None,
        )?;
        self.state = next;
        Ok(())
    }
    pub(super) fn cancel_managed_undelivered(
        next: &mut ServiceState,
        now: u64,
        messages: Option<&cogent_messages::Binding>,
    ) -> Result<()> {
        #[cfg(feature = "device")]
        Self::cancel_undispatched_incoming(next);
        let runtime = next
            .staged_boundary
            .as_ref()
            .map(|s| &s.runtime)
            .unwrap_or(&next.runtime);
        let pending: Vec<Value> = next
            .dispatch_order
            .iter()
            .filter(|id| !next.dispatches.contains_key(*id))
            .filter_map(|id| runtime.pending_actions.get(id).cloned())
            // Only the router ends a message: it may already have arrived.
            .filter(|action| !Self::listed_in(messages, action))
            .collect();
        for action in pending {
            let payload = json!({"id":action["id"],"correlation_id":action["correlation_id"],"accepted":false,
                "error":{"code":"cancelled","message":"Runtime stopped before dispatch","retryable":false}});
            let event = json!({"source":action["coglet"],"kind":"runtime.action_rejected",
                "seq":next.runtime.next_source_seq,"logical_time":now,"payload":payload,
                "correlation_id":action["correlation_id"]});
            Self::stage_terminal(next, event, now)?;
        }
        next.managed.as_mut().unwrap().cancellation_pending = false;
        Ok(())
    }
}
