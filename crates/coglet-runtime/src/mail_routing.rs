//! Internal Coglet mail routing, single-hop delegated worker sub-tables,
//! outbound Erlang structuring, and non-optimistic `hub.routing` action staging.
//!
//! `cogletd` (`coglet-runtime`) is the base supervisor Coglet. Its inbound
//! `Router` drains into `CogletMailRouter` (`Router::drain_into_mail_router`),
//! which evaluates the same Erlang `receive ... end` routing language locally as
//! it stages to `coglet-hub` via `hub.routing` when granted an
//! `ExternalWorkerCapability`.

use sha2::{Digest, Sha256};

/// Owner-computed revision over the crypto-free Types canonical representation.
pub fn table_revision(table: &ErlangMailTable) -> String {
    format!("{:x}", Sha256::digest(table.canonical_bytes()))
}

trait Revision {
    fn revision_sha256(&self) -> String;
}
impl Revision for ErlangMailTable {
    fn revision_sha256(&self) -> String {
        table_revision(self)
    }
}

use coglet_types::{
    Action, Event, ProfileMap, Value as CborValue,
    mail_routing::{
        ErlangMailTable, ErlangSendTemplate, HUB_ROUTING_CAPABILITY, HeadPattern, MailClause,
        RouteTarget, RoutingPatch, RoutingUpdate, TermPat, is_atom_ident,
        is_reserved_nondivertible_domain,
    },
    validate,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const MAX_LOCAL_MAILBOX_DEPTH: usize = 256;
pub const MAX_LOCAL_WORKERS: usize = 64;
pub const MAX_EXTERNAL_WORKERS: usize = 64;

/// Tuple returned for each event drained from `Router` into `CogletMailRouter`:
/// `(arrival_ordinal, delivered_target, destructured_bindings)`.
pub type DrainedMailEntry = (u64, RouteTarget, BTreeMap<String, CborValue>);

/// Identity of the local caller requesting an internal routing table update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalCaller {
    Supervisor,
    Worker(String),
}

/// Optional permission granted by the supervisor allowing a local worker `w`
/// to maintain its own single-hop delegated sub-table over mail already routed
/// to `w` by the supervisor's top-level table.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerSelfRoutePolicy {
    pub delegable_workers: BTreeSet<String>,
}

/// Capability held by a supervisor Coglet (`cogletd`) over an external worker
/// Coglet (`coglet:<64-hex>`) registered on the same Hub.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalWorkerCapability {
    pub worker_coglet_id: String,
    pub generation: u64,
    pub allowed_prefixes: BTreeSet<String>,
}

impl ExternalWorkerCapability {
    pub fn validate_for_supervisor(&self, supervisor_coglet_id: &str) -> Result<(), String> {
        validate("coglet-id", &CborValue::Text(self.worker_coglet_id.clone()))?;
        if self.worker_coglet_id == supervisor_coglet_id {
            return Err("external worker capability cannot target supervisor itself".into());
        }
        if self.generation == 0 {
            return Err("external worker capability generation must be >= 1".into());
        }
        if self.allowed_prefixes.is_empty() || self.allowed_prefixes.len() > 32 {
            return Err(
                "external worker capability allowed_prefixes must have 1..=32 atoms".into(),
            );
        }
        for prefix in &self.allowed_prefixes {
            if !is_atom_ident(prefix) {
                return Err(format!("invalid event domain atom prefix {prefix:?}"));
            }
            if is_reserved_nondivertible_domain(prefix) {
                return Err(format!(
                    "reserved prefix {prefix:?} cannot be diverted to an external worker"
                ));
            }
        }
        Ok(())
    }
}

/// Runtime mail router for a supervisor Coglet (`cogletd`).
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CogletMailRouter {
    supervisor_coglet_id: String,
    supervisor_table: ErlangMailTable,
    supervisor_queue: VecDeque<Event>,
    local_workers: BTreeMap<String, VecDeque<Event>>,
    worker_policies: BTreeMap<String, WorkerSelfRoutePolicy>,
    worker_subtables: BTreeMap<String, ErlangMailTable>,
    external_workers: BTreeMap<String, ExternalWorkerCapability>,
    hub_table_shadow: ErlangMailTable,
    pending_hub_table: Option<ErlangMailTable>,
    #[serde(default)]
    consumed: BTreeMap<String, u64>,
}

