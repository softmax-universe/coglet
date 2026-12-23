//! Local delivery of listed coglet messages and the owners' route tables
//! (`spec/cogent-namespace.md`, C to E).
use super::*;
use crate::cogent_namespace::{Address, AddressError, CogentNamespace};
use coglet_types::ProfileMap;
use coglet_types::mail_routing::{ErlangMailTable, HUB_ROUTING_CAPABILITY, RouteTarget};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

/// The router's durable record. `coglet-hub` implements it over a local Store.
pub trait MessageStore: Send + Sync {
    /// The local router's own `hub:` ID, the journal actor of every append.
    fn actor(&self) -> &str;
    /// The receiver recorded for this action, if any.
    fn receiver(&self, sender: &str, action: &str) -> Result<Option<String>>;
    /// Commit the audit row. It holds no payload.
    fn record(&self, sender: &str, action: &str, to: &str, receiver: &str) -> Result<()>;
    /// The canonical source of the table stored for `owner`, if any.
    fn table(&self, owner: &str) -> Result<Option<String>>;
    /// Every stored table as `(owner, source)`.
    fn tables(&self) -> Result<Vec<(String, String)>>;
    /// Commit the table of `owner` and its audit row. With the `action` that
    /// changed it, the same commit records `owner` as that action's receiver.
    fn set_table(&self, owner: &str, source: &str, action: Option<&str>) -> Result<()>;
}

/// The hosted coordinators by coglet ID.
pub type MessageServices = BTreeMap<String, Arc<Mutex<RuntimeService>>>;
/// The current time on the clock of the given coglet.
pub type MessageClock<'a> = dyn Fn(&mut RuntimeService) -> Result<u64> + 'a;

/// One pending action, as read from its sender.
struct Message {
    position: usize,
    emitted: u64,
    now: u64,
    scoped: bool,
    /// The audit row already names the receiver.
    recorded: bool,
    resolved: std::result::Result<String, &'static str>,
    /// The message passes through the sender's own route table.
    own_table: bool,
    action: Value,
}

/// The message router of one runtime.
pub struct CogentMessages {
    names: CogentNamespace,
    store: Arc<dyn MessageStore>,
}

fn lock(service: &Mutex<RuntimeService>) -> Result<std::sync::MutexGuard<'_, RuntimeService>> {
    service
        .lock()
        .map_err(|_| "runtime service poisoned".to_owned())
}

impl RuntimeService {
    /// A listed message is the router's to end, never an adapter's, also on a
    /// host that runs no router: an adapter could only get stuck on it.
    pub(super) fn is_message(&self, action: &Value) -> bool {
        Self::listed_in(&self.state.message_names, action)
    }
    pub(super) fn listed_in(names: &BTreeSet<String>, action: &Value) -> bool {
        action["capability"]
            .as_str()
            .is_some_and(|name| names.contains(name))
    }

    /// A host without a router gives `hub.routing` back: unlike a listed name,
    /// it also has a way out that needs no namespace file.
    pub fn release_routes(&mut self) -> Result<()> {
        if !self.state.message_names.contains(HUB_ROUTING_CAPABILITY) {
            return Ok(());
        }
        let mut next = self.state.clone();
        next.message_names.remove(HUB_ROUTING_CAPABILITY);
        self.commit_dispatch(next)
    }

    /// A refused change of routes tells its owner where the table stands.
    fn reject_conflict(&mut self, action: &Value, now: u64, details: Value) -> Result<()> {
        let now = now.max(self.state.runtime.time);
        let mut next = self.state.clone();
        let payload = json!({"id":action["id"],"correlation_id":action["correlation_id"],
            "accepted":false,"error":{"code":"conflict","message":"Route revision conflict",
            "retryable":false,"details":details}});
        let event = json!({"source":action["coglet"],"kind":"runtime.action_rejected",
            "seq":next.runtime.next_source_seq,"logical_time":now,"payload":payload,
            "correlation_id":action["correlation_id"]});
        Self::stage_terminal(&mut next, event, now)?;
        self.commit_dispatch(next)
    }

