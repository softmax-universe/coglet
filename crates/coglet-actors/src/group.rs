//! Level 2.2 — `CogletGroup<MIn, MOut>`: unified exception & `5m` lease supervision,
//! heterogeneous object-safe `MemberCell`, acyclic `prepare_group_plan()`, and reversible group probation.

use std::collections::{BTreeMap, BTreeSet};

use crate::actor::{
    ActorException, Alarm, AlarmKind, AlarmSeverity, CodeTreeHash, CogAddr, Effects, Event,
    EventPayload, ExceptionKind,
};
use crate::cell::{CellException, Coglet, Manifest, RevisionState};
pub use crate::group_plan::{
    AdaptedMember, CogletBundle, DrainPolicy, ExceptionDirective, ForkPolicy, GroupIn, GroupOut,
    GroupPatchEnvelope, GroupPatchPlan, MemberCell, MemberMutation, MemberWiring, PortSchema,
    PreparedTopology, ReplicaPolicy, TopologyAlarm, prepare_group_plan,
};

pub type MemberId = String;
pub type SlotId = u32;
pub const DEFAULT_HEARTBEAT_MS: u64 = 30_000;
pub const DEFAULT_LEASE_TTL_MS: u64 = 300_000;

struct MemberEntry<MIn, MOut> {
    bundle: CogletBundle,
    replicas: ReplicaPolicy,
    fork_policy: ForkPolicy,
    cell: Option<Box<dyn MemberCell<MIn, MOut>>>,
    leases: BTreeMap<SlotId, (u64, u64)>,
    exception_timestamps_ms: Vec<u64>,
    circuit_tripped: bool,
    needs_boot_sync: bool,
}

pub struct CogletGroup<MIn, MOut> {
    addr: CogAddr,
    manifest: Manifest,
    state: RevisionState,
    generation: u64,
    is_canary: bool,
    members: BTreeMap<MemberId, MemberEntry<MIn, MOut>>,
    routes: BTreeMap<MemberId, Vec<MemberId>>,
    lkg_routes: Option<BTreeMap<MemberId, Vec<MemberId>>>,
    added_in_probation: BTreeSet<MemberId>,
    standby_removed: BTreeMap<MemberId, MemberEntry<MIn, MOut>>,
    replaced_lkg: BTreeMap<MemberId, CogletBundle>,
    pending_outputs: Vec<GroupOut<MOut>>,
}

impl<MIn, MOut> CogletGroup<MIn, MOut> {
    pub fn new(addr: CogAddr, manifest: Manifest, initial_rev: CodeTreeHash) -> Self {
        Self {
            addr,
            manifest,
            state: RevisionState::Stable {
                active_rev: initial_rev,
            },
            generation: 0,
            is_canary: false,
            members: BTreeMap::new(),
            routes: BTreeMap::new(),
            lkg_routes: None,
            added_in_probation: BTreeSet::new(),
            standby_removed: BTreeMap::new(),
            replaced_lkg: BTreeMap::new(),
            pending_outputs: Vec::new(),
        }
    }