impl CogletMailRouter {
    pub fn new(supervisor_coglet_id: impl Into<String>) -> Result<Self, String> {
        let supervisor_coglet_id = supervisor_coglet_id.into();
        validate("coglet-id", &CborValue::Text(supervisor_coglet_id.clone()))?;
        Ok(Self {
            supervisor_coglet_id,
            supervisor_table: ErlangMailTable::default_self(),
            supervisor_queue: VecDeque::new(),
            local_workers: BTreeMap::new(),
            worker_policies: BTreeMap::new(),
            worker_subtables: BTreeMap::new(),
            external_workers: BTreeMap::new(),
            hub_table_shadow: ErlangMailTable::default_self(),
            pending_hub_table: None,
            consumed: BTreeMap::new(),
        })
    }

    /// Monotonic acknowledgement token: consumption advances by count and
    /// worker retirement reserves one extra epoch. Retained across name reuse.
    pub fn local_offset(&self, target: &RouteTarget) -> u64 {
        self.consumed.get(&target.to_erlang()).copied().unwrap_or(0)
    }

    pub(crate) fn validate_recovered(&self, owner: &str) -> Result<(), String> {
        if self.supervisor_coglet_id != owner {
            return Err("mail router owner mismatch".into());
        }
        if self.local_workers.len() > MAX_LOCAL_WORKERS
            || self.external_workers.len() > MAX_EXTERNAL_WORKERS
        {
            return Err("recovered mail worker table full".into());
        }
        for table in std::iter::once(&self.supervisor_table)
            .chain(self.worker_subtables.values())
            .chain(std::iter::once(&self.hub_table_shadow))
            .chain(self.pending_hub_table.iter())
        {
            ErlangMailTable::new(table.clauses().to_vec())?;
        }
        for worker in self.local_workers.keys() {
            if !is_atom_ident(worker) {
                return Err("invalid local worker id".into());
            }
        }
        for worker in self.supervisor_table.referenced_workers() {
            if !self.local_workers.contains_key(worker) {
                return Err("missing local worker".into());
            }
        }
        for (worker, policy) in &self.worker_policies {
            if !self.local_workers.contains_key(worker)
                || policy
                    .delegable_workers
                    .iter()
                    .any(|w| !self.local_workers.contains_key(w))
            {
                return Err("invalid recovered self-routing policy".into());
            }
        }
        for (worker, subtable) in &self.worker_subtables {
            let policy = self
                .worker_policies
                .get(worker)
                .ok_or("missing worker policy")?;
            if subtable
                .referenced_workers()
                .iter()
                .any(|w| *w != worker && !policy.delegable_workers.contains(*w))
            {
                return Err("recovered subtable exceeds delegation".into());
            }
        }
        for (id, cap) in &self.external_workers {
            if id != &cap.worker_coglet_id {
                return Err("worker capability identity mismatch".into());
            }
            cap.validate_for_supervisor(owner)?;
        }
        self.validate_hub_candidate(&self.hub_table_shadow)?;
        if let Some(pending) = &self.pending_hub_table {
            self.validate_hub_candidate(pending)?;
        }
        for queue in std::iter::once(&self.supervisor_queue).chain(self.local_workers.values()) {
            if queue.len() > MAX_LOCAL_MAILBOX_DEPTH {
                return Err("recovered local mailbox full".into());
            }
            for event in queue {
                event.to_cbor()?;
            }
        }
        Ok(())
    }

    pub fn supervisor_coglet_id(&self) -> &str {
        &self.supervisor_coglet_id
    }

    pub fn supervisor_table(&self) -> &ErlangMailTable {
        &self.supervisor_table
    }

    pub fn worker_subtable(&self, worker_id: &str) -> Option<&ErlangMailTable> {
        self.worker_subtables.get(worker_id)
    }

    pub fn hub_table_shadow(&self) -> &ErlangMailTable {
        &self.hub_table_shadow
    }

    pub fn pending_hub_table(&self) -> Option<&ErlangMailTable> {
        self.pending_hub_table.as_ref()
    }

    pub fn register_local_worker(&mut self, worker_id: impl Into<String>) -> Result<(), String> {
        let worker_id = worker_id.into();
        if !is_atom_ident(&worker_id) {
            return Err(format!(
                "local worker id {worker_id:?} must be a lowercase atom identifier"
            ));
        }
        if !self.local_workers.contains_key(&worker_id)
            && self.local_workers.len() >= MAX_LOCAL_WORKERS
        {
            return Err("local worker table full".into());
        }
        self.local_workers.entry(worker_id).or_default();
        Ok(())
    }

