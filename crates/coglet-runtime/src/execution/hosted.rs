//! Trusted-host direct delivery: no `SurfaceSession`, no wire, no grants.
//!
//! A hosted supervisor owns the `RuntimeService` and drives it directly with
//! `deliver_event`, `step_hosted`, `take_dispatches` and `deliver_outcome`.
//! These are NOT a second authority path. Every operation they accept must be
//! an extension operation of the pinned `TrustedExtensionCatalog` with the exact
//! direction, its schemas are checked with the same validators the surface path
//! uses, and refusals are explicit errors that leave durable state unchanged.
//! Nothing here mints, widens or replaces a grant; built-in/reserved kinds,
//! private-store namespaces and unknown operations are refused, never routed.
//!
//! Replay determinism: the only inputs are the caller's event/context/outcome
//! values and the pinned catalog; ordering comes from the router's arrival
//! ordinals and `dispatch_order`, never from a clock or map iteration order
//! that is not already part of durable state. Two services opened with the same
//! setup/catalog and fed the same calls reach byte-identical committed state.
use super::*;
use crate::ContractProfileExt;

/// One action the host must carry out. `action` is the exact ABI action object
/// retained in the WAL (inside the dispatch envelope) before it is returned.
/// There is no automatic redispatch: an already-retained id is never returned
/// again, so the host must reconcile an unfinished action by id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostedDispatch {
    pub id: String,
    pub operation: String,
    pub action: Value,
}

/// The synthetic, non-wire surface identity recorded on hosted dispatches.
/// It is a valid `surface-id` so retained state validates under the ordinary
/// recovery rules, but it is derived from the coglet and carries no authority.
/// `SurfaceBinding::new` refuses this exact id for the coglet it is derived
/// from (see `refuse_hosted_surface`), so no adapter session can ever carry it and
/// hosted dispatches/receipts cannot be claimed through the surface path.
/// `check_receipt_link` compares the authenticated session surface, which is
/// not attacker-controlled.
///
/// Hosted dispatch envelopes are synthetic: `accept` is recorded as accepted
/// and `grant_epoch` is the constant 1 because no adapter admission or grant
/// exists on this path; the trusted host performing the action is the
/// admission.
fn hosted_surface(coglet: &str) -> String {
    format!(
        "surface:{}",
        digest(format!("coglet-hosted-surface-v1:{coglet}").as_bytes())
    )
}

/// Keep the hosted and surface authority paths disjoint: refuse a surface id
/// equal to the derived hosted identity of any permitted coglet.
pub(crate) fn refuse_hosted_surface(surface: &str, coglets: &[String]) -> Result<()> {
    match coglets.iter().any(|c| hosted_surface(c) == surface) {
        true => Err("permission_denied: surface id reserved for hosted delivery".into()),
        false => Ok(()),
    }
}

impl RuntimeService {
    /// Refuse anything that is not an admitted extension operation of the
    /// pinned catalog in `direction`. Built-ins, reserved runtime kinds and
    /// private-store namespaces are never reachable through the hosted API.
    fn hosted_require_catalog(&self, name: &str, direction: &str) -> Result<()> {
        Self::hosted_in_catalog(&self.catalog, name, direction)
    }

    pub(super) fn hosted_in_catalog(
        catalog: &TrustedExtensionCatalog,
        name: &str,
        direction: &str,
    ) -> Result<()> {
        if name.starts_with("runtime.")
            || name == "action.outcome"
            || name == "llm.reply"
            || crate::catalog::private_kind(name)
        {
            return Err(format!(
                "permission_denied: {name} is reserved and not hosted-deliverable"
            ));
        }
        if !catalog.is_extension_operation(name) {
            return Err(format!(
                "permission_denied: {name} is not in the trusted extension catalog"
            ));
        }
        // `binding` also proves the declared direction matches.
        catalog.binding(name, direction).map(|_| ())
    }

    fn hosted_owner(&self) -> Result<String> {
        Ok(self.state.runtime.manifest["id"]
            .as_str()
            .ok_or("missing coglet id")?
            .to_owned())
    }

