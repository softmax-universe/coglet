//! Pure acyclic, grant-ceiling, and port-schema validator for `CogletGroup` topology patches.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::actor::{Actor, Alarm, CapName, CodeTreeHash, Effects, Event, EventPayload};
use crate::cell::{CellException, Coglet, LeafPatchEnvelope, ManagedCell, Manifest, RevisionState};
use crate::group::{DEFAULT_HEARTBEAT_MS, DEFAULT_LEASE_TTL_MS, MemberId, SlotId};

pub trait MemberCell<MIn, MOut>: Send {
    fn manifest(&self) -> &Manifest;
    fn revision_state(&self) -> &RevisionState;
    fn step_member(
        &mut self,
        events: &[Event<EventPayload<MIn>>],
    ) -> Result<Effects<MOut>, CellException>;
    fn patch_member(&mut self, patch: LeafPatchEnvelope) -> Result<RevisionState, Alarm>;
    fn reset_to_clean_revision(&mut self, rev: CodeTreeHash);
    fn fork_cow(&self) -> Option<Box<dyn MemberCell<MIn, MOut>>>;
}

impl<A> MemberCell<A::In, A::Out> for ManagedCell<A>
where
    A: Actor + Clone + Send + 'static,
    A::In: Clone,
{
    fn manifest(&self) -> &Manifest {
        Coglet::manifest(self)
    }
    fn revision_state(&self) -> &RevisionState {
        ManagedCell::revision_state(self)
    }
    fn step_member(
        &mut self,
        events: &[Event<EventPayload<A::In>>],
    ) -> Result<Effects<A::Out>, CellException> {
        Coglet::step(self, events)
    }
    fn patch_member(&mut self, patch: LeafPatchEnvelope) -> Result<RevisionState, Alarm> {
        Coglet::patch(self, patch)
    }
    fn reset_to_clean_revision(&mut self, rev: CodeTreeHash) {
        self.force_reset_revision(rev);
    }
    fn fork_cow(&self) -> Option<Box<dyn MemberCell<A::In, A::Out>>> {
        Some(Box::new(self.clone()))
    }
}

pub struct AdaptedMember<A: Actor, MIn, MOut> {
    cell: ManagedCell<A>,
    map_in: fn(&MIn) -> Option<A::In>,
    map_out: fn(A::Out) -> MOut,
}

impl<A: Actor, MIn, MOut> AdaptedMember<A, MIn, MOut> {
    pub fn new(
        cell: ManagedCell<A>,
        map_in: fn(&MIn) -> Option<A::In>,
        map_out: fn(A::Out) -> MOut,
    ) -> Self {
        Self {
            cell,
            map_in,
            map_out,
        }
    }
}

impl<A: Actor + Clone, MIn, MOut> Clone for AdaptedMember<A, MIn, MOut> {
    fn clone(&self) -> Self {
        Self {
            cell: self.cell.clone(),
            map_in: self.map_in,
            map_out: self.map_out,
        }
    }
}