    /// A healthy coordinator's inbox holds the row with this ID.
    fn has_message(&self, sender: &str, action: &str) -> Result<bool> {
        if !self.store.is_healthy() {
            return Err("runtime requires WAL recovery".into());
        }
        let snapshot = self.dispatch_snapshot();
        let identity = local_slow_route::inbox_identity(
            "hub.inbox",
            &snapshot.manifest["id"],
            &json!([sender, action]),
        )?;
        Ok(
            crate::boundary::inbox_shared(&snapshot.files, snapshot.contract_profile)?
                .iter()
                .any(|row| row["id"] == identity),
        )
    }
}

impl CogentMessages {
    /// Stored clauses that a changed file no longer allows become `self`.
    pub fn new(names: CogentNamespace, store: Arc<dyn MessageStore>) -> Result<Self> {
        for (owner, source) in store.tables()? {
            if let Some(table) = names.scrub(&owner, &ErlangMailTable::parse(&source)?)? {
                store.set_table(&owner, &table.to_canonical_erlang(), None)?;
            }
        }
        Ok(Self { names, store })
    }

    /// The admission catalog entry that makes every listed name known as both
    /// an action and an event, and `hub.routing` known to an owner. It is never
    /// part of an adapter catalog.
    pub fn catalog_entry(&self, coglet: &str) -> Value {
        let listed = self.names.messages();
        let mut actions = listed.clone();
        if self.names.is_owner(coglet) {
            actions.insert(HUB_ROUTING_CAPABILITY.to_owned());
        }
        json!({"events": listed, "reads": [], "actions": actions, "exclusive": []})
    }

