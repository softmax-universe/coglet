//! One manage step uses the ordinary fenced engine attempt. Neither
//! persisted running state nor production budgets are relaxed for single-step.
use super::*;

impl RuntimeService {
    #[cfg(feature = "native-engine")]
    pub(crate) fn receiver_database_pending(&self) -> Option<Value> {
        let id = self.state.receiver.pending.first()?;
        let op = self.state.receiver.operations.get(id)?;
        (op.scope.method == "manage.step").then(|| op.request.clone())
    }

    #[cfg(feature = "native-engine")]
    pub(crate) fn receiver_prepare_database_step(
        &mut self,
        id: &str,
        schedule: &native_engine::NativeSchedule,
        grants: &[String],
        authorized: &dyn Fn() -> Result<()>,
    ) -> Result<Option<Value>> {
        let result = self.receiver_prepare_database_step_inner(id, schedule, grants, authorized);
        if let Err(error) = &result
            && !self.has_unresolved_attempt()
        {
            self.receiver_apply(id, &|| Err(error.clone()))?;
        }
        result
    }

    #[cfg(feature = "native-engine")]
    fn receiver_prepare_database_step_inner(
        &mut self,
        id: &str,
        schedule: &native_engine::NativeSchedule,
        grants: &[String],
        authorized: &dyn Fn() -> Result<()>,
    ) -> Result<Option<Value>> {
        authorized()?;
        if self.code_pending() {
            return Ok(None);
        }
        if self.entry_authority.is_some()
            || self.detached_execution
            || self.native.is_some()
            || self.state.runtime.unresolved_attempt.is_some()
        {
            return Err("unavailable".into());
        }
        if self.state.receiver.pending.first().map(String::as_str) != Some(id)
            || !self.managed_paused()
        {
            return Err("conflict".into());
        }
        let now = self.supervised_now()?;
        let mut next = self.state.clone();
        if next
            .receiver
            .active_step
            .as_deref()
            .is_some_and(|old| old != id)
        {
            return Err("conflict".into());
        }
        next.receiver.active_step = Some(id.into());
        next.runtime.time = now;
        if let Some(staged) = &mut next.staged_boundary {
            staged.runtime.time = now;
        }
        if next.router.is_empty() {
            let seq = next.runtime.next_source_seq;
            next.runtime.next_source_seq = seq.checked_add(1).ok_or("resource_exhausted")?;
            if let Some(staged) = &mut next.staged_boundary {
                staged.runtime.next_source_seq = next.runtime.next_source_seq;
            }
            next.router.enqueue(
                json!({"source":next.runtime.manifest["id"],"kind":"runtime.manage_step",
                "seq":seq,"logical_time":now,"payload":{},"correlation_id":id}),
            )?;
        }
        authorized()?;
        self.commit_receiver(next)?;
        let seed = u64::from_str_radix(
            &digest(&cbor(&json!([schedule.seed, self.state.runtime.step]))?)[..16],
            16,
        )
        .map_err(|e| e.to_string())?;
        let trace = self
            .state
            .runtime
            .trace_id
            .clone()
            .unwrap_or_else(|| json!(schedule.trace_id));
        self.manage_executing = true;
        Ok(Some(
            json!({"trace_id":trace,"logical_time":now,"seed":seed,
            "budgets":self.state.runtime.manifest["budgets"],"grants":grants,"boundary":[]}),
        ))
    }

    #[cfg(feature = "native-engine")]
    pub(crate) fn receiver_database_denied(&mut self, id: &str) -> Result<()> {
        // Ordinary receiver_apply refuses unknown/entered attempts. Never turn
        // a possibly committed DB decision into a fabricated terminal denial.
        self.receiver_apply(id, &|| Err("permission_denied".into()))
    }

    #[cfg(feature = "native-engine")]
    pub(crate) fn receiver_database_retire(&mut self, id: &str, failed: bool) -> Result<()> {
        self.manage_executing = false;
        if failed
            && self.state.runtime.unresolved_attempt.is_none()
            && self.state.receiver.pending.first().map(String::as_str) == Some(id)
        {
            self.receiver_apply(id, &|| Err("unavailable".into()))?;
        }
        Ok(())
    }