    pub fn unregister_local_worker(&mut self, worker_id: &str) -> Result<Vec<Event>, String> {
        let queue = self
            .local_workers
            .get(worker_id)
            .ok_or_else(|| format!("unknown local worker {worker_id:?}"))?;
        // Never hand unacknowledged custody back as an ephemeral return value.
        if !queue.is_empty() {
            return Err("local worker mailbox must be acknowledged before removal".into());
        }
        // Reserve an acknowledgement epoch even for an empty mailbox. A removed
        // worker name may be reused, but old offset tokens must never be reused.
        let target = RouteTarget::Worker(worker_id.to_owned());
        let retired = self
            .local_offset(&target)
            .checked_add(1)
            .ok_or("local offset exhausted")?;
        self.consumed.insert(target.to_erlang(), retired);
        let queue = self.local_workers.remove(worker_id).unwrap();
        self.worker_policies.remove(worker_id);
        self.worker_subtables.remove(worker_id);
        self.supervisor_table = self.supervisor_table.scrub_worker(worker_id);
        for policy in self.worker_policies.values_mut() {
            policy.delegable_workers.remove(worker_id);
        }
        for sub in self.worker_subtables.values_mut() {
            *sub = sub.scrub_worker(worker_id);
        }
        Ok(queue.into_iter().collect())
    }

    pub fn grant_worker_self_routing(
        &mut self,
        worker_id: &str,
        policy: WorkerSelfRoutePolicy,
    ) -> Result<(), String> {
        if !self.local_workers.contains_key(worker_id) {
            return Err(format!("unknown local worker {worker_id:?}"));
        }
        for target in &policy.delegable_workers {
            if !self.local_workers.contains_key(target) {
                return Err(format!(
                    "delegable worker {target:?} is not a registered local worker"
                ));
            }
        }
        let existing = self
            .worker_subtables
            .remove(worker_id)
            .unwrap_or_else(ErlangMailTable::default_self);
        let scrubbed_clauses = existing
            .clauses()
            .iter()
            .map(|c| match &c.target {
                RouteTarget::Worker(sub)
                    if sub != worker_id && !policy.delegable_workers.contains(sub) =>
                {
                    MailClause {
                        pattern: c.pattern.clone(),
                        target: RouteTarget::SelfSupervisor,
                    }
                }
                _ => c.clone(),
            })
            .collect();
        let next_sub = ErlangMailTable::new(scrubbed_clauses)?;
        self.worker_subtables.insert(worker_id.to_owned(), next_sub);
        self.worker_policies.insert(worker_id.to_owned(), policy);
        Ok(())
    }

    pub fn revoke_worker_self_routing(&mut self, worker_id: &str) {
        self.worker_policies.remove(worker_id);
        self.worker_subtables.remove(worker_id);
    }

    pub fn apply_local_update(
        &mut self,
        caller: &LocalCaller,
        update: &RoutingUpdate,
    ) -> Result<String, String> {
        match caller {
            LocalCaller::Supervisor => {
                let next = self
                    .supervisor_table
                    .apply_update(update, &table_revision(&self.supervisor_table))?;
                for w in next.referenced_workers() {
                    if !self.local_workers.contains_key(w) {
                        return Err(format!(
                            "routing clause references unregistered worker {w:?}"
                        ));
                    }
                }
                let rev = next.revision_sha256();
                self.supervisor_table = next;
                Ok(rev)
            }
            LocalCaller::Worker(worker_id) => {
                if !self.local_workers.contains_key(worker_id) {
                    return Err(format!("unknown local worker {worker_id:?}"));
                }
                let policy = self
                    .worker_policies
                    .get(worker_id)
                    .ok_or_else(|| format!("worker {worker_id:?} lacks self-routing permission"))?;
                let current = self
                    .worker_subtables
                    .get(worker_id)
                    .cloned()
                    .unwrap_or_else(ErlangMailTable::default_self);
                let next = current.apply_update(update, &table_revision(&current))?;
                for target in next.referenced_workers() {
                    if target != worker_id && !policy.delegable_workers.contains(target) {
                        return Err(format!(
                            "worker {worker_id:?} is not permitted to delegate mail to {target:?}"
                        ));
                    }
                    if !self.local_workers.contains_key(target) {
                        return Err(format!("delegated target {target:?} is not registered"));
                    }
                }
                let rev = next.revision_sha256();
                self.worker_subtables.insert(worker_id.clone(), next);
                Ok(rev)
            }
        }
    }

