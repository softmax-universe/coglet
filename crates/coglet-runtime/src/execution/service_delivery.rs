//! Durable event delivery, attempt commits, and history access.

use super::*;

impl RuntimeService {
    #[cfg(feature = "device")]
    pub(crate) fn transcript_target(&self) -> &str {
        self.state.runtime.manifest["id"].as_str().unwrap_or("")
    }
    #[cfg(feature = "native-engine")]
    pub(crate) fn entry_target(&self) -> Result<&str> {
        self.state.runtime.manifest["id"]
            .as_str()
            .ok_or_else(|| "manifest id".into())
    }

    #[cfg(feature = "native-engine")]
    pub(crate) fn can_bind_entry_authority(&self) -> bool {
        self.entry_authority.is_none() && self.native.is_none() && !self.detached_execution
    }
    #[cfg(all(test, feature = "native-engine", unix))]
    pub(crate) fn test_before_next_commit(&mut self, hook: impl FnOnce() + Send + 'static) {
        let mut hook = Some(hook);
        self.store.before_commit = Some(Box::new(move || {
            if let Some(hook) = hook.take() {
                hook();
            }
        }));
    }

    #[cfg(test)]
    pub(crate) fn test_set_clock_sample(&mut self, sample: clock::TestClockSample) {
        self.test_clock_sample = Some(sample);
    }

    pub(crate) fn phase_sink(&self) -> Option<crate::phase_evidence::Sink> {
        self.store.phase_sink()
    }

    /// Next logical `/logs` stream byte offset (committed highwater). Offsets
    /// are per coglet, durable, and never reassigned across restart.
    pub fn log_highwater(&self) -> u64 {
        self.store.log_highwater()
    }
    /// Every `/logs` path represented anywhere in the retained stream. A tail
    /// grant must cover all of these or refuse the whole tail.
    pub fn log_paths(&self) -> std::collections::BTreeSet<String> {
        self.store.log_paths().clone()
    }
    /// Committed stream bytes `[from_offset, min(from_offset+max_len, highwater))`.
    /// `from_offset` above highwater is `invalid_argument`; equal returns empty.
    /// The offset arithmetic is overflow-checked; no uncommitted byte is visible.
    pub fn read_log(&self, from_offset: u64, max_len: usize) -> Result<Vec<u8>> {
        if self.state.browser_custody.contained {
            return Err("permission_denied".into());
        }
        from_offset
            .checked_add(max_len as u64)
            .ok_or("invalid_argument: log offset overflow")?;
        Ok(self.store.log_read(from_offset, max_len)?.to_vec())
    }
    pub(crate) fn enable_phase_sink(&mut self) {
        self.store.enable_phase_sink();
    }
    /// Trusted local provisioning identity, already fenced against the WAL on open.
    pub fn contract_profile(&self) -> crate::ContractProfile {
        self.state.contract_profile
    }

    #[cfg(unix)]
    pub(crate) fn check_native_mcp_service(
        &self,
        binding: &crate::SurfaceBinding,
        authority: &crate::native_mcp::NativeMcpAuthority,
    ) -> Result<()> {
        if self.state.managed.is_some() {
            return Err("native MCP requires an app-owned surface service".into());
        }
        if self.state.runtime.manifest["id"] != binding.native_mcp_owner()? {
            return Err("native MCP binding does not own this runtime".into());
        }
        if self.contract_profile() != crate::ContractProfile::Surface02 {
            return Err("native MCP requires surface-0.2".into());
        }
        authority.check_catalog(&self.catalog)
    }

    /// Number of durably failed guest attempts. Supervisor status, not a wire message.
    pub fn failed_attempts(&self) -> usize {
        self.store.aborted_count()
    }

    /// The authenticated surface/router must have authorized external events
    /// before calling this internal coordinator seam.
    pub fn enqueue(&mut self, event: Value) -> Result<u64> {
        Self::check_work_event(&self.state, &event)?;
        if event["kind"].as_str().is_some_and(|kind| {
            kind.starts_with("runtime.")
                || kind == "action.outcome"
                || kind == "llm.reply"
                || crate::catalog::private_store_kind(kind)
                || self.catalog.single_owner(kind)
        }) {
            return Err("reserved runtime/inbox event cannot enter external event router".into());
        }
        let mut next = self.state.clone();
        let ordinal = next.router.enqueue(event.clone())?;
        Self::route_local_mail(&mut next, ordinal, &event)?;
        self.store.commit_owned(
            serde_json::to_value(&next).map_err(|e| e.to_string())?,
            None,
        )?;
        self.state = next;
        Ok(ordinal)
    }