    /// Exact retained operation custody, not a caller-derived @step path.
    #[cfg(all(feature = "device", feature = "private-ownership-foundation"))]
    pub(crate) fn private_step_export_gate(
        &self,
        actor: &str,
        ticket: Option<&str>,
        id: &str,
    ) -> Result<Vec<PrivateStamp>> {
        self.require_uncontained_browser_export()?;
        let op = self
            .state
            .receiver
            .operations
            .get(id)
            .ok_or_else(|| "permission_denied".to_owned())?;
        if op.scope.method != "manage.step"
            || op.scope.actor != actor
            || op.scope.ticket.as_deref() != ticket
            || op.receipt["state"] != "applied"
        {
            return Err("permission_denied".to_owned());
        }
        let step = op.receipt["step"]
            .as_u64()
            .ok_or_else(|| "permission_denied".to_owned())?;
        let (hash, provenance) = op
            .private_completion
            .as_ref()
            .ok_or_else(|| "permission_denied".to_owned())?;
        let mut records = (self.store.record_heads().iter().enumerate())
            .filter(|(_, r)| r["step"].as_u64() == Some(step));
        let record = (records.next())
            .and_then(|(index, _)| self.store.record(index))
            .ok_or_else(|| "permission_denied".to_owned())?;
        if records.next().is_some()
            || digest(&serde_json::to_vec(&record).map_err(|_| "permission_denied".to_owned())?)
                != *hash
        {
            return Err("permission_denied".to_owned());
        }
        self.private_sources_authorized(actor, provenance)
    }

    /// Read-only archive of a quiescent boundary for the trusted local receipt
    /// seam. Never exports (or seals) while a staged boundary, unresolved guest
    /// attempt, unhealthy WAL or committed-but-unanswered LLM request exists, so
    /// a receipt always describes a settled turn and cannot fence later steps.
    #[cfg(feature = "native-engine")]
    pub(crate) fn receipt_trace(&self) -> Result<Option<Value>> {
        let runtime = &self.state.runtime;
        if self.state.browser_custody.contained
            || guest_read::selected(&runtime.manifest)
            || self.state.staged_boundary.is_some()
            || runtime.unresolved_attempt.is_some()
            || !runtime.pending_llm.is_empty()
            || !self.store.is_healthy()
            || runtime.records.is_empty()
        {
            return Ok(None);
        }
        let Some(trace_id) = runtime.trace_id.clone() else {
            return Ok(None);
        };
        runtime.export_trace(&trace_id).map(Some)
    }

    /// Step number of the latest committed boundary iff a manage (or retained
    /// historical) step operation is durably `applied` at exactly
    /// the newest journal record. Later free-running steps, failed/cancelled
    /// steps and targets that never stepped have no receipt obligation. This is
    /// the durable fact the receipt publisher recovers from after a crash or
    /// write failure; it is read-only and independent of any process state.
    #[cfg(feature = "native-engine")]
    pub(crate) fn receipt_step(&self) -> Option<(Value, u64)> {
        let trace = self.state.runtime.trace_id.clone()?;
        let last = Self::last_step(&self.state);
        (!self.state.runtime.records.is_empty()
            && self.state.receiver.operations.values().any(|op| {
                is_step_method(&op.scope.method)
                    && op.completed_trace.as_ref() == Some(&trace)
                    && op.receipt["state"] == "applied"
                    && op.receipt["step"].as_u64() == Some(last)
            }))
        .then_some((trace, last))
    }

    pub(in crate::execution) fn receiver_retired_wakes(state: &ServiceState) -> &[Value] {
        &state.receiver.retired_wakes
    }

    pub(super) fn receiver_retire_step(next: &mut ServiceState, id: &str) -> Result<()> {
        if next.receiver.active_step.as_deref() != Some(id) {
            return Ok(());
        }
        if next.runtime.unresolved_attempt.is_some() {
            return Err("unavailable".into());
        }
        next.receiver.active_step = None;
        let removed: Vec<_> = next
            .router
            .entries()
            .filter(|(_, e)| {
                matches!(
                    e["kind"].as_str(),
                    Some("runtime.manage_step" | "runtime.debug_step")
                ) && e["correlation_id"] == id
            })
            .map(|(n, e)| (*n, e.clone()))
            .collect();
        next.router
            .retain_ordinals(|n| !removed.iter().any(|(old, _)| *old == n));
        next.receiver
            .retired_wakes
            .extend(removed.into_iter().map(|(_, e)| e));
        Ok(())
    }

    /// Terminal cleanup for queued ticketed writes whose exact ticket ended.
    /// Call only inside `Authority::ticket_terminal_cleanup`'s ended branch.
    /// Uses the original-scope cancel primitive: the original operation and
    /// scope are retained, nothing is applied and nothing is newly authorized.
    pub(crate) fn receiver_cancel_ended_ticket(&mut self, id: &str) -> Result<()> {
        let Some(saved) = self.state.receiver.operations.get(id) else {
            return Ok(());
        };
        let (actor, ticket) = (saved.scope.actor.clone(), saved.scope.ticket.clone());
        if saved.receipt["state"] != "queued"
            || self.state.receiver.pending.first().map(String::as_str) != Some(id)
            || self.state.runtime.unresolved_attempt.is_some()
            || ticket.is_none()
            || !matches!(saved.scope.method.as_str(), "manage.write" | "hub.inbox")
        {
            return self.receiver_apply(id, &|| Err("permission_denied".into()));
        }
        let (next, _) = self.stage_receiver_cancel(id, &actor, ticket.as_deref())?;
        self.commit_receiver(next)
    }

