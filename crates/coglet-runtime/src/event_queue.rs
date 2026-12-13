//! Event queue management, local hub registration, and internal supervisor/worker
//! mail routing for multi-worker Coglets.
//!
//! A [`CogletEventQueue`] models one Coglet's runtime boundary:
//! - **Supervisor identity & pinned interrupt port:** The initial supervisor
//!   ([`MailTarget::Supervisor`]) owns a dedicated bounded interrupt queue that
//!   remains reachable even when `stdin` (`*`) has been handed off to a worker.
//! - **Supervisor-only governance:** Only [`MailTarget::Supervisor`] may register
//!   or update the Coglet's [`HubRegistration`], add or retire workers, or update
//!   the [`CableRouteTable`].
//! - **Declarative cable routing (`stdin`) & merged outbox (`stdout`):** Inbound
//!   events are validated against the runtime [`ContractProfile`] and routed via
//!   the active [`CableRouteTable`] into per-target [`Router`] queues; outbound
//!   actions from the supervisor and registered workers merge in commit order onto
//!   a bounded `stdout` outbox.

use crate::{ContractProfile, Result, Router, Snapshot, filesystem::decode_hex, profile_value};
use coglet_types::{
    ProfileMap, Value as CborValue,
    cable::{
        CABLE_ROUTES_PATH, CableRouteTable, HUB_REGISTRATION_PATH, HubRegistration, MAX_WORKERS,
        MailBindings, MailPattern, MailTarget, valid_ident, valid_nonblank,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

pub const MAX_INTERRUPTS: usize = 64;
pub const MAX_OUTBOX: usize = 512;

/// Out-of-band runtime signal pinned exclusively to [`MailTarget::Supervisor`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SupervisorInterrupt {
    pub seq: u64,
    pub logical_time: u64,
    pub reason: String,
    pub payload: Value,
}

/// Receipt returned when a supervisor registers or updates its local hub bindings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HubRegistrationReceipt {
    pub coglet_id: String,
    pub hub_address: String,
    pub epoch: u64,
    pub subscribes: Vec<String>,
    pub needs: Vec<String>,
    pub owns: Vec<String>,
}

/// Result of dispatching one inbound event through the Coglet's [`CableRouteTable`].
#[derive(Clone, Debug, PartialEq)]
pub enum RouteDisposition {
    Delivered {
        target: MailTarget,
        ordinal: u64,
        bindings: MailBindings,
    },
    Dropped,
}

/// One validated outbound message merged onto the Coglet's `stdout` outbox junction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutboundEnvelope {
    pub seq: u64,
    pub sender: MailTarget,
    pub action: Value,
}

/// Per-Coglet event queue coordinator managing hub registration, worker queues,
/// cable routing, and the pinned supervisor interrupt port.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CogletEventQueue {
    coglet_id: String,
    contract_profile: ContractProfile,
    queue_capacity: usize,
    supervisor_queue: Router,
    worker_queues: BTreeMap<String, Router>,
    routing_table: CableRouteTable,
    hub_registration: Option<HubRegistration>,
    registration_epoch: u64,
    interrupts: VecDeque<SupervisorInterrupt>,
    next_interrupt_seq: u64,
    outbox: VecDeque<OutboundEnvelope>,
    next_outbox_seq: u64,
}

impl CogletEventQueue {
    pub fn new(coglet_id: impl Into<String>, queue_capacity: usize) -> Result<Self> {
        Self::with_contract_profile(coglet_id, queue_capacity, ContractProfile::Surface01)
    }

    pub fn with_contract_profile(
        coglet_id: impl Into<String>,
        queue_capacity: usize,
        contract_profile: ContractProfile,
    ) -> Result<Self> {
        let coglet_id = coglet_id.into();
        if !valid_nonblank(&coglet_id, 256) {
            return Err("invalid coglet_id".into());
        }
        let supervisor_queue = Router::with_contract_profile(queue_capacity, contract_profile)?;
        Ok(Self {
            coglet_id,
            contract_profile,
            queue_capacity,
            supervisor_queue,
            worker_queues: BTreeMap::new(),
            routing_table: CableRouteTable::default_supervisor(),
            hub_registration: None,
            registration_epoch: 0,
            interrupts: VecDeque::new(),
            next_interrupt_seq: 0,
            outbox: VecDeque::new(),
            next_outbox_seq: 0,
        })
    }

