//! Queue-side recovery constraints in addition to journal host reconstruction.
use crate::ContractProfileExt;
use super::*;
use crate::phase_evidence::{Phase, mark};
use std::collections::BTreeSet;

impl RuntimeService {
    /// Local health and the deferred revoke recorder need committed writer
    /// custody, not merely the coordinator mutex. Wait only for the detached
    /// WAL handoff, releasing the coordinator so peer health/teardown progress.
    /// Never call while holding SQL authority or on a surface transport thread;
    /// other competing appends retain their fail-closed retryable backpressure.
    #[cfg(feature = "device")]
    pub(crate) fn lock_committed(
        service: &std::sync::Mutex<Self>,
    ) -> Result<std::sync::MutexGuard<'_, Self>> {
        Self::lock_committed_observed(service, || {})
    }

    #[cfg(any(feature = "device", all(test, feature = "native-engine")))]
    pub(super) fn lock_committed_observed(
        service: &std::sync::Mutex<Self>,
        mut waiting: impl FnMut(),
    ) -> Result<std::sync::MutexGuard<'_, Self>> {
        let mut locked = service.lock().map_err(|_| "runtime service poisoned")?;
        while locked.recovery_in_progress() {
            let finished = locked.recovery_finished.clone();
            waiting();
            locked = finished
                .wait(locked)
                .map_err(|_| "runtime service poisoned")?;
        }
        Ok(locked)
    }

    pub(crate) fn recovery_in_progress(&self) -> bool {
        self.store.commit_in_progress()
    }

    /// The original worker retains the sole WAL writer while recovery runs.
    /// Committed observations remain available; other appends are refused until
    /// the writer and its derived state are installed together. Heartbeats only
    /// change ephemeral source leases, never this frozen committed basis.
    #[cfg(feature = "native-engine")]
    pub(super) fn recover_detached_shared(
        service: &std::sync::Arc<std::sync::Mutex<Self>>,
        record: &Value,
        logs: &[crate::LogAppend],
    ) -> Result<()> {
        let commit_gate = service
            .lock()
            .map_err(|_| "runtime service poisoned")?
            .surface_commit_gate
            .clone();
        let _commit = commit_gate
            .lock()
            .map_err(|_| "surface commit gate poisoned")?;
        let (basis, mut store) = {
            let mut locked = service.lock().map_err(|_| "runtime service poisoned")?;
            locked.guard_gateway_recovery(record)?;
            if legacy_version(&locked.state.runtime.manifest["version"]) {
                locked.recover_detached_attempt_with_logs(record, logs)?;
                locked.observe_durable_guest_result(record);
                return Ok(());
            }
            // A live socket must never need to establish (and fsync) an anchor
            // while this writer is away. Establish it before the handoff.
            locked.supervised_now()?;
            let basis = locked.state.clone();
            (basis, locked.store.detach_writer()?)
        };
        let phase = store.phase_sink();
        let mut outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            mark(&phase, Phase::ReconcileEnter);
            let result = Self::reconcile_attempt_inner(
                &basis,
                &store,
                record,
                basis.contract_profile == crate::ContractProfile::Surface01,
            );
            let mut next = crate::phase_evidence::returned(&phase, Phase::ReconcileReturn, result)?;
            next.runtime.step_logs.clear();
            let delta = crate::log_stream::Delta::from_appends(logs)?;
            mark(&phase, Phase::SerdeEnter);
            let value = crate::phase_evidence::returned(
                &phase,
                Phase::SerdeReturn,
                serde_json::to_value(&next).map_err(|e| e.to_string()),
            )?;
            store.commit_with_logs(&value, Some(record), &delta)?;
            Ok::<_, String>(next)
        }));
        let (retired_store, retired_state, result, panic) = loop {
            let mut locked = service.lock().map_err(|_| "runtime service poisoned")?;
            if let Ok(Ok(next)) = &mut outcome
                && !locked.pending_surface_purges.is_empty()
            {
                let purges = std::mem::take(&mut locked.pending_surface_purges);
                drop(locked);
                let cleanup = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut changed = false;
                    for (surface, epoch, keep) in &purges {
                        let purged = Self::purged_surface_state(next, surface, *epoch, *keep)?;
                        if let Some(purged) = purged {
                            *next = purged;
                            changed = true;
                        }
                    }
                    if changed {
                        store.commit(
                            &serde_json::to_value(&*next).map_err(|e| e.to_string())?,
                            None,
                        )?;
                    }
                    Ok::<_, String>(())
                }));
                match cleanup {
                    Ok(Ok(())) => continue,
                    other => {
                        service
                            .lock()
                            .map_err(|_| "runtime service poisoned")?
                            .pending_surface_purges
                            .extend(purges);
                        store.poison();
                        outcome = match other {
                            Ok(Err(error)) => Ok(Err(error)),
                            Err(panic) => Err(panic),
                            Ok(Ok(())) => unreachable!(),
                        };
                        continue;
                    }
                }
            }
            if outcome.is_err() || !locked.pending_surface_purges.is_empty() {
                store.poison();
            }
            let (outcome, panic) = match outcome {
                Ok(result) => (result, None),
                Err(panic) => (Err("detached recovery panicked".into()), Some(panic)),
            };
            let old_store = std::mem::replace(&mut locked.store, store);
            // Notify under the same mutex used by the wait predicate, including
            // failed/poisoned recovery: waiters must wake and fail closed there.
            locked.recovery_finished.notify_all();
            let (old_state, result) = match outcome {
                Ok(next) => {
                    let old = std::mem::replace(&mut locked.state, next);
                    locked.observe_durable_guest_result(record);
                    (Some(old), Ok(()))
                }
                Err(error) => (None, Err(error)),
            };
            break (old_store, old_state, result, panic);
        };
        // Destruction of large superseded snapshots is not coordinator work.
        drop((retired_store, retired_state, basis));
        if let Some(panic) = panic {
            std::panic::resume_unwind(panic);
        }
        result
    }

    pub(super) fn attempted_ordinals(state: &ServiceState) -> Result<BTreeSet<u64>> {
        let Some(inputs) = &state.runtime.unresolved_attempt else {
            return Ok(BTreeSet::new());
        };
        let events = inputs["events"]
            .as_array()
            .ok_or("missing attempted batch")?;
        if events.is_empty() || state.router.batch(events.len())? != *events {
            return Err("attempt reservation differs from durable router prefix".into());
        }
        if inputs["coglet"] != state.runtime.manifest["id"]
            || inputs["step"] != state.runtime.step
            || inputs["previous"] != state.runtime.previous
            || state
                .runtime
                .trace_id
                .as_ref()
                .is_some_and(|id| id != &inputs["trace_id"])
            || inputs["logical_time"]
                .as_u64()
                .is_none_or(|t| t < state.runtime.time)
        {
            return Err("attempt reservation differs from durable journal head".into());
        }
        // Run the same no-guest preflight as a live step on a disposable clone.
        // The probe stops at admission; it cannot consume or execute an attempt.
        struct Probe(bool);
        impl Engine for Probe {
            fn admit(&mut self, _: &Value, _: &StepHost) -> Result<()> {
                self.0 = true;
                Err("recovery preflight complete".into())
            }
            fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
                unreachable!("recovery preflight cannot execute guest")
            }
        }
        validate("engine", &inputs["engine"])?;
        inputs["seed"].as_u64().ok_or("invalid attempted seed")?;
        for grant in inputs["grants"]
            .as_array()
            .ok_or("invalid attempted grants")?
        {
            state.contract_profile.validate("capability-name", grant)?;
        }
        let mut candidate = state.runtime.clone();
        candidate.unresolved_attempt = None;
        let mut probe = Probe(false);
        let result = candidate.step(inputs, &mut probe);
        if !probe.0 {
            return Err(format!("invalid attempted input: {}", result.unwrap_err()));
        }
        Ok(state
            .router
            .entries()
            .take(events.len())
            .map(|(n, _)| *n)
            .collect())
    }
    /// Reconcile a fenced attempt from the original worker's authenticated,
    /// complete journal observation. The caller owns authentication/custody;
    /// this API checks identity and all host transitions, NOT guest execution.
    /// No missing usage is synthesized and no guest is invoked. Without such
    /// evidence the attempt remains fenced indefinitely.
    pub fn recover_attempt(&mut self, record: &Value) -> Result<()> {
        self.recover_attempt_with_logs(record, &[])
    }

    /// `recover_attempt` plus the authenticated original worker's ordered
    /// `/logs` appends for the step. The record alone cannot reveal append
    /// order across files, so a recovery whose derived output grows `/logs`
    /// REQUIRES these appends; none are ever synthesized from the output or a
    /// directory scan. They are byte-validated against the derived output
    /// before commit: per file, in order, each entry starts at the file's
    /// current length and the old content plus the appended bytes must equal
    /// the derived content exactly. With no growth `logs` must be empty and
    /// this is the record-only recovery.
    pub fn recover_attempt_with_logs(
        &mut self,
        record: &Value,
        logs: &[crate::LogAppend],
    ) -> Result<()> {
        self.refuse_unjoined_work()?;
        self.guard_gateway_recovery(record)?;
        let historical = legacy_version(&self.state.runtime.manifest["version"]);
        historical_scope(historical, || self.recover_attempt_inner(record, logs))?;
        self.upgrade_hash_if_ready()
    }

    fn recover_attempt_inner(&mut self, record: &Value, logs: &[crate::LogAppend]) -> Result<()> {
        if !self.store.is_healthy() {
            return Err("WAL must be reopened before attempt reconciliation".into());
        }
        let next = Self::reconcile_attempt(&self.state, &self.store, record)?;
        self.publish_recovered_attempt(next, record, logs)
    }

    /// Record-only detached recovery (no `/logs` growth), kept for callers
    /// and tests that observe steps without log custody.
    #[cfg(all(feature = "native-engine", test))]
    pub(super) fn recover_detached_attempt(&mut self, record: &Value) -> Result<()> {
        self.recover_detached_attempt_with_logs(record, &[])
    }

    /// Only the original in-process detached worker uses its validated live
    /// prefix. External recovery and database collaborators still reconstruct
    /// the full journal; no caller-supplied flag can select this route.
    /// Detached-owned logs are the original worker's own ordered appends,
    /// validated byte for byte against the derived output by the recovery
    /// commit; with no `/logs` growth this is the record-only recovery.
    #[cfg(feature = "native-engine")]
    pub(super) fn recover_detached_attempt_with_logs(
        &mut self,
        record: &Value,
        logs: &[crate::LogAppend],
    ) -> Result<()> {
        self.refuse_unjoined_work()?;
        self.recover_detached_attempt_current(record, logs, &|| Ok(()))
    }
    #[cfg(feature = "native-engine")]
    pub(super) fn recover_detached_attempt_current(
        &mut self,
        record: &Value,
        logs: &[crate::LogAppend],
        recheck: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        self.check_calibrated_work_result(record)?;
        self.guard_gateway_recovery(record)?;
        if self.state.contract_profile != crate::ContractProfile::Surface01
            || legacy_version(&self.state.runtime.manifest["version"])
        {
            return self.recover_attempt_with_logs(record, logs);
        }
        if !self.store.is_healthy() {
            return Err("WAL must be reopened before attempt reconciliation".into());
        }
        let phase = self.store.phase_sink();
        mark(&phase, Phase::ReconcileEnter);
        let result = Self::reconcile_attempt_inner(&self.state, &self.store, record, true);
        let next = crate::phase_evidence::returned(&phase, Phase::ReconcileReturn, result)?;
        self.publish_recovered_attempt_current(next, record, logs, recheck)
    }

    fn publish_recovered_attempt(
        &mut self,
        next: ServiceState,
        record: &Value,
        logs: &[crate::LogAppend],
    ) -> Result<()> {
        self.publish_recovered_attempt_current(next, record, logs, &|| Ok(()))
    }
    fn publish_recovered_attempt_current(
        &mut self,
        mut next: ServiceState,
        record: &Value,
        logs: &[crate::LogAppend],
        recheck: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let pending_work = self.retain_work_result(&mut next, record)?;
        // Whatever order replay derived is not authoritative: only the
        // caller-supplied original order is, and it is validated by the commit.
        next.runtime.step_logs.clear();
        let delta = crate::log_stream::Delta::from_appends(logs)?;
        let phase = self.store.phase_sink();
        mark(&phase, Phase::SerdeEnter);
        let result = serde_json::to_value(&next).map_err(|e| e.to_string());
        let value = crate::phase_evidence::returned(&phase, Phase::SerdeReturn, result)?;
        recheck()?;
        self.check_calibrated_work_result(record)?;
        self.store.commit_with_logs(&value, Some(record), &delta)?;
        self.state = next;
        if !pending_work {
            self.active_work_request = None;
        }
        Ok(())
    }

    /// Pure host-state transition for an authenticated attempt observation:
    /// `journal` holds the complete WAL record list. Shared by ABI 0.1 recovery and
    /// by the ABI 0.2 journal collaborator so both derive state identically. The
    /// record may be a 0.2 projection, never an unvalidated external value.
    pub(super) fn reconcile_attempt(
        state: &ServiceState,
        journal: &DurableStore,
        record: &Value,
    ) -> Result<ServiceState> {
        if state.runtime.unresolved_attempt.as_ref().is_some_and(|i| {
            i["events"].as_array().is_some_and(|es| {
                es.iter()
                    .any(|e| Self::check_work_assignment_ingress(state, e).is_err())
            })
        }) {
            return Err(
                "permission_denied: calibrated Work recovery requires current native join".into(),
            );
        }
        Self::reconcile_attempt_inner(state, journal, record, false)
    }

    fn reconcile_attempt_inner(
        state: &ServiceState,
        journal: &DurableStore,
        record: &Value,
        live_prefix: bool,
    ) -> Result<ServiceState> {
        Self::attempted_ordinals(state)?;
        let inputs = state
            .runtime
            .unresolved_attempt
            .as_ref()
            .ok_or("no unresolved engine attempt")?;
        for key in [
            "trace_id",
            "coglet",
            "step",
            "previous",
            "logical_time",
            "seed",
            "engine",
            "budgets",
            "grants",
            "events",
            "boundary",
            "read_context",
        ] {
            if record.get(key) != inputs.get(key) {
                return Err(format!("recovered attempt input mismatch: {key}"));
            }
        }
        let count = inputs["events"]
            .as_array()
            .ok_or("missing attempted events")?
            .len();
        if state.router.batch(count)? != *inputs["events"].as_array().unwrap() {
            return Err("recovered attempt no longer matches retained router prefix".into());
        }
        let mut recovered = if live_prefix {
            state.runtime.observed_successor(record)?
        } else {
            let offset = state.completed_segments.last().map_or(0, |s| s.end);
            if offset > journal.record_count() {
                return Err("completed segment cutoff exceeds the journal".into());
            }
            // Only this replay needs whole records; none is retained after it.
            let mut records = journal.records_from(offset);
            records.push(record.clone());
            let mut replayed = Runtime::reconstruct(&state.runtime.initial_setup, &records)?;
            // Replay matched each record against the store's, so share the
            // store's rows: spilling the replayed copies would write the whole
            // history to the scratch file again on every step.
            replayed.records = record_history::RecordHistory::adopt(journal.history(offset));
            replayed.records.push(record.clone());
            replayed
        };
        recovered.next_source_seq = recovered.next_source_seq.max(state.runtime.next_source_seq);
        recovered.time = recovered.time.max(state.runtime.time);
        recovered.retained_blobs = state.runtime.retained_blobs.clone();
        // Mailboxes and acknowledgement offsets are WAL host custody, not
        // derived guest files/journal state. Preserve the committed snapshot;
        // recovery consumes only the exact reserved supervisor router prefix.
        let mut next = state.clone();
        Self::retain_work_origins(&mut next, record)?;
        next.runtime = recovered;
        // A detached step is adopted here, not from `begin_attempt`.
        next.runtime.records.spill_to(journal.spill());
        Self::retire_browser_attempt_outputs(&mut next);
        if let Some(managed) = &mut next.managed {
            // The actual begin is already durable: reconcile only its outcome.
            managed.policy_result(record)?;
        }
        next.staged_boundary = None;
        next.fenced_staged_prefix = None;
        next.router.consume(count)?;
        next.private_events
            .retain(|_, lease| !inputs["events"].as_array().unwrap().contains(&lease.event));
        for action in record["actions"]
            .as_array()
            .ok_or("missing recovered actions")?
        {
            #[cfg(feature = "device")]
            Self::reject_receiver_guest_collision(&mut next, action)?;
            next.dispatch_order
                .push(action["id"].as_str().ok_or("missing action ID")?.to_owned());
        }
        #[cfg(feature = "device")]
        Self::receiver_finish_step(&mut next, &json!({"journal":record}), &state.runtime.files)?;
        Self::finish_pending_stops(&mut next, journal.step_count() as u64)?;
        Ok(next)
    }

    /// Every own-source reservation is retained either in a consumed batch,
    /// the router, or a host-appended inbox line. Segment headers are not a
    /// sequence authority; examine the entire immutable WAL, not just its tail.
    pub(super) fn validate_source_reservations(
        state: &ServiceState,
        root: &Runtime,
        records: &[Value],
    ) -> Result<()> {
        let owner = &state.runtime.manifest["id"];
        let mut sequences = BTreeSet::new();
        let mut observe = |event: &Value| -> Result<()> {
            if &event["source"] == owner {
                let seq = event["seq"].as_u64().ok_or("invalid source sequence")?;
                if !sequences.insert(seq) {
                    return Err("recovered source reservation reused".into());
                }
            }
            Ok(())
        };
        for record in records {
            for event in record["events"].as_array().into_iter().flatten() {
                observe(event)?;
            }
        }
        for event in state.router.events() {
            observe(event)?;
        }
        #[cfg(feature = "device")]
        for event in Self::receiver_action_events(state) {
            observe(event)?;
        }
        #[cfg(feature = "device")]
        for event in Self::receiver_retired_wakes(state) {
            if &event["source"] != owner {
                return Err("invalid retired wake source".into());
            }
            observe(event)?;
        }
        let runtime = state
            .staged_boundary
            .as_ref()
            .map(|s| &s.runtime)
            .unwrap_or(&state.runtime);
        // Initial inbox contents are supplied state, not reservations made by
        // this coordinator. Later lines cannot be removed or rewritten.
        let initial_count =
            crate::boundary::inbox_shared(&root.files, state.contract_profile)?.len();
        let mut external_reservations = BTreeSet::new();
        for message in crate::boundary::inbox_shared(&runtime.files, state.contract_profile)?
            .iter()
            .skip(initial_count)
        {
            let event = &message["event"];
            observe(event)?;
            if &event["source"] == owner {
                // Authenticated boundary input can advance its producer's
                // source sequence; generated timer/inbox wakes cannot do so.
                external_reservations.insert(event["seq"].as_u64().unwrap());
            }
        }
        // Wakes a checkpoint carried over were reserved in the journal before it.
        let base = state.checkpoint.as_ref().map_or(0, |b| b.source_seq);
        let mut next = base;
        for seq in sequences.into_iter().filter(|seq| *seq >= base) {
            if seq != next && !external_reservations.contains(&seq) {
                return Err("recovered source reservations have a gap".into());
            }
            next = seq.checked_add(1).ok_or("source sequence exhausted")?;
        }
        if state.runtime.next_source_seq != next || runtime.next_source_seq != next {
            return Err("recovered source highwater differs from retained reservations".into());
        }
        Ok(())
    }

    pub(super) fn validate_queued_wakes(state: &ServiceState) -> Result<()> {
        let runtime = state
            .staged_boundary
            .as_ref()
            .map(|s| &s.runtime)
            .unwrap_or(&state.runtime);
        let inbox = crate::boundary::inbox_shared(&runtime.files, state.contract_profile)?;
        let mut inbox_indices = Vec::new();
        let mut timers = BTreeSet::new();
        let mut source_sequences = BTreeSet::new();
        for event in state.router.events() {
            let kind = event["kind"].as_str().ok_or("missing event kind")?;
            if matches!(kind, "action.outcome" | "llm.reply") {
                return Err("recovered direct terminal/provider event bypasses inbox".into());
            }
            if event["source"] == runtime.manifest["id"] {
                let seq = event["seq"].as_u64().ok_or("missing wake sequence")?;
                if seq >= runtime.next_source_seq || !source_sequences.insert(seq) {
                    return Err("recovered wake sequence is unreserved/duplicate".into());
                }
            }
            match kind {
                #[cfg(feature = "device")]
                "runtime.manage_step" | "runtime.debug_step" => {
                    if !Self::receiver_valid_manage_wake(state, event) {
                        return Err("recovered manage-step wake has no original operation".into());
                    }
                }
                "runtime.inbox" => {
                    let index = event["payload"]["index"]
                        .as_u64()
                        .ok_or("missing inbox index")?;
                    let message = inbox
                        .get(usize::try_from(index).map_err(|_| "inbox index overflow")?)
                        .ok_or("recovered inbox wake has no line")?;
                    if event["source"] != runtime.manifest["id"]
                        || !runtime.inbox_wakes.contains(&index)
                        || event["payload"] != json!({"index":index,"id":message["id"]})
                        || event["correlation_id"] != message["event"]["correlation_id"]
                        || inbox_indices
                            .last()
                            .is_some_and(|previous| *previous >= index)
                    {
                        return Err("recovered inbox wake binding/order mismatch".into());
                    }
                    inbox_indices.push(index);
                }
                "runtime.timer" => {
                    let id = event["payload"]["id"].as_str().ok_or("missing timer ID")?;
                    let timer = runtime
                        .pending_timers
                        .get(id)
                        .ok_or("recovered timer wake has no pending request")?;
                    if event["source"] != runtime.manifest["id"]
                        || event["payload"] != json!({"id":timer["id"],"at":timer["at"]})
                        || event["correlation_id"] != timer["id"]
                        || timer["at"].as_u64().unwrap() > event["logical_time"].as_u64().unwrap()
                        || event["logical_time"].as_u64().unwrap() > runtime.time
                        || !timers.insert(id)
                    {
                        return Err("recovered timer wake binding/time mismatch".into());
                    }
                }
                _ if kind.starts_with("runtime.") => {
                    return Err("unrecognized queued runtime event".into());
                }
                _ => (),
            }
        }
        if inbox_indices != runtime.inbox_wakes.iter().copied().collect::<Vec<_>>() {
            return Err("recovered pending inbox wake missing from router".into());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../live_replay_differential_tests.rs"]
mod live_replay_differential_tests;