    /// Tell an opened coordinator which actions are the router's and which of
    /// them its grants cover.
    pub fn bind(&self, service: &mut RuntimeService, grants: &Value) -> Result<()> {
        let id = &service.state.runtime.manifest["id"];
        let owned = grants["coglet"] == *id;
        let mut listed = self.names.messages().clone();
        // An owner's `hub.routing` changes its local table.
        if id.as_str().is_some_and(|id| self.names.is_owner(id)) {
            listed.insert(HUB_ROUTING_CAPABILITY.to_owned());
        }
        let granted = grants["operations"]
            .as_array()
            .filter(|_| owned)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|name| listed.contains(*name))
            .map(str::to_owned)
            .collect();
        service.message_grants = Some(granted);
        if service.state.message_names != listed {
            let mut next = service.state.clone();
            next.message_names = listed;
            service.commit_dispatch(next)?;
        }
        Ok(())
    }

    /// One pass over every hosted coglet's pending messages, in emit order.
    /// Whatever cannot finish now stays pending for a later pass.
    pub fn deliver(&self, services: &MessageServices, clock: &MessageClock<'_>) {
        for (sender, service) in services {
            let Ok(pending) = self.pending(service) else {
                continue;
            };
            // Receivers with an unfinished earlier message from this sender.
            let mut stuck = BTreeSet::new();
            // A message still has to pass through the sender's own table.
            let mut unrouted = false;
            for (position, action) in pending {
                if action["capability"] == HUB_ROUTING_CAPABILITY {
                    // A change of routes keeps its place in emit order: what
                    // was emitted after it waits for it.
                    if unrouted || self.change_routes(sender, service, clock, &action).is_err() {
                        break;
                    }
                    continue;
                }
                // These reads concern the whole sender: stop at a failure, so
                // that no later message overtakes this one.
                let Ok(message) = self.prepare(sender, service, clock, position, action) else {
                    break;
                };
                let own_table = message.own_table;
                let id = message.action["id"].as_str().unwrap_or_default().to_owned();
                // An error leaves this message pending; the next pass retries.
                let ended = self.send((sender, service), services, clock, message, &mut stuck);
                unrouted |= own_table
                    && ended != Ok(true)
                    && !matches!(self.store.receiver(sender, &id), Ok(Some(_)));
            }
        }
    }

    fn pending(&self, service: &Mutex<RuntimeService>) -> Result<Vec<(usize, Value)>> {
        let service = lock(service)?;
        if !service.managed_running() {
            return Ok(Vec::new());
        }
        let snapshot = service.dispatch_snapshot();
        Ok(service
            .state
            .dispatch_order
            .iter()
            .enumerate()
            .filter_map(|(position, id)| {
                let action = snapshot.pending_actions.get(id)?;
                service
                    .is_message(action)
                    .then(|| (position, action.clone()))
            })
            .collect())
    }

    /// The stored table of `owner`, or the one that keeps everything.
    fn table(&self, owner: &str) -> Result<ErlangMailTable> {
        match self.store.table(owner)? {
            Some(source) => ErlangMailTable::parse(&source),
            None => Ok(ErlangMailTable::default_self()),
        }
    }

    /// The one pass of a message for `member` through its table: to a child, or
    /// to `member` itself.
    fn descend(&self, member: &str, kind: &str, payload: &ProfileMap) -> Result<String> {
        if self.names.is_owner(member)
            && let Some((RouteTarget::Worker(name), _)) = self.table(member)?.route(kind, payload)
            && let Some(child) = self.names.worker(Some(member), name)
        {
            return Ok(child.to_owned());
        }
        Ok(member.to_owned())
    }

    /// The receiver of a message, and whether it passed the sender's own table.
    fn resolve(
        &self,
        service: &RuntimeService,
        sender: &str,
        action: &Value,
    ) -> Result<(std::result::Result<String, &'static str>, bool)> {
        let refused = |code| Ok((Err(code), false));
        let kind = action["capability"].as_str().unwrap_or_default();
        let mut args = action["args"].clone();
        let to = args.as_object_mut().and_then(|args| args.remove("to"));
        let Ok(payload) = serde_json::from_value::<ProfileMap>(args) else {
            return refused("invalid_argument");
        };
        // The member the message is for. `None` is the cogent itself.
        let member = match &to {
            // A child's message goes to its owner.
            None if self.names.is_listed(sender) => self.names.owner_of(sender),
            None => return refused(AddressError::NotFound.code()),
            Some(Value::String(to)) => match self.names.resolve(sender, to) {
                Ok(Address::Member(member)) => Some(member),
                Ok(Address::Cogent) => None,
                // Replies skip route tables.
                Ok(Address::ReplyCandidate(receiver)) => {
                    if !self.heard(service, receiver, action)? {
                        return refused(AddressError::PermissionDenied.code());
                    }
                    return Ok((Ok(receiver.to_owned()), false));
                }
                Err(error) => return refused(error.code()),
            },
            Some(_) => return refused("invalid_argument"),
        };
        // The cogent's table only names members.
        let routed = || {
            let (target, _) = self.names.routes()?.route(kind, &payload)?;
            match target {
                RouteTarget::Worker(name) => self.names.worker(None, name),
                RouteTarget::SelfSupervisor => None,
            }
        };
        let Some(member) = member.or_else(routed) else {
            return refused(AddressError::NotFound.code());
        };
        let receiver = self.descend(member, kind, &payload)?;
        let resolved = match receiver == sender {
            true => Err(AddressError::PermissionDenied.code()),
            false => Ok(receiver),
        };
        Ok((resolved, member == sender))
    }

    /// `from` sent this coglet a message with the action's `correlation_id`.
    fn heard(&self, service: &RuntimeService, from: &str, action: &Value) -> Result<bool> {
        let snapshot = service.dispatch_snapshot();
        let rows = crate::boundary::inbox_shared(&snapshot.files, snapshot.contract_profile)?;
        Ok(rows.iter().any(|row| {
            row["sender"] == from
                && row["event"]["correlation_id"] == action["correlation_id"]
                && row["event"]["kind"]
                    .as_str()
                    .is_some_and(|kind| self.names.messages().contains(kind))
        }))
    }

    /// Apply an owner's `hub.routing` to its own table. An error leaves the
    /// action pending.
    fn change_routes(
        &self,
        owner: &str,
        service: &Mutex<RuntimeService>,
        clock: &MessageClock<'_>,
        action: &Value,
    ) -> Result<()> {
        let id = action["id"].as_str().ok_or("missing action ID")?;
        // A recorded change is already stored and only needs its outcome.
        let recorded = self.store.receiver(owner, id)?.is_some();
        let current = self.table(owner)?;
        let mut revision = crate::digest(&current.canonical_bytes());
        let mut guard = lock(service)?;
        let now = clock(&mut guard)?;
        if !recorded {
            if guard.task_scope.is_some() {
                return guard.reject_action(action, now, "permission_denied");
            }
            if action["deadline"].as_u64().is_none_or(|d| now >= d) {
                return guard.reject_action(action, now, "deadline_exceeded");
            }
            let Ok(update) = serde_json::from_value::<ProfileMap>(action["args"].clone())
                .map_err(|e| e.to_string())
                .and_then(|args| ErlangMailTable::update_from_action_args(&args))
            else {
                return guard.reject_action(action, now, "invalid_argument");
            };
            if update.base_revision != revision {
                let details = json!({"revision":revision,"source":current.to_canonical_erlang()});
                return guard.reject_conflict(action, now, details);
            }
            let Ok(next) = current.apply_update(&update, &revision) else {
                return guard.reject_action(action, now, "invalid_argument");
            };
            let refused = next
                .clauses()
                .iter()
                .find_map(|clause| self.names.check_clause(Some(owner), clause).err());
            if let Some(code) = refused {
                return guard.reject_action(action, now, code);
            }
            self.store
                .set_table(owner, &next.to_canonical_erlang(), Some(id))?;
            revision = crate::digest(&next.canonical_bytes());
        }
        drop(guard);
        self.succeed(service, action, now, json!({"revision":revision}))
    }

    fn prepare(
        &self,
        sender: &str,
        service: &Mutex<RuntimeService>,
        clock: &MessageClock<'_>,
        position: usize,
        action: Value,
    ) -> Result<Message> {
        let id = action["id"].as_str().ok_or("missing action ID")?;
        let recorded = self.store.receiver(sender, id)?;
        let mut service = lock(service)?;
        let now = clock(&mut service)?;
        let (resolved, own_table) = match &recorded {
            Some(receiver) => (Ok(receiver.clone()), false),
            None => self.resolve(&service, sender, &action)?,
        };
        // The WAL keeps the record of every trace segment.
        let emitted = service
            .store
            .record_heads()
            .iter()
            .rfind(|record| {
                record["actions"]
                    .as_array()
                    .is_some_and(|all| all.iter().any(|a| a["id"] == id))
            })
            .and_then(|record| record["logical_time"].as_u64())
            .unwrap_or_default();
        Ok(Message {
            position,
            emitted,
            now,
            scoped: service.task_scope.is_some(),
            recorded: recorded.is_some(),
            resolved,
            own_table,
            action,
        })
    }

    fn send(
        &self,
        (sender, service): (&str, &Mutex<RuntimeService>),
        services: &MessageServices,
        clock: &MessageClock<'_>,
        message: Message,
        stuck: &mut BTreeSet<String>,
    ) -> Result<bool> {
        let Message {
            position,
            emitted,
            now,
            scoped,
            recorded,
            resolved,
            ref action,
            ..
        } = message;
        let id = action["id"].as_str().ok_or("missing action ID")?;
        let target = resolved
            .as_ref()
            .ok()
            .and_then(|receiver| services.get(receiver));
        // A recorded message may already have arrived. Never report a failure
        // without having read the receiver's inbox.
        if recorded && let Ok(receiver) = &resolved {
            let Some(target) = target else {
                stuck.insert(receiver.clone());
                return Ok(false);
            };
            let arrived = lock(target)?.has_message(sender, id);
            if arrived.inspect_err(|_| _ = stuck.insert(receiver.clone()))? {
                self.succeed(service, action, now, json!({}))?;
                return Ok(true);
            }
        }
        let refuse = |code| {
            lock(service)?.reject_action(action, now, code)?;
            Ok(true)
        };
        if scoped {
            return refuse("permission_denied");
        }
        let receiver = match resolved {
            Ok(receiver) => receiver,
            Err(code) => return refuse(code),
        };
        // A reply also needs both ends to still be in the file.
        if let Some(to) = action["args"]["to"].as_str()
            && to.starts_with("coglet:")
            && self.names.resolve(sender, to) != Ok(Address::ReplyCandidate(&receiver))
        {
            return refuse("permission_denied");
        }
        if action["deadline"].as_u64().is_none_or(|d| now >= d) {
            return refuse("deadline_exceeded");
        }
        if !stuck.insert(receiver.clone()) {
            return Ok(false);
        }
        // Record nothing for a receiver that is not open: it can still expire.
        let Some(target) = services.get(&receiver) else {
            return Ok(false);
        };
        if !recorded {
            let to = action["args"]["to"].as_str().unwrap_or_default();
            self.store.record(sender, id, to, &receiver)?;
        }
        {
            let mut target = lock(target)?;
            if !target.has_message(sender, id)? {
                target.require_deliverable_inner()?;
                let kind = &action["capability"];
                let subscribed = target.state.runtime.manifest["subscriptions"]
                    .as_array()
                    .is_some_and(|all| all.contains(kind));
                let granted = target
                    .message_grants
                    .as_ref()
                    .zip(kind.as_str())
                    .is_some_and(|(granted, name)| granted.contains(name));
                if !subscribed || !granted {
                    drop(target);
                    refuse("permission_denied")?;
                    stuck.remove(&receiver);
                    return Ok(true);
                }
                self.append(&mut target, clock, (sender, position, emitted), action)?;
            }
        }
        self.succeed(service, action, now, json!({}))?;
        stuck.remove(&receiver);
        Ok(true)
    }

    fn append(
        &self,
        target: &mut RuntimeService,
        clock: &MessageClock<'_>,
        (sender, position, emitted): (&str, usize, u64),
        action: &Value,
    ) -> Result<()> {
        let mut payload = action["args"].clone();
        payload
            .as_object_mut()
            .ok_or("message args must be a map")?
            .remove("to");
        let event = json!({"source":sender,"kind":action["capability"],"seq":position,
            "logical_time":emitted,"correlation_id":action["correlation_id"],"payload":payload});
        let now = clock(target)?;
        let mut next = target.state.clone();
        RuntimeService::stage_inbox(
            &mut next,
            event,
            now,
            "hub.inbox",
            self.store.actor(),
            &json!([sender, action["id"]]),
        )?;
        target.commit_dispatch(next)
    }

    fn succeed(
        &self,
        service: &Mutex<RuntimeService>,
        action: &Value,
        now: u64,
        result: Value,
    ) -> Result<()> {
        let mut service = lock(service)?;
        let now = now.max(service.state.runtime.time);
        let mut next = service.state.clone();
        let terminal = json!({"source":action["coglet"],"kind":"action.outcome",
            "seq":service.dispatch_snapshot().next_source_seq,"logical_time":now,
            "correlation_id":action["correlation_id"],"payload":{"id":action["id"],
            "correlation_id":action["correlation_id"],"status":"succeeded","result":result}});
        RuntimeService::stage_terminal(&mut next, terminal, now)?;
        service.commit_dispatch(next)
    }
}