    pub fn coglet_id(&self) -> &str {
        &self.coglet_id
    }

    pub fn routing_table(&self) -> &CableRouteTable {
        &self.routing_table
    }

    pub fn hub_registration(&self) -> Option<&HubRegistration> {
        self.hub_registration.as_ref()
    }

    pub fn registration_epoch(&self) -> u64 {
        self.registration_epoch
    }

    pub fn worker_ids(&self) -> impl Iterator<Item = &str> {
        self.worker_queues.keys().map(String::as_str)
    }

    fn require_supervisor(caller: &MailTarget) -> Result<()> {
        if *caller != MailTarget::Supervisor {
            return Err(
                "permission_denied: only supervisor may manage hub registration or cable routing"
                    .into(),
            );
        }
        Ok(())
    }

    /// Provision a bounded mail queue for a named worker slot (`1..=MAX_WORKERS`).
    pub fn register_worker(&mut self, caller: &MailTarget, worker_id: &str) -> Result<()> {
        Self::require_supervisor(caller)?;
        if !valid_ident(worker_id) {
            return Err(format!("invalid worker id {worker_id:?}"));
        }
        if self.worker_queues.contains_key(worker_id) {
            return Err(format!("conflict: worker {worker_id:?} already registered"));
        }
        if self.worker_queues.len() >= MAX_WORKERS {
            return Err("resource_exhausted: worker limit reached".into());
        }
        let router = Router::with_contract_profile(self.queue_capacity, self.contract_profile)?;
        self.worker_queues.insert(worker_id.to_owned(), router);
        Ok(())
    }

    /// Retire an idle worker slot once no active routing rule targets it and its queue is drained.
    pub fn retire_worker(&mut self, caller: &MailTarget, worker_id: &str) -> Result<()> {
        Self::require_supervisor(caller)?;
        if self.routing_table.referenced_workers().contains(worker_id) {
            return Err(format!(
                "conflict: worker {worker_id:?} is still referenced by cable routing table"
            ));
        }
        let Some(queue) = self.worker_queues.get(worker_id) else {
            return Err(format!("unknown worker {worker_id:?}"));
        };
        if !queue.is_empty() {
            return Err(format!(
                "conflict: worker {worker_id:?} has unconsumed mail"
            ));
        }
        self.worker_queues.remove(worker_id);
        Ok(())
    }

    /// Update the Coglet's internal cable routing table (`stdin` -> supervisor / workers).
    pub fn set_routing_table(&mut self, caller: &MailTarget, table: CableRouteTable) -> Result<()> {
        Self::require_supervisor(caller)?;
        self.validate_table_targets(&table)?;
        self.routing_table = table;
        Ok(())
    }

    fn validate_table_targets(&self, table: &CableRouteTable) -> Result<()> {
        table.validate()?;
        for worker_id in table.referenced_workers() {
            if !self.worker_queues.contains_key(worker_id) {
                return Err(format!(
                    "unknown worker {worker_id:?} in cable routing table"
                ));
            }
        }
        Ok(())
    }

    /// Register or update how this Coglet binds to its local router hub.
    pub fn register_hub(
        &mut self,
        caller: &MailTarget,
        registration: HubRegistration,
    ) -> Result<HubRegistrationReceipt> {
        Self::require_supervisor(caller)?;
        self.validate_hub_registration(&registration)?;
        let next_epoch = self
            .registration_epoch
            .checked_add(1)
            .ok_or("registration epoch exhausted")?;
        let receipt = HubRegistrationReceipt {
            coglet_id: registration.coglet_id.clone(),
            hub_address: registration.hub_address.clone(),
            epoch: next_epoch,
            subscribes: registration.subscribes.clone(),
            needs: registration.needs.clone(),
            owns: registration.owns.clone(),
        };
        self.hub_registration = Some(registration);
        self.registration_epoch = next_epoch;
        Ok(receipt)
    }