    /// Gate shared by every live delivery path (ordinary and database).
    pub(super) fn require_deliverable(&self) -> Result<()> {
        #[cfg(feature = "native-engine")]
        if self.detached_execution {
            return Err("runtime execution already reserved".into());
        }
        self.require_deliverable_inner()
    }
    pub(super) fn require_deliverable_inner(&self) -> Result<()> {
        if self.code_pending() {
            return Err("installed code application pending".into());
        }
        #[cfg(feature = "device")]
        let stepping = self.receiver_step_active();
        #[cfg(not(feature = "device"))]
        let stepping = false;
        if stepping {
            if !self.managed_paused() {
                return Err("conflict".into());
            }
        } else {
            self.require_managed_running()?;
            if self.managed_paused() {
                return Err("runtime is paused".into());
            }
            #[cfg(feature = "device")]
            if self.receiver_pending_len() != 0 {
                return Err("manage boundary pending".into());
            }
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err(
                "unresolved engine attempt; authoritative outcome recovery required".into(),
            );
        }
        if !self.store.is_healthy() {
            return Err("runtime requires recovery before guest delivery".into());
        }
        Ok(())
    }

    /// Everything before guest entry: timers, router batch and the exact step
    /// inputs. Touches no durable state except due-timer wakes.
    pub(super) fn begin_attempt(
        &mut self,
        context: &Value,
    ) -> Result<Option<(Value, Vec<Value>, ServiceState)>> {
        self.begin_attempt_batch(context, false)
    }

    pub(super) fn begin_attempt_batch(
        &mut self,
        context: &Value,
        single_wake: bool,
    ) -> Result<Option<(Value, Vec<Value>, ServiceState)>> {
        self.refuse_unjoined_work()?;
        #[cfg(feature = "native-engine")]
        if self.entry_authority.is_some() {
            return Err("current entry authority required".into());
        }
        self.begin_attempt_batch_current(context, single_wake, &|| Ok(()))
    }

    pub(super) fn begin_attempt_batch_current(
        &mut self,
        context: &Value,
        single_wake: bool,
        recheck: &dyn Fn() -> Result<()>,
    ) -> Result<Option<(Value, Vec<Value>, ServiceState)>> {
        self.guard_gateway_trace(&context["trace_id"])?;
        if context["boundary"].as_array().is_some_and(|changes| {
            changes
                .iter()
                .any(|change| change["method"] == guest_read::REPLY)
        }) {
            return Err("guest read replies require native custody".into());
        }
        self.expire_private_events(
            context["logical_time"]
                .as_u64()
                .ok_or("missing logical_time")?,
        )?;
        if !self.state.heard_pending.is_empty() {
            return Ok(None);
        }
        if !single_wake {
            self.queue_due_timers_inner(
                context["logical_time"]
                    .as_u64()
                    .ok_or("missing logical_time")?,
                recheck,
            )?;
        }
        let max_events = context["budgets"]["max_events"]
            .as_u64()
            .ok_or("missing max_events")?;
        let max_events = usize::try_from(max_events).map_err(|_| "max_events overflow")?;
        let events = self.state.router.batch(if single_wake {
            max_events.min(1)
        } else {
            max_events
        })?;
        if events.is_empty() {
            return Ok(None);
        }
        self.require_work_execution_supported()?;
        let mut next = self.state.clone();
        next.runtime.records.spill_to(self.store.spill());
        let mut inputs = context.clone();
        next.work_attempt_origin = if context["grants"]
            .as_array()
            .is_some_and(|g| g.iter().any(|g| g == "intent.request"))
        {
            self.work_origin()?
        } else {
            None
        };
        #[cfg(feature = "private-ownership-foundation")]
        self.private_step_note(&mut next, &events, context);
        if let Some(staged) = next.staged_boundary.take() {
            next.staged_heard_provenance.clear();
            let mut changes = staged.changes;
            changes.extend(
                inputs["boundary"]
                    .as_array()
                    .ok_or("missing boundary")?
                    .iter()
                    .cloned(),
            );
            inputs["boundary"] = json!(changes);
        }
        Self::check_work_inputs(&self.state, &events, &inputs)?;
        inputs["coglet"] = next.runtime.manifest["id"].clone();
        inputs["step"] = json!(next.runtime.step);
        inputs["previous"] = next.runtime.previous.clone();
        inputs["events"] = json!(events);
        self.check_calibrated_work_inputs(&inputs)?;
        Ok(Some((inputs, events, next)))
    }