    pub fn route_and_destructure_local(
        &mut self,
        event: Event,
    ) -> Result<(RouteTarget, BTreeMap<String, CborValue>), String> {
        event.to_cbor()?;
        let (sup_target, sup_bindings) = match self.supervisor_table.route_event(&event) {
            Some((t, b)) => (t.clone(), b),
            None => (RouteTarget::SelfSupervisor, BTreeMap::new()),
        };

        let (final_target, final_bindings) = match sup_target {
            RouteTarget::SelfSupervisor => (RouteTarget::SelfSupervisor, sup_bindings),
            RouteTarget::Worker(ref w) => {
                if let (Some(policy), Some(subtable)) =
                    (self.worker_policies.get(w), self.worker_subtables.get(w))
                {
                    match subtable.route_event(&event) {
                        Some((RouteTarget::SelfSupervisor, sub_b)) => {
                            (RouteTarget::Worker(w.clone()), sub_b)
                        }
                        Some((RouteTarget::Worker(sub), sub_b))
                            if (sub == w || policy.delegable_workers.contains(sub))
                                && self.local_workers.contains_key(sub) =>
                        {
                            (RouteTarget::Worker(sub.clone()), sub_b)
                        }
                        _ => (RouteTarget::Worker(w.clone()), sup_bindings),
                    }
                } else {
                    (RouteTarget::Worker(w.clone()), sup_bindings)
                }
            }
        };

        let queue = match &final_target {
            RouteTarget::SelfSupervisor => &mut self.supervisor_queue,
            RouteTarget::Worker(w) => self
                .local_workers
                .get_mut(w)
                .ok_or_else(|| format!("target local worker {w:?} missing"))?,
        };
        if queue.len() >= MAX_LOCAL_MAILBOX_DEPTH {
            return Err("target local mailbox full".into());
        }
        queue.push_back(event);
        Ok((final_target, final_bindings))
    }

    pub fn queue_len_local(&self, target: &RouteTarget) -> Result<usize, String> {
        match target {
            RouteTarget::SelfSupervisor => Ok(self.supervisor_queue.len()),
            RouteTarget::Worker(w) => self
                .local_workers
                .get(w)
                .map(VecDeque::len)
                .ok_or_else(|| format!("unknown local worker {w:?}")),
        }
    }

    pub fn pending_local(&self, target: &RouteTarget) -> Result<Vec<&Event>, String> {
        match target {
            RouteTarget::SelfSupervisor => Ok(self.supervisor_queue.iter().collect()),
            RouteTarget::Worker(w) => self
                .local_workers
                .get(w)
                .map(|q| q.iter().collect())
                .ok_or_else(|| format!("unknown local worker {w:?}")),
        }
    }

    pub fn consume_local(
        &mut self,
        target: &RouteTarget,
        count: usize,
    ) -> Result<Vec<Event>, String> {
        let queue = match target {
            RouteTarget::SelfSupervisor => &mut self.supervisor_queue,
            RouteTarget::Worker(w) => self
                .local_workers
                .get_mut(w)
                .ok_or_else(|| format!("unknown local worker {w:?}"))?,
        };
        if count > queue.len() {
            return Err("cannot consume absent local mail".into());
        }
        let key = target.to_erlang();
        let offset = self
            .consumed
            .get(&key)
            .copied()
            .unwrap_or(0)
            .checked_add(count as u64)
            .ok_or("local consumption offset exhausted")?;
        self.consumed.insert(key, offset);
        Ok(queue.drain(..count).collect())
    }

    pub fn structure_outbound_event(
        template: &ErlangSendTemplate,
        bindings: &BTreeMap<String, CborValue>,
        source: &str,
        seq: u64,
        logical_time: u64,
        correlation_id: &str,
    ) -> Result<Event, String> {
        let (kind, payload) = template.structure(bindings)?;
        let ev = Event {
            source: source.to_owned(),
            kind,
            seq,
            logical_time,
            payload,
            correlation_id: correlation_id.to_owned(),
        };
        ev.to_cbor()?;
        Ok(ev)
    }