    pub fn addr(&self) -> &CogAddr {
        &self.addr
    }
    pub fn revision_state(&self) -> &RevisionState {
        &self.state
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn member_ids(&self) -> Vec<MemberId> {
        self.members.keys().cloned().collect()
    }
    pub fn has_member(&self, id: &str) -> bool {
        self.members.contains_key(id)
    }
    pub fn needs_boot_sync(&self, id: &str) -> bool {
        self.members.get(id).is_some_and(|m| m.needs_boot_sync)
    }
    pub fn set_routes(&mut self, routes: BTreeMap<MemberId, Vec<MemberId>>) {
        self.routes = routes;
    }
    pub fn drain_pending_outputs(&mut self) -> Vec<GroupOut<MOut>> {
        std::mem::take(&mut self.pending_outputs)
    }

    pub fn insert_member(
        &mut self,
        member_id: impl Into<String>,
        bundle: CogletBundle,
        replicas: ReplicaPolicy,
        fork_policy: ForkPolicy,
        cell: Box<dyn MemberCell<MIn, MOut>>,
    ) {
        self.members.insert(
            member_id.into(),
            MemberEntry {
                bundle,
                replicas,
                fork_policy,
                cell: Some(cell),
                leases: BTreeMap::new(),
                exception_timestamps_ms: Vec::new(),
                circuit_tripped: false,
                needs_boot_sync: false,
            },
        );
    }

    pub fn attach_member_cell(
        &mut self,
        member_id: &str,
        cell: Box<dyn MemberCell<MIn, MOut>>,
    ) -> bool {
        let Some(entry) = self.members.get_mut(member_id) else {
            return false;
        };
        entry.cell = Some(cell);
        true
    }

    pub fn fork_cow_canary(&self) -> Self {
        let mut forked = Self::new(
            CogAddr::new(format!("{}/canary", self.addr)),
            self.manifest.clone(),
            self.state.active_rev().clone(),
        );
        forked.generation = self.generation;
        forked.is_canary = true;
        for (id, e) in &self.members {
            if e.fork_policy == ForkPolicy::CoWForkable {
                forked.members.insert(
                    id.clone(),
                    MemberEntry {
                        bundle: e.bundle.clone(),
                        replicas: e.replicas.clone(),
                        fork_policy: ForkPolicy::CoWForkable,
                        cell: e.cell.as_ref().and_then(|c| c.fork_cow()),
                        leases: BTreeMap::new(),
                        exception_timestamps_ms: Vec::new(),
                        circuit_tripped: false,
                        needs_boot_sync: false,
                    },
                );
            }
        }
        for (src, targets) in &self.routes {
            if forked.members.contains_key(src) {
                let kept: Vec<_> = targets
                    .iter()
                    .filter(|t| forked.members.contains_key(*t))
                    .cloned()
                    .collect();
                if !kept.is_empty() {
                    forked.routes.insert(src.clone(), kept);
                }
            }
        }
        forked
    }

    fn reject_patch(&self, kind: AlarmKind, summary: impl Into<String>) -> Alarm {
        Alarm {
            source: self.addr.clone(),
            severity: AlarmSeverity::Warning,
            kind,
            summary: summary.into(),
        }
    }
}

impl<MIn: Clone, MOut> CogletGroup<MIn, MOut> {
    fn dispatch_to_member(
        &mut self,
        member_id: &str,
        slot_id: Option<SlotId>,
        ev: &Event<EventPayload<GroupIn<MIn>>>,
        inner: &MIn,
        fx: &mut Effects<GroupOut<MOut>>,
    ) {
        let group_probation = self.state.is_probation();
        let added = self.added_in_probation.contains(member_id);
        let Some(entry) = self.members.get_mut(member_id) else {
            return;
        };
        if entry.circuit_tripped {
            return;
        }
        let Some(cell) = &mut entry.cell else {
            return;
        };
        let child_ev = Event {
            event_id: ev.event_id.clone(),
            step: ev.step,
            logical_time: ev.logical_time,
            seed: ev.seed,
            sender: ev.sender.clone(),
            payload: EventPayload::Msg(inner.clone()),
        };
        match cell.step_member(&[child_ev]) {
            Ok(child_fx) => {
                for out in fx.absorb_side_effects(child_fx) {
                    fx.outputs.push(GroupOut::Domain {
                        member_id: member_id.to_owned(),
                        slot_id,
                        out,
                    });
                }
            }
            Err(exc) => {
                if let Some(slot) = slot_id {
                    entry.leases.remove(&slot);
                } else {
                    entry.leases.clear();
                }
                entry.exception_timestamps_ms.push(ev.logical_time);
                let mut directive = if exc.state.is_probation() || group_probation {
                    ExceptionDirective::RespawnLkg
                } else {
                    ExceptionDirective::RespawnActive
                };
                if let ReplicaPolicy::ElasticPool {
                    max_exceptions_in_window: (max_exc, win_ms),
                    ..
                } = entry.replicas
                {
                    let cutoff = ev.logical_time.saturating_sub(win_ms);
                    entry.exception_timestamps_ms.retain(|t| *t >= cutoff);
                    if entry.exception_timestamps_ms.len() as u32 >= max_exc {
                        entry.circuit_tripped = true;
                        directive = ExceptionDirective::CircuitBreakerHold;
                        fx.alarms.push(Alarm {
                            source: self.addr.clone(),
                            severity: AlarmSeverity::Critical,
                            kind: AlarmKind::CircuitTripped,
                            summary: format!("member `{member_id}` circuit breaker tripped"),
                        });
                    }
                }
                let target_rev = cell.revision_state().lkg_or_active().clone();
                cell.reset_to_clean_revision(target_rev);
                if group_probation || self.is_canary || added || exc.state.is_probation() {
                    fx.alarms.push(Alarm {
                        source: self.addr.clone(),
                        severity: AlarmSeverity::Critical,
                        kind: AlarmKind::ProbationException,
                        summary: format!("probation exception in `{member_id}`: {}", exc.exception),
                    });
                }
                fx.outputs.push(GroupOut::MemberFaulted {
                    member_id: member_id.to_owned(),
                    slot_id,
                    directive,
                    exc,
                });
            }
        }
    }
}

impl<MIn: Clone, MOut> Coglet for CogletGroup<MIn, MOut> {
    type In = GroupIn<MIn>;
    type Out = GroupOut<MOut>;
    type Patch = GroupPatchEnvelope;

    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn generation(&self) -> u64 {
        self.generation
    }