    #[cfg(all(
        any(test, feature = "integration-test-support"),
        feature = "private-ownership-foundation"
    ))]
    pub(crate) fn test_private_step_admit(&mut self, request: &Value) {
        let mut pause = request.clone();
        pause["method"] = json!("manage.pause");
        pause["correlation_id"] = json!("bc".repeat(16));
        self.receiver_admit(&pause).unwrap();
        self.receiver_apply(pause["correlation_id"].as_str().unwrap(), &|| Ok(()))
            .unwrap();
        self.receiver_admit(request).unwrap();
        self.state.receiver.active_step =
            Some(request["correlation_id"].as_str().unwrap().to_owned());
        self.manage_executing = true;
    }

    #[cfg(all(test, feature = "private-ownership-foundation"))]
    pub(crate) fn test_private_completion_controls(&mut self, actor: &str, id: &str) {
        let before = self.receiver_step_result(id).unwrap();
        let saved = self.state.receiver.operations[id].clone();
        self.state
            .receiver
            .operations
            .get_mut(id)
            .unwrap()
            .private_completion = None;
        assert_eq!(
            self.private_step_export_gate(actor, None, id).unwrap_err(),
            "permission_denied"
        );
        self.state
            .receiver
            .operations
            .insert(id.to_owned(), saved.clone());
        self.state
            .receiver
            .operations
            .get_mut(id)
            .unwrap()
            .private_completion
            .as_mut()
            .unwrap()
            .1
            .tainted = true;
        assert_eq!(
            self.private_step_export_gate(actor, None, id).unwrap_err(),
            "permission_denied"
        );
        self.state
            .receiver
            .operations
            .insert(id.to_owned(), saved.clone());
        self.state.receiver.operations.get_mut(id).unwrap().receipt["state"] = json!("failed");
        assert_eq!(
            self.private_step_export_gate(actor, None, id).unwrap_err(),
            "permission_denied"
        );
        self.state.receiver.operations.get_mut(id).unwrap().receipt["state"] = json!("cancelled");
        assert_eq!(
            self.private_step_export_gate(actor, None, id).unwrap_err(),
            "permission_denied"
        );
        self.state.receiver.operations.insert(id.to_owned(), saved);
        assert_eq!(self.receiver_step_result(id).unwrap(), before);
        assert!(self.private_step_export_gate(actor, None, id).is_ok());
    }

    pub(crate) fn receiver_step_result(&self, id: &str) -> Result<Value> {
        self.state
            .receiver
            .operations
            .get(id)
            .and_then(|op| op.response.clone())
            .ok_or("unavailable".into())
    }
    pub(in crate::execution) fn receiver_valid_manage_wake(
        state: &ServiceState,
        event: &Value,
    ) -> bool {
        let Some(id) = state.receiver.active_step.as_deref() else {
            return false;
        };
        state.receiver.pending.first().map(String::as_str) == Some(id)
            && state.receiver.operations.get(id).is_some_and(|op| {
                step_event(&op.scope.method) == event["kind"].as_str()
                    && op.receipt["state"] == "queued"
            })
            && event["source"] == state.runtime.manifest["id"]
            && event["payload"] == json!({})
            && event["correlation_id"] == id
    }

    pub(in crate::execution) fn receiver_step_active(&self) -> bool {
        self.manage_executing && self.state.receiver.active_step.is_some()
    }

    pub(in crate::execution) fn receiver_finish_step(
        next: &mut ServiceState,
        result: &Value,
        before: &Snapshot,
    ) -> Result<()> {
        let Some(id) = next.receiver.active_step.take() else {
            return Ok(());
        };
        if next.receiver.pending.first() != Some(&id) {
            return Err("step queue custody changed".into());
        }
        let step = result["journal"]["step"]
            .as_u64()
            .ok_or("missing step result")?;
        let saved = next
            .receiver
            .operations
            .get_mut(&id)
            .ok_or("missing step operation")?;
        let failed = result["journal"]["status"] != "committed";
        saved.receipt = mutation_receipt(
            &id,
            if failed { "failed" } else { "applied" },
            (!failed).then_some(step),
            failed.then_some("unavailable"),
        );
        saved.completed_trace = if failed {
            None
        } else {
            next.runtime.trace_id.clone()
        };
        #[cfg(feature = "private-ownership-foundation")]
        if !failed {
            saved.private_completion =
                next.private_step_provenance
                    .get(&step)
                    .cloned()
                    .map(|provenance| {
                        (
                            digest(&serde_json::to_vec(&result["journal"]).unwrap_or_default()),
                            provenance,
                        )
                    });
        }
        saved.response = Some(json!({"step":step,"receipt":saved.receipt}));
        let historical = saved.scope.method == "debug.step";
        let before_hash = if historical {
            digest(&cbor(&json!(before.files()))?)
        } else {
            before.tree_hash()?
        };
        let after_hash = if historical {
            digest(&cbor(&json!(next.runtime.files.files()))?)
        } else {
            next.runtime.files.tree_hash()?
        };
        next.receiver.audit.push(json!({"operation_id":id,"actor":saved.scope.actor,"ticket":saved.scope.ticket,
            "method":saved.scope.method,"target":saved.request["target"],"step":step,"before_hash":before_hash,
            "after_hash":after_hash,"outcome":saved.receipt["state"]}));
        next.receiver.pending.remove(0);
        Ok(())
    }

    #[cfg(feature = "native-engine")]
    pub(crate) fn receiver_prepare_native_step(
        &mut self,
        id: &str,
        grants: &Value,
        authorized: &dyn Fn() -> Result<()>,
    ) -> Result<
        Option<(
            super::super::detached::DetachedRun,
            native_engine::NativeSchedule,
            native_engine::NativeEngine,
        )>,
    > {
        authorized()?;
        if self.state.receiver.pending.first().map(String::as_str) != Some(id) {
            return Err("conflict".into());
        }
        if !self.managed_paused() {
            self.receiver_apply(id, &|| Err("conflict".into()))?;
            return Ok(None);
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("unavailable".into());
        }
        // A Hub manage grant does not pin adapter sources. ABI 1.2 requires
        // the Surface-native entry gate, so fail this receipt before reserving
        // an execution or synthesizing a wake.
        if guest_read::selected(&self.state.runtime.manifest) {
            self.receiver_apply(id, &|| Err("unavailable".into()))?;
            return Ok(None);
        }
        let Some((config, _)) = self.native.as_ref() else {
            return Err("unavailable".into());
        };
        let config = config.clone();
        let result = (|| {
            let now = self.supervised_now()?;
            let mut next = self.state.clone();
            if next
                .receiver
                .active_step
                .as_deref()
                .is_some_and(|old| old != id)
            {
                return Err("conflict".into());
            }
            next.receiver.active_step = Some(id.into());
            next.runtime.time = now;
            if let Some(staged) = &mut next.staged_boundary {
                staged.runtime.time = now;
            }
            // Only synthesize when there is no eligible input; this wake is
            // retained before guest entry and correlated to this original ID.
            if next.router.is_empty() {
                let seq = next.runtime.next_source_seq;
                next.runtime.next_source_seq = seq.checked_add(1).ok_or("resource_exhausted")?;
                if let Some(staged) = &mut next.staged_boundary {
                    staged.runtime.next_source_seq = next.runtime.next_source_seq;
                }
                next.router.enqueue(
                    json!({"source":next.runtime.manifest["id"],"kind":"runtime.manage_step",
                    "seq":seq,"logical_time":now,"payload":{},"correlation_id":id}),
                )?;
            }
            authorized()?;
            self.commit_receiver(next)?;
            let seed_bytes = cbor(&json!([config.seed, self.state.runtime.step]))?;
            let seed =
                u64::from_str_radix(&digest(&seed_bytes)[..16], 16).map_err(|e| e.to_string())?;
            let context = json!({"trace_id":config.trace_id,"logical_time":now,"seed":seed,
                "budgets":self.state.runtime.manifest["budgets"],"grants":grants,"boundary":[]});
            authorized()?;
            self.manage_executing = true;
            let run = self.prepare_detached(&context)?.ok_or("unavailable")?;
            let (config, engine) = self.native.take().ok_or("unavailable")?;
            Ok(Some((run, config, engine)))
        })();
        // An entered/unreported attempt is never retried or converted into a
        // fabricated terminal result. Reconciliation owns that original attempt.
        if result.is_err() && self.state.runtime.unresolved_attempt.is_none() {
            self.manage_executing = false;
            self.receiver_apply(id, &|| Err("unavailable".into()))?;
            return Ok(None);
        }
        result
    }

    #[cfg(feature = "native-engine")]
    pub(crate) fn receiver_restore_native(
        &mut self,
        id: &str,
        config: native_engine::NativeSchedule,
        engine: native_engine::NativeEngine,
    ) -> Result<()> {
        self.manage_executing = false;
        self.native = Some((config, engine));
        self.detached_execution = false;
        if self.state.runtime.unresolved_attempt.is_none()
            && self.state.receiver.pending.first().map(String::as_str) == Some(id)
        {
            self.receiver_apply(id, &|| Err("unavailable".into()))?;
        }
        Ok(())
    }
}