    fn validate_hub_registration(&self, registration: &HubRegistration) -> Result<()> {
        registration.validate()?;
        if registration.coglet_id != self.coglet_id {
            return Err("hub registration coglet_id mismatch".into());
        }
        Ok(())
    }

    /// Atomically apply any staged hub registration and cable routing table committed
    /// by a Wasm supervisor step under `/data/runtime/*`.
    pub fn sync_from_supervisor_snapshot(
        &mut self,
        snapshot: &Snapshot,
    ) -> Result<Option<HubRegistrationReceipt>> {
        let next_reg = match snapshot.files().get(HUB_REGISTRATION_PATH) {
            Some(hex_str) => {
                let bytes = decode_hex(hex_str)?;
                let reg = HubRegistration::from_json_bytes(&bytes)?;
                self.validate_hub_registration(&reg)?;
                Some(reg)
            }
            None => None,
        };
        let next_table = match snapshot.files().get(CABLE_ROUTES_PATH) {
            Some(hex_str) => {
                let bytes = decode_hex(hex_str)?;
                let table = CableRouteTable::from_json_bytes(&bytes)?;
                self.validate_table_targets(&table)?;
                Some(table)
            }
            None => None,
        };

        let mut receipt = None;
        if let Some(reg) = next_reg
            && self.hub_registration.as_ref() != Some(&reg)
        {
            receipt = Some(self.register_hub(&MailTarget::Supervisor, reg)?);
        }
        if let Some(table) = next_table {
            self.routing_table = table;
        }
        Ok(receipt)
    }

    /// Deliver an out-of-band interrupt directly to the supervisor, independent of `stdin` routing.
    pub fn interrupt_supervisor(
        &mut self,
        reason: impl Into<String>,
        logical_time: u64,
        payload: Value,
    ) -> Result<u64> {
        let reason = reason.into();
        if !valid_nonblank(&reason, 128) {
            return Err("invalid supervisor interrupt reason".into());
        }
        profile_value(&payload, 0)?;
        if self.interrupts.len() >= MAX_INTERRUPTS {
            return Err("resource_exhausted: supervisor interrupt queue full".into());
        }
        let seq = self.next_interrupt_seq;
        let next = seq
            .checked_add(1)
            .ok_or("supervisor interrupt seq exhausted")?;
        self.interrupts.push_back(SupervisorInterrupt {
            seq,
            logical_time,
            reason,
            payload,
        });
        self.next_interrupt_seq = next;
        Ok(seq)
    }

    pub fn pending_supervisor_interrupts(&self) -> usize {
        self.interrupts.len()
    }

    pub fn drain_supervisor_interrupts(&mut self, max_items: usize) -> Vec<SupervisorInterrupt> {
        let count = max_items.min(self.interrupts.len());
        self.interrupts.drain(..count).collect()
    }

    /// Validate an external event on `stdin` and route it to the supervisor or a worker queue.
    pub fn enqueue_inbound(&mut self, event: Value) -> Result<RouteDisposition> {
        self.contract_profile.validate("event", &event)?;
        let kind = event["kind"].as_str().ok_or("event missing string kind")?;
        if kind.starts_with("runtime.") || kind == "action.outcome" || kind == "llm.reply" {
            return Err("reserved runtime/inbox event cannot enter external cable router".into());
        }
        if let Some(reg) = &self.hub_registration
            && !subscription_allows(&reg.subscribes, kind)?
        {
            return Err(format!(
                "permission_denied: event kind {kind:?} not subscribed in hub registration"
            ));
        }

        let payload_map = extract_profile_map(&event["payload"])?;
        let mut matched = None;
        for rule in &self.routing_table.rules {
            if let Some(bindings) = rule.pattern.destructure(kind, &payload_map) {
                matched = Some((rule.target.clone(), bindings));
                break;
            }
        }
        let Some((target, bindings)) = matched else {
            return Ok(RouteDisposition::Dropped);
        };

        let ordinal = match &target {
            MailTarget::Supervisor => self.supervisor_queue.enqueue(event)?,
            MailTarget::Worker(id) => self
                .worker_queues
                .get_mut(id)
                .ok_or_else(|| format!("unknown worker {id:?}"))?
                .enqueue(event)?,
        };
        Ok(RouteDisposition::Delivered {
            target,
            ordinal,
            bindings,
        })
    }