    pub fn structure_outbound_action(
        &self,
        template: &ErlangSendTemplate,
        bindings: &BTreeMap<String, CborValue>,
        action_id: &str,
        deadline: u64,
        correlation_id: &str,
    ) -> Result<Action, String> {
        let (capability, args) = template.structure(bindings)?;
        let act = Action {
            id: action_id.to_owned(),
            coglet: self.supervisor_coglet_id.clone(),
            capability,
            args,
            deadline,
            correlation_id: correlation_id.to_owned(),
        };
        act.to_cbor()?;
        Ok(act)
    }

    /// Install or advance an `ExternalWorkerCapability`, scrubbing any existing
    /// clauses in `hub_table_shadow` whose prefixes were narrowed away so the
    /// local shadow stays bit-for-bit aligned with `coglet-hub`.
    pub fn grant_external_worker(&mut self, cap: ExternalWorkerCapability) -> Result<(), String> {
        cap.validate_for_supervisor(&self.supervisor_coglet_id)?;
        if let Some(existing) = self.external_workers.get(&cap.worker_coglet_id) {
            if cap.generation <= existing.generation {
                return Err(format!(
                    "external worker generation {} must exceed existing {}",
                    cap.generation, existing.generation
                ));
            }
        } else if self.external_workers.len() >= MAX_EXTERNAL_WORKERS {
            return Err("external worker capability table full".into());
        }
        self.hub_table_shadow = self
            .hub_table_shadow
            .scrub_worker_prefixes(&cap.worker_coglet_id, Some(&cap.allowed_prefixes));
        self.external_workers
            .insert(cap.worker_coglet_id.clone(), cap);
        if self
            .pending_hub_table
            .as_ref()
            .is_some_and(|t| self.validate_hub_candidate(t).is_err())
        {
            self.pending_hub_table = None;
        }
        Ok(())
    }

    /// Revoke an `ExternalWorkerCapability`, rewriting clauses targeting that
    /// worker in `hub_table_shadow` back to `self` in lockstep with `coglet-hub`.
    pub fn revoke_external_worker(&mut self, worker_coglet_id: &str) {
        self.external_workers.remove(worker_coglet_id);
        self.hub_table_shadow = self
            .hub_table_shadow
            .scrub_worker_prefixes(worker_coglet_id, None);
        if self
            .pending_hub_table
            .as_ref()
            .is_some_and(|t| t.referenced_workers().contains(worker_coglet_id))
        {
            self.pending_hub_table = None;
        }
    }

    pub fn stage_hub_routing_replace(
        &mut self,
        erlang_source: &str,
        action_id: &str,
        deadline: u64,
        correlation_id: &str,
    ) -> Result<(JsonValue, String), String> {
        if self.pending_hub_table.is_some() {
            return Err(
                "another hub.routing update is pending; call ack_hub_routing or abort_pending_hub_routing first"
                    .into(),
            );
        }
        let candidate = ErlangMailTable::parse(erlang_source)?;
        self.validate_hub_candidate(&candidate)?;
        let update = RoutingUpdate {
            base_revision: self.hub_table_shadow.revision_sha256(),
            patch: RoutingPatch::Replace {
                source: candidate.to_canonical_erlang(),
            },
        };
        let verified = self
            .hub_table_shadow
            .apply_update(&update, &table_revision(&self.hub_table_shadow))?;
        let next_rev = verified.revision_sha256();
        let action_json =
            self.build_hub_routing_action(&update, action_id, deadline, correlation_id)?;
        self.pending_hub_table = Some(verified);
        Ok((action_json, next_rev))
    }

    pub fn stage_hub_routing_diff(
        &mut self,
        next_erlang_source: &str,
        action_id: &str,
        deadline: u64,
        correlation_id: &str,
    ) -> Result<(JsonValue, String), String> {
        if self.pending_hub_table.is_some() {
            return Err(
                "another hub.routing update is pending; call ack_hub_routing or abort_pending_hub_routing first"
                    .into(),
            );
        }
        let candidate = ErlangMailTable::parse(next_erlang_source)?;
        self.validate_hub_candidate(&candidate)?;
        let diff = self.hub_table_shadow.unified_diff_to(&candidate);
        let update = RoutingUpdate {
            base_revision: self.hub_table_shadow.revision_sha256(),
            patch: RoutingPatch::UnifiedDiff { diff },
        };
        let verified = self
            .hub_table_shadow
            .apply_update(&update, &table_revision(&self.hub_table_shadow))?;
        if verified != candidate {
            return Err("internal diff round-trip mismatch".into());
        }
        let next_rev = verified.revision_sha256();
        let action_json =
            self.build_hub_routing_action(&update, action_id, deadline, correlation_id)?;
        self.pending_hub_table = Some(verified);
        Ok((action_json, next_rev))
    }