    /// Host-side consequences of a recorded step, shared by all commit paths.
    pub(super) fn consume_attempt(
        next: &mut ServiceState,
        events: &[Value],
        result: &Value,
        _before: &Snapshot,
    ) -> Result<()> {
        Self::retain_work_origins(next, &result["journal"])?;
        // Candidate predates the durable begin frame. Publish both boundaries
        // atomically with the actual outcome, not with successful engine entry.
        if let Some(managed) = &mut next.managed {
            managed.policy_begin()?;
            managed.policy_result(&result["journal"])?;
        }
        for action in result["journal"]["actions"]
            .as_array()
            .ok_or("missing committed actions")?
        {
            next.dispatch_order
                .push(action["id"].as_str().ok_or("missing action id")?.to_owned());
        }
        next.router.consume(events.len())?;
        #[cfg(feature = "device")]
        for action in result["journal"]["actions"]
            .as_array()
            .ok_or("missing committed actions")?
        {
            Self::reject_receiver_guest_collision(next, action)?;
        }
        next.private_events
            .retain(|_, lease| !events.iter().any(|event| event == &lease.event));
        #[cfg(feature = "device")]
        Self::receiver_finish_step(next, result, _before)?;
        Ok(())
    }

    pub fn run_next(&mut self, context: &Value, engine: &mut impl Engine) -> Result<Option<Value>> {
        if guest_read::selected(&self.state.runtime.manifest) {
            return Err("ABI 1.2 requires native execution custody".into());
        }
        if self.code_pending() {
            return Ok(None);
        }
        self.require_deliverable()?;
        let Some((inputs, events, mut next)) = self.begin_attempt(context)? else {
            return Ok(None);
        };
        let mut attempt = DurableAttempt {
            engine,
            store: &mut self.store,
            before: &self.state,
            work_origin: next.work_attempt_origin.clone(),
            entered: None,
            authorized: None,
        };
        let result = next.runtime.step(&inputs, &mut attempt);
        let entered = attempt.entered;
        let saved = entered.as_ref().and_then(|_| self.store.saved_state());
        let committed: Result<Value> = (|| {
            let result = result?;
            Self::consume_attempt(&mut next, &events, &result, &self.state.runtime.files)?;
            let logs = Self::take_step_logs(&mut next.runtime)?;
            let state = serde_json::to_value(&next).map_err(|e| e.to_string())?;
            if crate::hash_upgrade::database_version(&inputs["version"]) {
                // Replay-shaped inputs adopt a supplied projection rather than
                // a record validated by the ordinary step builder.
                self.store
                    .commit_with_logs(&state, Some(&result["journal"]), &logs)?;
            } else {
                self.store.commit_with_logs_validated(
                    std::borrow::Cow::Owned(state),
                    Some(&result["journal"]),
                    &logs,
                )?;
            }
            Ok(result)
        })();
        if committed.is_err() {
            self.restore_failed_attempt(entered, saved.as_deref())?;
        }
        let result = committed?;
        self.state = next;
        Ok(Some(result))
    }

    /// Durable engine entry publishes begin counters to the WAL. Restore them
    /// on *any* later error, retaining the fence even if commit itself failed.
    pub(super) fn restore_failed_attempt(
        &mut self,
        entered: Option<Value>,
        saved: Option<&Value>,
    ) -> Result<()> {
        if let Some(inputs) = entered {
            if let Some(saved) = saved {
                self.state = serde_json::from_value(saved.clone()).map_err(|e| e.to_string())?;
            }
            self.state.runtime.unresolved_attempt = Some(inputs);
            self.state.fenced_staged_prefix = Some(
                self.state
                    .staged_boundary
                    .as_ref()
                    .map_or(0, |s| s.changes.len()),
            );
        }
        Ok(())
    }