    pub fn queue_len(&self, target: &MailTarget) -> Result<usize> {
        match target {
            MailTarget::Supervisor => Ok(self.supervisor_queue.len()),
            MailTarget::Worker(id) => self
                .worker_queues
                .get(id)
                .map(Router::len)
                .ok_or_else(|| format!("unknown worker {id:?}")),
        }
    }

    pub fn batch_for(&self, target: &MailTarget, max_events: usize) -> Result<Vec<Value>> {
        match target {
            MailTarget::Supervisor => self.supervisor_queue.batch(max_events),
            MailTarget::Worker(id) => self
                .worker_queues
                .get(id)
                .ok_or_else(|| format!("unknown worker {id:?}"))?
                .batch(max_events),
        }
    }

    pub fn consume_for(&mut self, target: &MailTarget, count: usize) -> Result<()> {
        match target {
            MailTarget::Supervisor => self.supervisor_queue.consume(count),
            MailTarget::Worker(id) => self
                .worker_queues
                .get_mut(id)
                .ok_or_else(|| format!("unknown worker {id:?}"))?
                .consume(count),
        }
    }

    /// Merge a validated outbound action from the supervisor or a registered worker onto `stdout`.
    pub fn emit_outbound(&mut self, sender: &MailTarget, action: Value) -> Result<u64> {
        match sender {
            MailTarget::Supervisor => {}
            MailTarget::Worker(id) if self.worker_queues.contains_key(id) => {}
            MailTarget::Worker(id) => return Err(format!("unknown worker sender {id:?}")),
        }
        self.contract_profile.validate("action", &action)?;
        if action["coglet"].as_str() != Some(self.coglet_id.as_str()) {
            return Err("permission_denied: outbound action coglet mismatch".into());
        }
        if let Some(reg) = &self.hub_registration {
            let cap = action["capability"]
                .as_str()
                .ok_or("action missing capability")?;
            if !reg.needs.iter().any(|n| n == cap) && !reg.owns.iter().any(|o| o == cap) {
                return Err(format!(
                    "permission_denied: outbound capability {cap:?} not declared in hub registration"
                ));
            }
        }
        if self.outbox.len() >= MAX_OUTBOX {
            return Err("resource_exhausted: stdout outbox full".into());
        }
        let seq = self.next_outbox_seq;
        let next = seq.checked_add(1).ok_or("outbox seq exhausted")?;
        self.outbox.push_back(OutboundEnvelope {
            seq,
            sender: sender.clone(),
            action,
        });
        self.next_outbox_seq = next;
        Ok(seq)
    }

    pub fn outbox_len(&self) -> usize {
        self.outbox.len()
    }

    pub fn drain_stdout(&mut self, max_items: usize) -> Vec<OutboundEnvelope> {
        let count = max_items.min(self.outbox.len());
        self.outbox.drain(..count).collect()
    }
}

fn extract_profile_map(payload: &Value) -> Result<ProfileMap> {
    let CborValue::Map(entries) = profile_value(payload, 0)? else {
        return Err("event payload must be a map".into());
    };
    let mut map = BTreeMap::new();
    for (k, v) in entries {
        let CborValue::Text(key) = k else {
            return Err("event payload key is not text".into());
        };
        map.insert(key, v);
    }
    Ok(map)
}

fn subscription_allows(subscribes: &[String], kind: &str) -> Result<bool> {
    let empty = BTreeMap::new();
    for sub in subscribes {
        let pat = MailPattern::parse_path(sub)?;
        if pat.destructure(kind, &empty).is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}