    pub fn ack_hub_routing(&mut self, committed_revision: &str) -> Result<(), String> {
        if let Some(pending) = &self.pending_hub_table
            && pending.revision_sha256() == committed_revision
        {
            self.hub_table_shadow = pending.clone();
            self.pending_hub_table = None;
            return Ok(());
        }
        if self.hub_table_shadow.revision_sha256() == committed_revision {
            // Delayed duplicate ACKs cannot discard a newer staged candidate.
            return Ok(());
        }
        Err(format!(
            "hub.routing ack revision {committed_revision:?} does not match pending candidate"
        ))
    }

    pub fn abort_pending_hub_routing(&mut self) {
        self.pending_hub_table = None;
    }

    pub fn sync_hub_routing_shadow(&mut self, committed_table: ErlangMailTable) {
        self.hub_table_shadow = committed_table;
        self.pending_hub_table = None;
    }

    fn validate_hub_candidate(&self, table: &ErlangMailTable) -> Result<(), String> {
        for clause in table.clauses() {
            let RouteTarget::Worker(worker_id) = &clause.target else {
                continue;
            };
            let cap = self
                .external_workers
                .get(worker_id)
                .ok_or_else(|| format!("no active external worker capability for {worker_id:?}"))?;
            let HeadPattern::Tuple { segments, .. } = &clause.pattern else {
                return Err(format!(
                    "catch-all clause cannot divert all mail to external worker {worker_id:?}"
                ));
            };
            let Some(TermPat::Atom { value: domain }) = segments.first() else {
                return Err(format!(
                    "clause targeting external worker {worker_id:?} must pin a literal leading domain atom"
                ));
            };
            if is_reserved_nondivertible_domain(domain) {
                return Err(format!(
                    "reserved prefix {domain:?} cannot be diverted to external worker"
                ));
            }
            if !cap.allowed_prefixes.contains(domain) {
                return Err(format!(
                    "external worker {worker_id:?} lacks prefix grant for {domain:?}"
                ));
            }
        }
        Ok(())
    }

    fn build_hub_routing_action(
        &self,
        update: &RoutingUpdate,
        action_id: &str,
        deadline: u64,
        correlation_id: &str,
    ) -> Result<JsonValue, String> {
        let args: ProfileMap = ErlangMailTable::update_to_action_args(update);
        let action = Action {
            id: action_id.to_owned(),
            coglet: self.supervisor_coglet_id.clone(),
            capability: HUB_ROUTING_CAPABILITY.to_owned(),
            args: args.clone(),
            deadline,
            correlation_id: correlation_id.to_owned(),
        };
        action.to_cbor()?;
        let mut json_args = JsonMap::new();
        for (k, v) in &args {
            json_args.insert(k.clone(), cbor_to_json(v)?);
        }
        Ok(json!({
            "id": action.id,
            "coglet": action.coglet,
            "capability": action.capability,
            "args": JsonValue::Object(json_args),
            "deadline": action.deadline,
            "correlation_id": action.correlation_id,
        }))
    }
}

fn cbor_to_json(v: &CborValue) -> Result<JsonValue, String> {
    match v {
        CborValue::Null => Ok(JsonValue::Null),
        CborValue::Bool(b) => Ok(JsonValue::Bool(*b)),
        CborValue::Text(s) => Ok(JsonValue::String(s.clone())),
        CborValue::Integer(i) => {
            let n = i128::from(*i);
            if let Ok(u) = u64::try_from(n) {
                Ok(json!(u))
            } else if let Ok(s) = i64::try_from(n) {
                Ok(json!(s))
            } else {
                Err("integer outside profile range".into())
            }
        }
        CborValue::Array(items) => items.iter().map(cbor_to_json).collect(),
        CborValue::Map(entries) => {
            let mut m = JsonMap::new();
            for (k, val) in entries {
                let CborValue::Text(key) = k else {
                    return Err("non-text CBOR map key".into());
                };
                m.insert(key.clone(), cbor_to_json(val)?);
            }
            Ok(JsonValue::Object(m))
        }
        _ => Err("non-profile CBOR value".into()),
    }
}