    /// The committed step's ordered appends, taken out of the runtime so they
    /// are handed to exactly one commit as explicit custody.
    pub(crate) fn take_step_logs(runtime: &mut Runtime) -> Result<crate::log_stream::Delta> {
        crate::log_stream::Delta::from_appends(&std::mem::take(&mut runtime.step_logs))
    }

    /// Atomically retain timer wake and shared source sequence before execution.
    /// A full router defers firing without discarding or reordering admitted input.
    pub fn queue_due_timers(&mut self, now: u64) -> Result<()> {
        #[cfg(feature = "native-engine")]
        if self.entry_authority.is_some() {
            return Err("use queue_due_timers_current without service custody".into());
        }
        self.queue_due_timers_inner(now, &|| Ok(()))
    }

    pub(crate) fn queue_due_timers_inner(
        &mut self,
        now: u64,
        recheck: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        #[cfg(feature = "device")]
        let stepping = self.receiver_step_active();
        #[cfg(not(feature = "device"))]
        let stepping = false;
        if !stepping {
            self.require_managed_running()?;
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("timers deferred until attempt reconciliation".into());
        }
        // Stamped under the service lock; see `stage_inbox`.
        let now = now.max(self.state.runtime.time);
        let mut due: Vec<_> = self
            .state
            .runtime
            .pending_timers
            .values()
            .filter(|timer| timer["at"].as_u64().unwrap() <= now)
            .cloned()
            .collect();
        // Most steps have no due timer; do not copy the retained state for them.
        if due.is_empty() {
            return Ok(());
        }
        let mut next = self.state.clone();
        due.sort_by_key(|timer| {
            (
                timer["at"].as_u64().unwrap(),
                timer["id"].as_str().unwrap().to_owned(),
            )
        });
        let mut changed = false;
        for timer in due {
            if next.router.events().any(|event| {
                event["kind"] == "runtime.timer" && event["payload"]["id"] == timer["id"]
            }) {
                continue;
            }
            if next.router.is_full() {
                break;
            }
            let seq = next.runtime.next_source_seq;
            next.runtime.next_source_seq =
                seq.checked_add(1).ok_or("runtime source seq exhausted")?;
            next.router
                .enqueue(json!({"source":next.runtime.manifest["id"],
                "kind":"runtime.timer","seq":seq,"logical_time":now,
                "payload":{"id":timer["id"],"at":timer["at"]},"correlation_id":timer["id"]}))?;
            changed = true;
        }
        if changed {
            next.runtime.time = now;
            if let Some(staged) = &mut next.staged_boundary {
                staged.runtime.time = now;
                staged.runtime.next_source_seq = next.runtime.next_source_seq;
            }
            recheck()?;
            self.store.commit(
                &serde_json::to_value(&next).map_err(|e| e.to_string())?,
                None,
            )?;
            self.state = next;
        }
        Ok(())
    }

    /// Persist a trailing boundary and any new inbox wakes in one transaction.
    /// Seals this trace segment: promotion/new recording must carry host state.
    pub fn seal_boundary(
        &mut self,
        trace_id: &Value,
        logical_time: u64,
        changes: &[Value],
    ) -> Result<Value> {
        if guest_read::selected(&self.state.runtime.manifest) {
            return Err("guest read archive is private".into());
        }
        self.seal_boundary_inner(trace_id, logical_time, changes)
    }

    /// Seal the current ABI 1.2 segment after checking private-data release
    /// authority for its coglet and trace. Staged replies retain native custody.
    pub fn seal_guest_read_boundary(
        &mut self,
        trace_id: &Value,
        logical_time: u64,
        changes: &[Value],
        authorize: &dyn Fn(&Value, &Value) -> Result<()>,
    ) -> Result<Value> {
        if !guest_read::selected(&self.state.runtime.manifest) {
            return Err("guest read profile required".into());
        }
        validate("correlation-id", trace_id)?;
        authorize(&self.state.runtime.manifest["id"], trace_id)?;
        self.seal_boundary_inner(trace_id, logical_time, changes)
    }