    fn step(
        &mut self,
        events: &[Event<EventPayload<Self::In>>],
    ) -> Result<Effects<Self::Out>, CellException> {
        let mut fx = Effects::with_outputs(std::mem::take(&mut self.pending_outputs));
        for ev in events {
            let EventPayload::Msg(msg) = &ev.payload else {
                continue;
            };
            match msg {
                GroupIn::AcquireLease {
                    member_id,
                    slot_id,
                    lease_epoch,
                    now_ms,
                }
                | GroupIn::RenewHeartbeat {
                    member_id,
                    slot_id,
                    lease_epoch,
                    now_ms,
                } => {
                    if let Some(e) = self.members.get_mut(member_id) {
                        e.leases.insert(*slot_id, (*lease_epoch, *now_ms));
                    }
                }
                GroupIn::ReleaseLease {
                    member_id,
                    slot_id,
                    lease_epoch,
                } => {
                    if let Some(e) = self.members.get_mut(member_id) {
                        if e.leases.get(slot_id).map(|(ep, _)| *ep) == Some(*lease_epoch) {
                            e.leases.remove(slot_id);
                        }
                    }
                }
                GroupIn::HeartbeatTick { now_ms } => {
                    let group_probation = self.state.is_probation();
                    for (member_id, entry) in &mut self.members {
                        let ReplicaPolicy::ElasticPool { lease_ttl_ms, .. } = entry.replicas else {
                            continue;
                        };
                        let expired: Vec<_> = entry
                            .leases
                            .iter()
                            .filter(|(_, (_, last))| now_ms.saturating_sub(*last) >= lease_ttl_ms)
                            .map(|(s, (ep, _))| (*s, *ep))
                            .collect();
                        for (slot_id, lease_epoch) in expired {
                            entry.leases.remove(&slot_id);
                            if group_probation
                                || self.is_canary
                                || self.added_in_probation.contains(member_id)
                            {
                                fx.alarms.push(Alarm {
                                    source: self.addr.clone(),
                                    severity: AlarmSeverity::Critical,
                                    kind: AlarmKind::ProbationException,
                                    summary: format!(
                                        "lease expired in probation on `{member_id}` slot {slot_id}"
                                    ),
                                });
                            }
                            fx.outputs.push(GroupOut::LeaseExpired {
                                member_id: member_id.clone(),
                                slot_id,
                                lease_epoch,
                            });
                        }
                    }
                }
                GroupIn::Targeted {
                    member_id,
                    slot_id,
                    msg: inner,
                } => self.dispatch_to_member(member_id, *slot_id, ev, inner, &mut fx),
                GroupIn::Broadcast(inner) => {
                    for id in self.members.keys().cloned().collect::<Vec<_>>() {
                        self.dispatch_to_member(&id, None, ev, inner, &mut fx);
                    }
                }
            }
        }
        Ok(fx)
    }

    fn patch(&mut self, env: Self::Patch) -> Result<RevisionState, Alarm> {
        match env {
            GroupPatchEnvelope::MemberPatch { member_id, patch } => {
                let Some(entry) = self.members.get_mut(&member_id) else {
                    return Err(self.reject_patch(AlarmKind::PatchRejected, "unknown member"));
                };
                let Some(cell) = entry.cell.as_mut() else {
                    return Err(self.reject_patch(AlarmKind::PatchRejected, "unattached cell"));
                };
                let st = cell.patch_member(patch)?;
                entry.bundle.code_rev = st.active_rev().clone();
                Ok(self.state.clone())
            }
            GroupPatchEnvelope::ApplyGroupPlan(plan) => {
                if plan.generation <= self.generation
                    || self.state.is_probation()
                    || !plan.candidate_group_rev.is_valid()
                {
                    return Err(self.reject_patch(AlarmKind::PatchRejected, "invalid plan header"));
                }
                let ceiling: BTreeSet<_> = self.manifest.needs.iter().cloned().collect();
                let meta: BTreeMap<_, _> = self
                    .members
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            (v.bundle.code_rev.clone(), v.bundle.port_schema.clone()),
                        )
                    })
                    .collect();
                let prepared = prepare_group_plan(&ceiling, &meta, &self.routes, &plan)
                    .map_err(|e| self.reject_patch(AlarmKind::TopologyRejected, e.to_string()))?;
                self.lkg_routes = Some(self.routes.clone());
                self.routes = prepared.routes;
                self.added_in_probation.clear();
                self.standby_removed.clear();
                self.replaced_lkg.clear();