    /// Admit one catalog event from the trusted host.
    ///
    /// The event `source` must be the hosted surface identity for this coglet
    /// (so a host cannot impersonate another source), `kind` must be a catalog
    /// `event` operation the manifest subscribes to, and the payload must
    /// satisfy the pinned schema (and the selected-read binding, when the
    /// operation declares one). Source `seq`/`logical_time` are monotonic per
    /// source exactly as for the surface path. One WAL commit retains the
    /// router enqueue and the sequence high-water mark, or nothing does.
    pub fn deliver_event(&mut self, event: &Value) -> Result<u64> {
        self.require_deliverable()?;
        self.contract_profile().validate("event", event)?;
        Self::check_work_event(&self.state, event)?;
        Self::check_work_assignment_ingress(&self.state, event)?;
        let kind = event["kind"].as_str().ok_or("missing event kind")?;
        self.hosted_require_catalog(kind, "event")?;
        let owner = self.hosted_owner()?;
        if event["source"] != hosted_surface(&owner) {
            return Err("unauthenticated: hosted event source is not the hosted identity".into());
        }
        if !self.state.runtime.manifest["subscriptions"]
            .as_array()
            .is_some_and(|subs| subs.iter().any(|s| s == kind))
        {
            return Err(format!(
                "permission_denied: coglet is not subscribed to {kind}"
            ));
        }
        self.catalog
            .check(kind, "event", false, &event["payload"])?;
        // Intentional: the 262144-byte encoded limit applies to every hosted
        // kind (the surface path applies it only to single-owner kinds), and a
        // `game.observation` `grant_epoch` is NOT checked against anything on
        // the hosted path because no grant exists here.
        if crate::cbor(&event["payload"])?.len() > 262_144 {
            return Err("event payload exceeds encoded byte limit".into());
        }
        // Parity with the surface path: the same UTF-8 transcript text bound.
        if event["payload"]["text"]
            .as_str()
            .is_some_and(|s| s.len() > 16_384)
        {
            return Err("speech transcript exceeds UTF-8 byte limit".into());
        }
        // The selected read must also be a catalog read. A trusted host has no
        // `SurfaceSession`, so there is no `session.authorize` equivalent: the
        // host is trusted for selected reads, and the pinned catalog binding
        // alone decides what is admissible. No grant is consulted or created.
        let selected = self.catalog.selected_read(kind, &event["payload"])?;
        let mut next = self.state.clone();
        Self::advance_surface_sequence(&mut next, event)?;
        let ordinal = next.router.enqueue(event.clone())?;
        Self::route_local_mail(&mut next, ordinal, event)?;
        self.taint_observation(kind);
        if let Some(read) = selected {
            self.taint_observation(read);
        }
        self.commit_dispatch(next)?;
        Ok(ordinal)
    }

    /// Run at most one guest attempt over the queued events.
    ///
    /// Before any guest entry, every queued event is re-checked against the
    /// pinned catalog: a non-catalog, reserved or wrongly-directed kind in the
    /// batch refuses the whole step with the router untouched. Built-in
    /// wakes the runtime itself produces (`runtime.timer`, `runtime.inbox`)
    /// are permitted because they carry no external authority.
    pub fn step_hosted(
        &mut self,
        context: &Value,
        engine: &mut impl Engine,
    ) -> Result<Option<Value>> {
        self.require_deliverable()?;
        // Calibrated Work needs joined native execution; direct delivery never
        // borrows its permit.
        self.refuse_unjoined_work()?;
        // Grants only ever narrow. Every grant must be a capability the
        // manifest itself requires. A catalog operation the manifest did not
        // require is refused, and so is any reserved runtime or private-store
        // name, so the host can never widen what the guest may emit.
        let required = self.state.runtime.manifest["required_capabilities"]
            .as_array()
            .ok_or("missing required_capabilities")?;
        for grant in context["grants"].as_array().ok_or("missing grants")? {
            let name = grant.as_str().ok_or("invalid grant")?;
            if name.starts_with("runtime.")
                || name == "action.outcome"
                || name == "llm.reply"
                || crate::catalog::private_kind(name)
                || !required.iter().any(|r| r == grant)
            {
                return Err(format!(
                    "permission_denied: hosted step grant {name} is outside the manifest's required capabilities"
                ));
            }
        }
        let max = context["budgets"]["max_events"]
            .as_u64()
            .ok_or("missing max_events")?;
        let max = usize::try_from(max).map_err(|_| "max_events overflow")?;
        for event in self.state.router.batch(max.max(1))? {
            let kind = event["kind"].as_str().ok_or("missing event kind")?;
            if matches!(kind, "runtime.timer" | "runtime.inbox") {
                continue;
            }
            self.hosted_require_catalog(kind, "event")
                .map_err(|e| format!("hosted step refused queued event: {e}"))?;
        }
        self.run_next(context, engine)
    }