    pub(super) fn seal_boundary_inner(
        &mut self,
        trace_id: &Value,
        logical_time: u64,
        changes: &[Value],
    ) -> Result<Value> {
        self.refuse_unjoined_work()?;
        self.guard_gateway_trace(trace_id)?;
        if changes
            .iter()
            .any(|change| change["method"] == guest_read::REPLY)
        {
            return Err("guest read replies require native custody".into());
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("unresolved attempt prevents sealing".into());
        }
        let old_count =
            crate::boundary::inbox_shared(&self.state.runtime.files, self.state.contract_profile)?
                .len();
        let mut next = self.state.clone();
        // Both terminal receipts and ordinary authenticated hub.inbox appends
        // reserve their wake while staging. Sealing must queue only appends
        // supplied by this call, not duplicate already durable queued wakes.
        let staged_count = next
            .staged_boundary
            .as_ref()
            .map(|s| {
                s.changes
                    .iter()
                    .filter(|c| {
                        matches!(
                            c["method"].as_str(),
                            Some("runtime.receipt" | "hub.inbox" | guest_read::REPLY)
                        )
                    })
                    .count()
            })
            .unwrap_or(0);
        let mut all_changes = next
            .staged_boundary
            .take()
            .map(|s| s.changes)
            .unwrap_or_default();
        all_changes.extend_from_slice(changes);
        next.runtime.records.spill_to(self.store.spill());
        let record = next
            .runtime
            .seal_boundary_inner(trace_id, logical_time, &all_changes)?;
        let messages = crate::boundary::inbox_shared(&next.runtime.files, next.contract_profile)?;
        for message in &messages[old_count + staged_count..] {
            let seq = next.runtime.next_source_seq;
            next.runtime.next_source_seq =
                seq.checked_add(1).ok_or("runtime source seq exhausted")?;
            next.router.enqueue(json!({"source":next.runtime.manifest["id"],"kind":"runtime.inbox",
                "seq":seq,"logical_time":logical_time,"payload":{"index":message["index"],"id":message["id"]},
                "correlation_id":message["event"]["correlation_id"]}))?;
        }
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            Some(&record),
        )?;
        self.state = next;
        Ok(record)
    }

    /// Sticky containment refuses all history exports, even on device-less
    /// reopen or after a code cut. Another archive API grants no disclosure.
    pub(crate) fn require_uncontained_browser_export(&self) -> Result<()> {
        if self.state.browser_custody.contained {
            return Err("permission_denied".into());
        }
        Ok(())
    }
    pub fn queued(&self) -> usize {
        self.state.router.len()
    }
    /// Generic journal access excludes contained browser and private ABI 1.2 histories.
    /// `guest_read_records` separately authorizes ABI 1.2, never browser export.
    pub fn records(&self) -> &[Value] {
        if self.state.browser_custody.contained
            || guest_read::selected(&self.state.runtime.manifest)
            || self
                .state
                .completed_segments
                .iter()
                .any(|segment| guest_read::selected(&segment.initial_setup["manifest"]))
        {
            return &[];
        }
        self.store.records()
    }

    /// Read the durable ABI 1.2 journal for one authorized trace.
    pub fn guest_read_records(
        &self,
        trace_id: &Value,
        authorize: &dyn Fn(&Value, &Value) -> Result<()>,
    ) -> Result<&[Value]> {
        self.require_uncontained_browser_export()?;
        validate("correlation-id", trace_id)?;
        let mut offset = 0;
        for segment in &self.state.completed_segments {
            if &segment.trace_id == trace_id
                && guest_read::selected(&segment.initial_setup["manifest"])
            {
                authorize(&segment.initial_setup["manifest"]["id"], trace_id)?;
                return Ok(&self.store.records()[offset..segment.end]);
            }
            offset = segment.end;
        }
        let runtime = &self.state.runtime;
        if !guest_read::selected(&runtime.manifest) || runtime.trace_id.as_ref() != Some(trace_id) {
            return Err("unknown guest read segment".into());
        }
        authorize(&runtime.manifest["id"], trace_id)?;
        Ok(&self.store.records()[offset..])
    }
}