                for m in plan.mutations {
                    match m {
                        MemberMutation::ReplaceMember {
                            member_id,
                            new_bundle,
                            ..
                        } => {
                            if let Some(e) = self.members.get_mut(&member_id) {
                                self.replaced_lkg.insert(member_id, e.bundle.clone());
                                if let Some(c) = &mut e.cell {
                                    c.reset_to_clean_revision(new_bundle.code_rev.clone());
                                }
                                e.bundle = new_bundle;
                            }
                        }
                        MemberMutation::AddMember {
                            member_id,
                            bundle,
                            replicas,
                            fork_policy,
                            ..
                        } => {
                            self.added_in_probation.insert(member_id.clone());
                            self.members.insert(
                                member_id,
                                MemberEntry {
                                    bundle,
                                    replicas,
                                    fork_policy,
                                    cell: None,
                                    leases: BTreeMap::new(),
                                    exception_timestamps_ms: Vec::new(),
                                    circuit_tripped: false,
                                    needs_boot_sync: true,
                                },
                            );
                        }
                        MemberMutation::RemoveMember { member_id, .. } => {
                            if let Some(mut e) = self.members.remove(&member_id) {
                                e.leases.clear();
                                self.standby_removed.insert(member_id, e);
                            }
                        }
                    }
                }
                let lkg_rev = self.state.active_rev().clone();
                self.state = RevisionState::Probation {
                    active_rev: plan.candidate_group_rev,
                    lkg_rev,
                };
                self.generation = plan.generation;
                Ok(self.state.clone())
            }
            GroupPatchEnvelope::ConfirmGroupProbation {
                expected_generation,
            } => {
                if expected_generation != self.generation {
                    return Err(self.reject_patch(AlarmKind::PatchRejected, "generation mismatch"));
                }
                let RevisionState::Probation { active_rev, .. } = &self.state else {
                    return Err(self.reject_patch(AlarmKind::PatchRejected, "not in Probation"));
                };
                self.state = RevisionState::Stable {
                    active_rev: active_rev.clone(),
                };
                self.generation = self.generation.saturating_add(1);
                self.added_in_probation.clear();
                self.standby_removed.clear();
                self.replaced_lkg.clear();
                self.lkg_routes = None;
                Ok(self.state.clone())
            }
            GroupPatchEnvelope::RollbackGroupToLkg {
                expected_generation,
                reason,
            } => {
                if expected_generation != self.generation {
                    return Err(self.reject_patch(AlarmKind::PatchRejected, "generation mismatch"));
                }
                let RevisionState::Probation { lkg_rev, .. } = &self.state else {
                    return Err(self.reject_patch(AlarmKind::PatchRejected, "not in Probation"));
                };
                let restored_lkg = lkg_rev.clone();
                for added_id in std::mem::take(&mut self.added_in_probation) {
                    if let Some(removed) = self.members.remove(&added_id) {
                        let slots: Vec<_> = if removed.leases.is_empty() {
                            vec![None]
                        } else {
                            removed.leases.keys().copied().map(Some).collect()
                        };
                        for slot_id in slots {
                            self.pending_outputs.push(GroupOut::MemberFaulted {
                                member_id: added_id.clone(),
                                slot_id,
                                directive: ExceptionDirective::RespawnLkg,
                                exc: CellException {
                                    source: CogAddr::new(format!("{}/{added_id}", self.addr)),
                                    state: RevisionState::Stable {
                                        active_rev: removed.bundle.code_rev.clone(),
                                    },
                                    exception: ActorException {
                                        kind: ExceptionKind::InvariantViolation,
                                        message: format!("probation rollback teardown: {reason}"),
                                        retryable: true,
                                    },
                                },
                            });
                        }
                    }
                }
                for (id, old_b) in std::mem::take(&mut self.replaced_lkg) {
                    if let Some(e) = self.members.get_mut(&id) {
                        if let Some(c) = &mut e.cell {
                            c.reset_to_clean_revision(old_b.code_rev.clone());
                        }
                        e.bundle = old_b;
                    }
                }
                for (id, mut standby) in std::mem::take(&mut self.standby_removed) {
                    standby.needs_boot_sync = true;
                    self.members.insert(id, standby);
                }
                if let Some(prev) = self.lkg_routes.take() {
                    self.routes = prev;
                }
                self.state = RevisionState::Stable {
                    active_rev: restored_lkg,
                };
                self.generation = self.generation.saturating_add(1);
                Ok(self.state.clone())
            }
        }
    }
}