    /// Store states and step records of at least `bytes` as deltas from now on.
    ///
    /// Every full frame repeats the installed code several times over, so a host
    /// that runs small guests lowers this from the default of 1 MiB. Any
    /// `RuntimeService` reads the result, whatever its own setting; tools that
    /// read raw frames may not. The setting is not durable: set it on each open.
    pub fn store_deltas_from(&mut self, bytes: usize) {
        self.store.min_delta = bytes;
    }

    /// Store the changes that one frame has to the same file relative to each
    /// other from now on.
    ///
    /// Without this, a batch of n events takes n times what it appends to the
    /// inbox. Any `RuntimeService` of this version reads the result, whatever its
    /// own setting, but older ones refuse the journal. So a host sets it once every
    /// runtime that may open its journals can. Not durable: set it on each open.
    pub fn chain_boundary_changes(&mut self) {
        self.store.chain = true;
    }

    /// Return every newly committed action the host must perform, in call
    /// order, persisting each dispatch BEFORE returning it.
    ///
    /// Lifecycle: requires a healthy store, running (not stopped) managed
    /// state, no pending code application, no unjoined Work and no unresolved
    /// attempt. A *paused* runtime still has its already-committed actions
    /// persisted and returned (the host performs them); only `deliver_event`,
    /// `step_hosted` and `deliver_outcome` refuse while paused.
    ///
    /// Source sequence: `deliver_outcome` derives its event `seq` from the same
    /// hosted-source high-water mark that `deliver_event` callers advance (one
    /// shared counter, by design), so a host must supply event `seq` values
    /// above any outcome-consumed value.
    ///
    /// Crash safety: each dispatch is committed to the WAL before it is
    /// returned. If the process dies between that commit and the host's
    /// receipt, the dispatch is retained but never returned again; the host
    /// reconciles by id (`deliver_outcome` accepts it).
    ///
    /// Only catalog `action` operations are dispatched. A committed action for
    /// any other capability is refused explicitly: it is rejected back to the
    /// guest as `runtime.action_rejected` (code `permission_denied`) in the
    /// same durable transition, never silently dropped and never executed. An
    /// expired deadline is rejected `deadline_exceeded`. Already-dispatched
    /// actions are not returned twice (no automatic redispatch).
    pub fn take_dispatches(&mut self, now: u64) -> Result<Vec<HostedDispatch>> {
        if !self.store.is_healthy() {
            return Err("runtime requires WAL recovery".into());
        }
        self.require_managed_running()?;
        if self.code_pending() {
            return Err("installed code application pending".into());
        }
        self.refuse_unjoined_work()?;
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("new dispatch deferred until attempt reconciliation".into());
        }
        // Clamp like `reject_action`/`deliver_outcome`: never stamp a
        // dispatch earlier than the runtime's own logical time.
        let now = now.max(self.state.runtime.time);
        let owner = self.hosted_owner()?;
        let surface = hosted_surface(&owner);
        let mut out = Vec::new();
        for id in self.state.dispatch_order.clone() {
            if self.state.dispatches.contains_key(&id) {
                continue;
            }
            #[cfg(feature = "device")]
            if Self::receiver_action_id_reserved(&self.state, &id) {
                continue;
            }
            let pending = self
                .state
                .staged_boundary
                .as_ref()
                .map_or(&self.state.runtime, |s| &s.runtime);
            let Some(action) = pending.pending_actions.get(&id).cloned() else {
                continue;
            };
            let op = action["capability"]
                .as_str()
                .ok_or("missing action capability")?
                .to_owned();
            if self.is_message(&action) || Self::work_publication_retired(&self.state, &action) {
                continue;
            }
            if let Err(refusal) = self.hosted_require_catalog(&op, "action") {
                let code = if refusal.starts_with("permission_denied") {
                    "permission_denied"
                } else {
                    "invalid_argument"
                };
                self.reject_action(&action, now, code)?;
                continue;
            }
            if action["deadline"].as_u64().is_none_or(|d| d <= now) {
                self.reject_action(&action, now, "deadline_exceeded")?;
                continue;
            }
            if self
                .catalog
                .check(&op, "action", false, &action["args"])
                .is_err()
            {
                self.reject_action(&action, now, "invalid_argument")?;
                continue;
            }
            let envelope = json!({"type":"act","body":{"grant_epoch":1,"action":action}});
            let raw = cbor(&envelope)?;
            let mut next = self.state.clone();
            next.dispatches.insert(
                id.clone(),
                dispatch::Dispatch {
                    browser_origin: None,
                    browser_work: None,
                    intent: action.clone(),
                    surface: surface.clone(),
                    envelope_hex: hex::encode(&raw),
                    prepared_at: now,
                    terminal_at: None,
                    // Direct delivery has no adapter admission step: the
                    // trusted host performing the action IS the admission.
                    accept: Some(json!({"id":action["id"],"correlation_id":action["correlation_id"],"accepted":true})),
                    outcome: None,
                    stopped: false,
                    retention_retired_at: None,
                },
            );
            self.commit_dispatch(next)?;
            out.push(HostedDispatch {
                id,
                operation: op,
                action,
            });
        }
        Ok(out)
    }

    /// Deliver the terminal outcome of a previously dispatched action.
    ///
    /// The outcome must reference a retained hosted dispatch (same id and
    /// correlation), pass the `action-outcome` schema, and, on success, the
    /// catalog's output schema for the original operation. The terminal is
    /// staged as the ordinary inbox append + wake, atomically with the
    /// dispatch bookkeeping. `Ok(true)` means it changed state; an identical
    /// retry is `Ok(false)`; a differing second outcome is a conflict.
    pub fn deliver_outcome(&mut self, outcome: &Value, now: u64) -> Result<bool> {
        // Same lifecycle gate as the other hosted entry points: no outcome is
        // staged while the runtime is paused, stopped, unhealthy or waiting
        // for installed code to be applied.
        if self.code_pending() {
            return Err("installed code application pending".into());
        }
        self.require_managed_running()?;
        if self.managed_paused() {
            return Err("runtime is paused".into());
        }
        self.refuse_unjoined_work()?;
        if !self.store.is_healthy() {
            return Err("runtime requires WAL recovery".into());
        }
        let now = now.max(self.state.runtime.time);
        self.contract_profile()
            .validate("action-outcome", outcome)?;
        let id = outcome["id"]
            .as_str()
            .ok_or("missing action ID")?
            .to_owned();
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("terminal receipt deferred until attempt reconciliation".into());
        }
        let owner = self.hosted_owner()?;
        let surface = hosted_surface(&owner);
        let dispatch = self
            .state
            .dispatches
            .get(&id)
            .ok_or("outcome without retained dispatch")?;
        if dispatch.surface != surface {
            return Err("permission_denied: dispatch is not a hosted dispatch".into());
        }
        if dispatch.stopped {
            return Err("stopped dispatch accepts no hosted outcome".into());
        }
        let op = dispatch.operation().to_owned();
        self.hosted_require_catalog(&op, "action")?;
        // A retained terminal decides first: an identical retry is a no-op and
        // anything else is a conflict, regardless of the second body's shape.
        if let Some(saved) = &dispatch.outcome {
            return if saved == outcome {
                Ok(false)
            } else {
                Err("conflict: conflicting terminal result".into())
            };
        }
        dispatch.check_outcome(outcome, &self.catalog)?;
        self.taint_outcome(outcome, &op);
        let mut next = self.state.clone();
        let event = json!({"source":surface,"kind":"action.outcome",
            "seq":next.surface_sequences.get(&surface).map_or(0, |(s, _)| s + 1),
            "logical_time":now,"payload":outcome,
            "correlation_id":outcome["correlation_id"]});
        Self::advance_surface_sequence(&mut next, &event)?;
        let d = next.dispatches.get_mut(&id).ok_or("retained dispatch")?;
        d.outcome = Some(outcome.clone());
        d.terminal_at = Some(now);
        Self::stage_terminal(&mut next, event, now)?;
        self.commit_dispatch(next)?;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "hosted_tests.rs"]
mod tests;