impl<A, MIn, MOut> MemberCell<MIn, MOut> for AdaptedMember<A, MIn, MOut>
where
    A: Actor + Clone + Send + 'static,
    MIn: 'static,
    MOut: 'static,
{
    fn manifest(&self) -> &Manifest {
        Coglet::manifest(&self.cell)
    }
    fn revision_state(&self) -> &RevisionState {
        self.cell.revision_state()
    }
    fn step_member(
        &mut self,
        events: &[Event<EventPayload<MIn>>],
    ) -> Result<Effects<MOut>, CellException> {
        let mapped: Vec<_> = events
            .iter()
            .filter_map(|ev| {
                ev.payload.filter_map_msg(self.map_in).map(|payload| Event {
                    event_id: ev.event_id.clone(),
                    step: ev.step,
                    logical_time: ev.logical_time,
                    seed: ev.seed,
                    sender: ev.sender.clone(),
                    payload,
                })
            })
            .collect();
        if mapped.is_empty() {
            return Ok(Effects::new());
        }
        self.cell
            .step(&mapped)
            .map(|fx| fx.map_outputs(self.map_out))
    }
    fn patch_member(&mut self, patch: LeafPatchEnvelope) -> Result<RevisionState, Alarm> {
        self.cell.patch(patch)
    }
    fn reset_to_clean_revision(&mut self, rev: CodeTreeHash) {
        self.cell.force_reset_revision(rev);
    }
    fn fork_cow(&self) -> Option<Box<dyn MemberCell<MIn, MOut>>> {
        Some(Box::new(self.clone()))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum GroupIn<MIn> {
    Targeted {
        member_id: MemberId,
        slot_id: Option<SlotId>,
        msg: MIn,
    },
    Broadcast(MIn),
    AcquireLease {
        member_id: MemberId,
        slot_id: SlotId,
        lease_epoch: u64,
        now_ms: u64,
    },
    RenewHeartbeat {
        member_id: MemberId,
        slot_id: SlotId,
        lease_epoch: u64,
        now_ms: u64,
    },
    ReleaseLease {
        member_id: MemberId,
        slot_id: SlotId,
        lease_epoch: u64,
    },
    HeartbeatTick {
        now_ms: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum GroupOut<MOut> {
    Domain {
        member_id: MemberId,
        slot_id: Option<SlotId>,
        out: MOut,
    },
    MemberFaulted {
        member_id: MemberId,
        slot_id: Option<SlotId>,
        directive: ExceptionDirective,
        exc: CellException,
    },
    LeaseExpired {
        member_id: MemberId,
        slot_id: SlotId,
        lease_epoch: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortSchema {
    pub in_schema: String,
    pub out_schema: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberWiring {
    pub inbound_from: Vec<MemberId>,
    pub outbound_to: Vec<MemberId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CogletBundle {
    pub code_rev: CodeTreeHash,
    pub manifest: Manifest,
    pub port_schema: PortSchema,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReplicaPolicy {
    Singleton,
    ElasticPool {
        heartbeat_ms: u64,
        lease_ttl_ms: u64,
        max_exceptions_in_window: (u32, u64),
    },
}

impl ReplicaPolicy {
    pub fn elastic_5m(max_exceptions: u32, window_ms: u64) -> Self {
        Self::ElasticPool {
            heartbeat_ms: DEFAULT_HEARTBEAT_MS,
            lease_ttl_ms: DEFAULT_LEASE_TTL_MS,
            max_exceptions_in_window: (max_exceptions, window_ms),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ForkPolicy {
    CoWForkable,
    SharedCoordinator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DrainPolicy {
    QuiesceActiveLeases,
    ImmediateCancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExceptionDirective {
    RespawnLkg,
    RespawnActive,
    CircuitBreakerHold,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Error)]
pub enum TopologyAlarm {
    #[error("dangling route target `{0}`")]
    DanglingRoute(String),
    #[error("port schema mismatch {from} ({out_schema}) -> {to} ({in_schema})")]
    PortSchemaMismatch {
        from: MemberId,
        to: MemberId,
        out_schema: String,
        in_schema: String,
    },
    #[error("self-loop reroute on `{0}`")]
    SelfLoopReroute(MemberId),
    #[error("duplicate member `{0}`")]
    DuplicateMember(MemberId),
    #[error("unknown member `{0}`")]
    UnknownMember(MemberId),
    #[error("basis mismatch on `{member_id}`: expected {expected}, actual {actual}")]
    BasisMismatch {
        member_id: MemberId,
        expected: CodeTreeHash,
        actual: CodeTreeHash,
    },
    #[error("member `{member_id}` capability `{capability}` exceeds group grant ceiling")]
    GrantCeilingExceeded {
        member_id: MemberId,
        capability: CapName,
    },
    #[error("cycle detected in group routes")]
    CycleDetected,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemberMutation {
    ReplaceMember {
        member_id: MemberId,
        expected_rev: CodeTreeHash,
        new_bundle: CogletBundle,
    },
    AddMember {
        member_id: MemberId,
        bundle: CogletBundle,
        replicas: ReplicaPolicy,
        fork_policy: ForkPolicy,
        wiring: MemberWiring,
    },
    RemoveMember {
        member_id: MemberId,
        expected_rev: CodeTreeHash,
        drain: DrainPolicy,
        reroute_inbound_to: Option<MemberId>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupPatchPlan {
    pub generation: u64,
    pub candidate_group_rev: CodeTreeHash,
    pub mutations: Vec<MemberMutation>,
    pub updated_routes: BTreeMap<MemberId, Vec<MemberId>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroupPatchEnvelope {
    MemberPatch {
        member_id: MemberId,
        patch: LeafPatchEnvelope,
    },
    ApplyGroupPlan(GroupPatchPlan),
    ConfirmGroupProbation {
        expected_generation: u64,
    },
    RollbackGroupToLkg {
        expected_generation: u64,
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedTopology {
    pub schemas: BTreeMap<MemberId, PortSchema>,
    pub routes: BTreeMap<MemberId, Vec<MemberId>>,
}

pub fn prepare_group_plan(
    grant_ceiling: &BTreeSet<CapName>,
    current_members: &BTreeMap<MemberId, (CodeTreeHash, PortSchema)>,
    current_routes: &BTreeMap<MemberId, Vec<MemberId>>,
    plan: &GroupPatchPlan,
) -> Result<PreparedTopology, TopologyAlarm> {
    let mut next_members = current_members.clone();
    let mut routes = if plan.updated_routes.is_empty() {
        current_routes.clone()
    } else {
        plan.updated_routes.clone()
    };
    let check_grants = |id: &str, b: &CogletBundle| -> Result<(), TopologyAlarm> {
        if let Some(cap) = (!grant_ceiling.is_empty())
            .then(|| {
                b.manifest
                    .needs
                    .iter()
                    .find(|c| !grant_ceiling.contains(*c))
            })
            .flatten()
        {
            return Err(TopologyAlarm::GrantCeilingExceeded {
                member_id: id.to_owned(),
                capability: cap.clone(),
            });
        }
        Ok(())
    };

    let mut reroutes = Vec::new();
    for m in &plan.mutations {
        match m {
            MemberMutation::ReplaceMember {
                member_id,
                expected_rev,
                new_bundle,
            } => {
                let (actual, _) = next_members
                    .get(member_id)
                    .ok_or_else(|| TopologyAlarm::UnknownMember(member_id.clone()))?;
                if actual != expected_rev {
                    return Err(TopologyAlarm::BasisMismatch {
                        member_id: member_id.clone(),
                        expected: expected_rev.clone(),
                        actual: actual.clone(),
                    });
                }
                check_grants(member_id, new_bundle)?;
                next_members.insert(
                    member_id.clone(),
                    (new_bundle.code_rev.clone(), new_bundle.port_schema.clone()),
                );
            }
            MemberMutation::AddMember {
                member_id,
                bundle,
                wiring,
                ..
            } => {
                if next_members.contains_key(member_id) {
                    return Err(TopologyAlarm::DuplicateMember(member_id.clone()));
                }
                check_grants(member_id, bundle)?;
                next_members.insert(
                    member_id.clone(),
                    (bundle.code_rev.clone(), bundle.port_schema.clone()),
                );
                if !wiring.outbound_to.is_empty() {
                    routes
                        .entry(member_id.clone())
                        .or_default()
                        .extend(wiring.outbound_to.clone());
                }
                for caller in &wiring.inbound_from {
                    routes
                        .entry(caller.clone())
                        .or_default()
                        .push(member_id.clone());
                }
            }
            MemberMutation::RemoveMember {
                member_id,
                expected_rev,
                reroute_inbound_to,
                ..
            } => {
                let (actual, _) = next_members
                    .get(member_id)
                    .ok_or_else(|| TopologyAlarm::UnknownMember(member_id.clone()))?;
                if actual != expected_rev {
                    return Err(TopologyAlarm::BasisMismatch {
                        member_id: member_id.clone(),
                        expected: expected_rev.clone(),
                        actual: actual.clone(),
                    });
                }
                if let Some(t) = reroute_inbound_to {
                    if t == member_id {
                        return Err(TopologyAlarm::SelfLoopReroute(member_id.clone()));
                    }
                    reroutes.push((member_id.clone(), t.clone()));
                }
                next_members.remove(member_id);
                routes.remove(member_id);
            }
        }
    }

    for (old_id, target) in reroutes {
        if !next_members.contains_key(&target) {
            return Err(TopologyAlarm::DanglingRoute(target));
        }
        for targets in routes.values_mut() {
            for dst in targets.iter_mut().filter(|d| **d == old_id) {
                *dst = target.clone();
            }
            targets.sort();
            targets.dedup();
        }
    }

    for (src, targets) in &routes {
        let (_, src_s) = next_members
            .get(src)
            .ok_or_else(|| TopologyAlarm::DanglingRoute(src.clone()))?;
        for dst in targets {
            let (_, dst_s) = next_members
                .get(dst)
                .ok_or_else(|| TopologyAlarm::DanglingRoute(dst.clone()))?;
            if src_s.out_schema != dst_s.in_schema {
                return Err(TopologyAlarm::PortSchemaMismatch {
                    from: src.clone(),
                    to: dst.clone(),
                    out_schema: src_s.out_schema.clone(),
                    in_schema: dst_s.in_schema.clone(),
                });
            }
        }
    }

    fn dfs<'a>(
        n: &'a str,
        routes: &'a BTreeMap<MemberId, Vec<MemberId>>,
        c: &mut BTreeMap<&'a str, u8>,
    ) -> bool {
        c.insert(n, 1);
        for d in routes.get(n).into_iter().flatten() {
            match c.get(d.as_str()).copied().unwrap_or(0) {
                1 => return false,
                0 if !dfs(d.as_str(), routes, c) => return false,
                _ => {}
            }
        }
        c.insert(n, 2);
        true
    }
    let mut color = BTreeMap::new();
    for m in next_members.keys() {
        if color.get(m.as_str()).copied().unwrap_or(0) == 0 && !dfs(m.as_str(), &routes, &mut color)
        {
            return Err(TopologyAlarm::CycleDetected);
        }
    }
    Ok(PreparedTopology {
        schemas: next_members.into_iter().map(|(k, (_, s))| (k, s)).collect(),
        routes,
    })
}
