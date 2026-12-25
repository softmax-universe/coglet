//! Durable private observation admission and lease-scoped queue retention.
use super::*;
use crate::ContractProfileExt;
use crate::SurfaceSession;

/// Private-observation ownership classification captured at admission from the
/// runtime manifest and the local ownership binding, never from the adapter
/// grant epoch. Absent only for records admitted before this classification
/// (or with the foundation off); those are refused at delivery/heard
/// boundaries when the foundation is on. Historical bytes are never rewritten.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PrivateProvenance {
    pub(super) source: String,
    pub(super) owner: String,
    pub(super) ownership_epoch: u64,
    pub(super) kind: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EventLease {
    surface: String,
    /// Adapter grant epoch (session liveness only; NOT ownership).
    epoch: u64,
    expires: u64,
    pub(super) event: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) provenance: Option<PrivateProvenance>,
}
impl EventLease {
    pub(super) fn retained(&self, state: &ServiceState) -> bool {
        cfg!(feature = "private-ownership-foundation")
            && self.provenance.is_some()
            && RuntimeService::retains(state, &self.surface, self.epoch)
    }
}
impl RuntimeService {
    pub(super) fn validate_private_events(state: &ServiceState) -> Result<()> {
        for (ordinal, lease) in &state.private_events {
            let source = lease.event["source"]
                .as_str()
                .ok_or("private source missing")?;
            let seq = lease.event["seq"].as_u64().ok_or("private seq missing")?;
            let time = lease.event["logical_time"]
                .as_u64()
                .ok_or("private clock missing")?;
            if source != lease.surface
                || lease.epoch == 0
                || lease.expires == 0
                || state.surface_epochs.get(source) != Some(&lease.epoch)
                || !state
                    .router
                    .entries()
                    .any(|(n, e)| n == ordinal && e == &lease.event)
                || state
                    .surface_sequences
                    .get(source)
                    .is_none_or(|(s, t)| *s < seq || *t < time)
            {
                return Err("invalid recovered private lease/ordinal/event/epoch/highwater".into());
            }
            Self::validate_private_provenance(
                state,
                source,
                lease.event["kind"].as_str(),
                lease.provenance.as_ref(),
            )?;
        }
        Ok(())
    }
    pub(super) fn advance_surface_sequence(next: &mut ServiceState, event: &Value) -> Result<()> {
        let source = event["source"].as_str().ok_or("missing source")?;
        let seq = event["seq"].as_u64().ok_or("missing seq")?;
        let clock = event["logical_time"]
            .as_u64()
            .ok_or("missing event clock")?;
        if next
            .surface_sequences
            .get(source)
            .is_some_and(|(old_seq, old_clock)| seq <= *old_seq || clock < *old_clock)
        {
            return Err("surface source sequence/clock rollback".into());
        }
        next.surface_sequences
            .insert(source.to_owned(), (seq, clock));
        Ok(())
    }
    pub(crate) fn record_surface_event(
        &mut self,
        session: &SurfaceSession,
        event: &Value,
        now: u64,
    ) -> Result<Option<String>> {
        if event["kind"] == "intent.report"
            && event["payload"]["request"].as_str().is_some_and(|id| {
                self.state
                    .dispatches
                    .get(id)
                    .map(|d| &d.intent)
                    .or_else(|| self.state.runtime.pending_actions.get(id))
                    .is_some_and(|a| {
                        a["capability"] == "intent.request" && a["args"]["kind"] == "do"
                    })
            })
        {
            return Err(
                "permission_denied: browser report requires joined receiver custody".into(),
            );
        }
        self.record_surface_event_joined(session, event, now, |_| Ok(()))
    }
    /// Stage receiver-owned metadata in the SAME WAL commit as the ordinary
    /// authenticated event. The closure must not perform I/O or publish state.
    pub(super) fn record_surface_event_joined(
        &mut self,
        session: &SurfaceSession,
        event: &Value,
        now: u64,
        join: impl FnOnce(&mut ServiceState) -> Result<()>,
    ) -> Result<Option<String>> {
        self.record_surface_event_joined_checked(session, event, now, join, |_| Ok(()))
    }
    /// Trusted native admission may resample its independent custody immediately
    /// before publication; the callback cannot mutate or reenter the coordinator.
    pub(super) fn record_surface_event_joined_checked(
        &mut self,
        session: &SurfaceSession,
        event: &Value,
        now: u64,
        join: impl FnOnce(&mut ServiceState) -> Result<()>,
        check: impl FnOnce(&Self) -> Result<()>,
    ) -> Result<Option<String>> {
        session.wire_profile().validate("event", event)?;
        Self::check_work_event(&self.state, event)?;
        Self::check_work_assignment_ingress(&self.state, event)?;
        let kind = event["kind"].as_str().ok_or("missing event kind")?;
        if session.withholds(kind) {
            return Err("permission_denied: extension unavailable at negotiated 0.1".into());
        }
        // The link's negotiated catalog view, never the provisioned superset.
        let catalog = session.catalog();
        if event["source"] != session.surface()
            || self.surface_epoch(session.surface()) != session.grant_epoch()
        {
            return Err("unauthenticated or stale event source".into());
        }
        // Feature-on private observations need an explicit current Owner binding for this
        // exact kind. A newer adapter grant epoch cannot substitute for it.
        let provenance = self.private_classify(session.surface(), kind)?;
        catalog.check(kind, "event", false, &event["payload"])?;
        if catalog.single_owner(kind) && crate::cbor(&event["payload"])?.len() > 262_144 {
            return Err("event payload exceeds encoded byte limit".into());
        }
        if event["payload"]["text"]
            .as_str()
            .is_some_and(|s| s.len() > 16_384)
        {
            return Err("speech transcript exceeds UTF-8 byte limit".into());
        }
        let coglet = self.state.runtime.manifest["id"].as_str().unwrap();
        let expires = session.event_lease(coglet, kind, now)?;
        let selected = catalog.selected_read(kind, &event["payload"])?;
        if let Some(read) = selected {
            if kind == "game.observation"
                && event["payload"]["grant_epoch"] != session.grant_epoch()
            {
                return Err("selected observation grant epoch mismatch".into());
            }
            session.authorize(coglet, read, "read", now)?;
        }
        if kind == "speech.tool_call" {
            self.check_provider_session(session, coglet, &event["payload"]["session"])?;
        }
        let playback = matches!(kind, "speech.position" | "speech.barge_in");
        let provider = if playback {
            self.playback_owner(session, coglet, &event["payload"])?
        } else {
            None
        };
        let mut next = self.state.clone();
        // Validate anti-replay before applying a lifecycle fence, but do not
        // consume the sequence while a detached guest still owns its attempt.
        Self::advance_surface_sequence(&mut next, event)?;
        let before_fences = self
            .state
            .runtime
            .unresolved_attempt
            .as_ref()
            .map(|_| {
                serde_json::to_value((&next.browser_custody, &next.dispatches))
                    .map_err(|e| e.to_string())
            })
            .transpose()?;
        if matches!(kind, "speech.start" | "speech.barge_in") {
            Self::fence_browser_origins(&mut next, session.surface(), |_| true);
        } else if kind == "speech.work_done" {
            Self::fence_browser_origins(&mut next, session.surface(), |args| {
                ["turn", "call", "epoch"]
                    .iter()
                    .all(|k| args[k] == event["payload"][k])
            });
        } else if kind == "speech.work_intent" {
            Self::fence_browser_origins(&mut next, session.surface(), |args| {
                args["epoch"]
                    .as_u64()
                    .zip(event["payload"]["epoch"].as_u64())
                    .is_some_and(|(old, fresh)| fresh > old)
            });
        }
        if kind == "browser.stopped" {
            for grant in next.browser_custody.private_execution.values_mut() {
                if grant.registration.binding.browser_adapter == session.surface() {
                    grant.revoked = true;
                }
            }
            for work in next.browser_custody.work.values_mut() {
                if work.registration.binding.browser_adapter == session.surface() {
                    work.fenced = true;
                }
            }
            for dispatch in next.dispatches.values_mut() {
                if dispatch.browser_work.is_some() && dispatch.surface == session.surface() {
                    dispatch.stopped = true;
                }
            }
        }
        if let Some(before_fences) = before_fences {
            let after_fences = serde_json::to_value((&next.browser_custody, &next.dispatches))
                .map_err(|e| e.to_string())?;
            if before_fences != after_fences {
                // Fence NOW, before returning backpressure. Keep the unresolved
                // guest and its observations unchanged; retry admits the event
                // and ordinary cancellation after reconciliation. This commit
                // is authority retirement only, never receiver acknowledgement.
                next.surface_sequences = self.state.surface_sequences.clone();
                self.commit_surface_state(next)?;
            }
            #[cfg(feature = "native-engine")]
            if self.native_observation_deferred() {
                return Err(crate::surface::OBSERVATION_BACKPRESSURE.into());
            }
            return Err("observations deferred until attempt reconciliation".into());
        }
        let mut deliver =
            next.speech_temporal
                .admit(session.surface(), coglet, session.grant_epoch(), event)?;
        if playback {
            deliver &= next.speech_temporal.playback.admit(
                session.surface(),
                coglet,
                session.grant_epoch(),
                provider,
                event,
            )?;
        }
        let heard = if deliver {
            Self::stage_heard_observation(&mut next, session, event, expires, provenance.clone())?
        } else {
            None
        };
        if deliver
            && self.state.runtime.manifest["subscriptions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == kind)
        {
            let ordinal = next.router.enqueue(event.clone())?;
            next.private_events.insert(
                ordinal,
                EventLease {
                    surface: session.surface().to_owned(),
                    epoch: session.grant_epoch(),
                    expires,
                    event: event.clone(),
                    provenance,
                },
            );
        }
        join(&mut next)?;
        check(self)?;
        self.taint_observation(kind);
        if let Some(read) = selected {
            self.taint_observation(read);
        }
        self.commit_surface_state(next)?;
        #[cfg(feature = "device")]
        if deliver {
            crate::transcript_export::publish(self, session, event, now, expires);
        }
        Ok(heard)
    }
    /// Conservative source-wide private purge for BOTH transfer participants:
    /// queued, leased and heard state of the source, classified or not. Attempted
    /// ordinals and all journal/history bytes are preserved; adapter epochs advance.
    #[cfg(feature = "private-ownership-foundation")]
    pub(super) fn purge_source_private_state(next: &mut ServiceState, source: &str) -> Result<()> {
        Self::fence_browser_origins(next, source, |_| true);
        next.retained_grants.remove(source);
        next.heard_pending.retain(|_, p| p.surface != source);
        // Heard file changes can aggregate several sources. Retire ALL unentered
        // heard changes conservatively, not a guessed per-source JSON subset.
        Self::retire_staged_heard(next)?;
        let mut revoked: Vec<_> = next
            .private_events
            .iter()
            .filter_map(|(id, lease)| (lease.surface == source).then_some(*id))
            .collect();
        revoked.extend(Self::private_unleased_events(next, Some(source)));
        for id in &revoked {
            next.private_events.remove(id);
        }
        let attempted = Self::attempted_ordinals(next)?;
        next.router
            .retain_ordinals(|ordinal| !revoked.contains(&ordinal) || attempted.contains(&ordinal));
        if let Some(epoch) = next.surface_epochs.get_mut(source) {
            *epoch = epoch.checked_add(1).ok_or("surface epoch exhausted")?;
        }
        Ok(())
    }
    pub(crate) fn purge_surface_events(&mut self, surface: &str, epoch: u64) -> Result<()> {
        self.teardown_surface_events(surface, epoch, false)
    }

    /// `keep_queue` spares a retained grant and its queued events, nothing else.
    pub(super) fn teardown_surface_events(
        &mut self,
        surface: &str,
        epoch: u64,
        keep_queue: bool,
    ) -> Result<()> {
        let keep_queue = keep_queue && Self::retains(&self.state, surface, epoch);
        #[cfg(feature = "device")]
        crate::transcript_export::retire_source(self, surface);
        #[cfg(feature = "native-engine")]
        self.revoke_execution_source(surface, epoch);
        // Retire live permission before any fallible durable operation. Historical
        // admission/projection/ID reservations survive the fence and reopen.
        #[cfg(feature = "device")]
        self.live_work_admissions.retain(|id, _| {
            !self
                .state
                .work_admissions
                .get(id)
                .is_some_and(|a| a.event["source"] == surface && a.source_epoch == epoch)
        });
        if self.recovery_in_progress() {
            // Live permission has already been retired. The original worker
            // carries this teardown into recovered state before publication.
            self.pending_surface_purges
                .insert((surface.into(), epoch, keep_queue));
            return Ok(());
        }
        match Self::purged_surface_state(&self.state, surface, epoch, keep_queue)? {
            Some(next) => self.commit_surface_state(next),
            None => Ok(()),
        }
    }

    pub(super) fn purged_surface_state(
        state: &ServiceState,
        surface: &str,
        epoch: u64,
        keep_queue: bool,
    ) -> Result<Option<ServiceState>> {
        let mut next = state.clone();
        let mut work_fenced = false;
        for admission in next.work_admissions.values_mut() {
            if !admission.fenced
                && admission.event["source"] == surface
                && admission.source_epoch == epoch
            {
                admission.fenced = true;
                work_fenced = true;
            }
        }
        let mut private_grant_fenced = false;
        for grant in next.browser_custody.private_execution.values_mut() {
            if !grant.revoked
                && ((grant.router_source == surface && grant.router_epoch == epoch)
                    || (grant.registration.binding.browser_adapter == surface
                        && grant.browser_epoch == epoch))
            {
                grant.revoked = true;
                private_grant_fenced = true;
            }
        }
        for work in next.browser_custody.work.values_mut() {
            if (work.config.router_source == surface && work.router_epoch == epoch)
                || (work.registration.binding.browser_adapter == surface
                    && work.browser_epoch == epoch)
            {
                work.fenced = true;
            }
        }
        let origin_fenced = epoch > 0 && Self::fence_browser_origins(&mut next, surface, |_| true);
        let browser_fenced = private_grant_fenced
            || origin_fenced
            || next.browser_custody.work.values().any(|w| w.fenced);
        let old_heard = next.heard_pending.len();
        next.heard_pending
            .retain(|_, p| p.surface != surface || p.epoch != epoch);
        let revoked: Vec<_> = next
            .private_events
            .iter()
            .filter_map(|(id, lease)| {
                (lease.surface == surface
                    && lease.epoch == epoch
                    && !(keep_queue && lease.retained(state)))
                .then_some(*id)
            })
            .collect();
        // Kill and a newer epoch purge here; a killed grant is never resumed.
        let dropped = !keep_queue && Self::retains(state, surface, epoch);
        if dropped {
            next.retained_grants.remove(surface);
        }
        if !dropped
            && !work_fenced
            && !browser_fenced
            && revoked.is_empty()
            && old_heard == next.heard_pending.len()
        {
            return Ok(None);
        }
        for id in &revoked {
            next.private_events.remove(id);
        }
        let attempted = Self::attempted_ordinals(&next)?;
        next.router
            .retain_ordinals(|ordinal| !revoked.contains(&ordinal) || attempted.contains(&ordinal));
        Ok(Some(next))
    }
    pub(super) fn expire_private_events(&mut self, now: u64) -> Result<()> {
        let mut next = self.state.clone();
        let old_heard = next.heard_pending.len();
        #[cfg(feature = "private-ownership-foundation")]
        let retired_staged = if next.staged_boundary.as_ref().is_some_and(|staged| {
            staged
                .changes
                .iter()
                .skip(next.fenced_staged_prefix.unwrap_or(0))
                .any(|c| {
                    c["method"] == "runtime.heard"
                        && c["audit_id"]
                            .as_str()
                            .and_then(|id| next.staged_heard_provenance.get(id))
                            .is_none_or(|p| !self.private_provenance_ok(&p.source, Some(p)))
                })
        }) {
            Self::retire_staged_heard(&mut next)?
        } else {
            false
        };
        #[cfg(not(feature = "private-ownership-foundation"))]
        let retired_staged = false;
        // Delivery/heard boundary: adapter liveness AND current ownership
        // provenance. Unclassified (legacy) private records fail closed when the
        // foundation is on; they are dropped from the live queue, not rewritten
        // in any journal.
        next.heard_pending.retain(|_, p| {
            now < p.expires
                && self.surface_epoch(&p.surface) == p.epoch
                && self.private_provenance_ok(&p.surface, p.provenance.as_ref())
        });
        let mut revoked: Vec<_> = next
            .private_events
            .iter()
            .filter_map(|(id, lease)| {
                (now >= lease.expires
                    || self.surface_epoch(&lease.surface) != lease.epoch
                    || !self.lease_ownership_ok(lease))
                .then_some(*id)
            })
            .collect();
        revoked.extend(Self::private_unleased_events(&next, None));
        if revoked.is_empty() && old_heard == next.heard_pending.len() && !retired_staged {
            return Ok(());
        }
        for id in &revoked {
            next.private_events.remove(id);
        }
        let attempted = Self::attempted_ordinals(&next)?;
        next.router
            .retain_ordinals(|ordinal| !revoked.contains(&ordinal) || attempted.contains(&ordinal));
        self.commit_surface_state(next)
    }
    /// Remove only unentered heard changes; an attempted prefix is immutable
    /// recovery evidence. Rebuild the mutable projection from original history,
    /// retaining sequence reservations and unrelated boundary operations.
    #[cfg(feature = "private-ownership-foundation")]
    fn retire_staged_heard(next: &mut ServiceState) -> Result<bool> {
        let Some(staged) = &next.staged_boundary else {
            return Ok(false);
        };
        let used = if next.runtime.unresolved_attempt.is_some() {
            next.fenced_staged_prefix
                .ok_or("missing fenced staged prefix")?
        } else {
            0
        };
        if used > staged.changes.len() {
            return Err("invalid fenced staged prefix".into());
        }
        let changes: Vec<_> = staged
            .changes
            .iter()
            .enumerate()
            .filter(|(n, c)| *n < used || c["method"] != "runtime.heard")
            .map(|(_, c)| c.clone())
            .collect();
        if changes.len() == staged.changes.len() {
            return Ok(false);
        }
        let mut runtime = next.runtime.clone();
        runtime.apply_boundary_changes(&changes)?;
        runtime.next_source_seq = staged.runtime.next_source_seq;
        runtime.unresolved_attempt = staged.runtime.unresolved_attempt.clone();
        next.staged_heard_provenance.retain(|id, _| {
            changes
                .iter()
                .any(|c| c["method"] == "runtime.heard" && c["audit_id"] == *id)
        });
        next.staged_boundary = (!changes.is_empty()).then_some(StagedBoundary { changes, runtime });
        Ok(true)
    }
    /// Delivery-boundary ownership check for one queued lease. Nonprivate
    /// leases are unclassified by design; every private lease needs current
    /// exact provenance when the foundation is on.
    fn lease_ownership_ok(&self, lease: &EventLease) -> bool {
        if !cfg!(feature = "private-ownership-foundation") {
            return true;
        }
        match lease.event["kind"].as_str() {
            Some(kind) if crate::catalog::private_kind(kind) => {
                lease.provenance.as_ref().is_some_and(|p| p.kind == kind)
                    && self.private_provenance_ok(&lease.surface, lease.provenance.as_ref())
            }
            _ => lease.provenance.is_none(),
        }
    }
    #[cfg(not(feature = "private-ownership-foundation"))]
    fn private_classify(&self, _: &str, kind: &str) -> Result<Option<PrivateProvenance>> {
        if crate::catalog::private_store_kind(kind) {
            return Err("permission_denied".into());
        }
        Ok(None)
    }
    #[cfg(not(feature = "private-ownership-foundation"))]
    fn validate_private_provenance(
        _: &ServiceState,
        _: &str,
        _: Option<&str>,
        _: Option<&PrivateProvenance>,
    ) -> Result<()> {
        Ok(())
    }
    #[cfg(not(feature = "private-ownership-foundation"))]
    pub(super) fn private_provenance_ok(&self, _: &str, _: Option<&PrivateProvenance>) -> bool {
        true
    }
    #[cfg(not(feature = "private-ownership-foundation"))]
    fn private_unleased_events(state: &ServiceState, only: Option<&str>) -> Vec<u64> {
        state
            .router
            .entries()
            .filter(|(_, event)| {
                event["kind"]
                    .as_str()
                    .is_some_and(crate::catalog::private_store_kind)
                    && event["source"]
                        .as_str()
                        .is_some_and(|s| only.is_none_or(|o| o == s))
            })
            .map(|(ordinal, _)| *ordinal)
            .collect()
    }
    fn commit_surface_state(&mut self, next: ServiceState) -> Result<()> {
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            None,
        )?;
        self.state = next;
        Ok(())
    }
}
