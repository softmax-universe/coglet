//! Local delivery of listed coglet messages (`spec/cogent-namespace.md`, C and E).
use super::*;
use crate::cogent_namespace::{Address, AddressError, CogentNamespace};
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
}

/// The listed names, and those this coglet's own grants cover.
#[derive(Clone)]
pub(super) struct Binding {
    pub(super) listed: Arc<BTreeSet<String>>,
    pub(super) granted: BTreeSet<String>,
}

/// The hosted coordinators by coglet ID.
pub type MessageServices = BTreeMap<String, Arc<Mutex<RuntimeService>>>;
/// The current time on the clock of the given coglet.
pub type MessageClock<'a> = dyn Fn(&mut RuntimeService) -> Result<u64> + 'a;

/// The message router of one runtime.
pub struct CogentMessages {
    names: CogentNamespace,
    listed: Arc<BTreeSet<String>>,
    store: Arc<dyn MessageStore>,
}

fn lock(service: &Mutex<RuntimeService>) -> Result<std::sync::MutexGuard<'_, RuntimeService>> {
    service
        .lock()
        .map_err(|_| "runtime service poisoned".to_owned())
}

impl RuntimeService {
    /// A listed message is the router's to end, never an adapter's.
    pub(super) fn is_message(&self, action: &Value) -> bool {
        Self::listed_in(self.messages.as_ref(), action)
    }
    pub(super) fn listed_in(binding: Option<&Binding>, action: &Value) -> bool {
        binding.is_some_and(|b| {
            action["capability"]
                .as_str()
                .is_some_and(|name| b.listed.contains(name))
        })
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
    pub fn new(names: CogentNamespace, store: Arc<dyn MessageStore>) -> Self {
        let listed = Arc::new(names.messages().clone());
        Self {
            names,
            listed,
            store,
        }
    }

    /// The admission catalog entry that makes every listed name known as both
    /// an action and an event. It is never part of an adapter catalog.
    pub fn catalog_entry(&self) -> Value {
        json!({"events": *self.listed, "reads": [], "actions": *self.listed, "exclusive": []})
    }

    /// Tell an opened coordinator the listed names and which its grants cover.
    pub fn bind(&self, service: &mut RuntimeService, grants: &Value) {
        let owned = grants["coglet"] == service.state.runtime.manifest["id"];
        let granted = grants["operations"]
            .as_array()
            .filter(|_| owned)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|name| self.listed.contains(*name))
            .map(str::to_owned)
            .collect();
        service.messages = Some(Binding {
            listed: self.listed.clone(),
            granted,
        });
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
            for (position, action) in pending {
                // An error leaves this message pending; the next pass retries.
                let _ = self.send(
                    (sender, service),
                    services,
                    clock,
                    (position, &action),
                    &mut stuck,
                );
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

    fn resolve(
        &self,
        service: &RuntimeService,
        sender: &str,
        action: &Value,
    ) -> Result<std::result::Result<String, &'static str>> {
        let args = &action["args"];
        let Some(to) = args["to"].as_str() else {
            // No route table exists yet, so a message without `to` has no receiver.
            return Ok(Err(if args.get("to").is_some() {
                "invalid_argument"
            } else {
                "not_found"
            }));
        };
        let receiver = match self.names.resolve(sender, to) {
            Ok(Address::Member(receiver)) => receiver,
            Ok(Address::Cogent) => return Ok(Err(AddressError::NotFound.code())),
            Ok(Address::ReplyCandidate(receiver)) => {
                let snapshot = service.dispatch_snapshot();
                let rows =
                    crate::boundary::inbox_shared(&snapshot.files, snapshot.contract_profile)?;
                let heard = rows.iter().any(|row| {
                    row["sender"] == receiver
                        && row["event"]["correlation_id"] == action["correlation_id"]
                        && row["event"]["kind"]
                            .as_str()
                            .is_some_and(|kind| self.listed.contains(kind))
                });
                if !heard {
                    return Ok(Err(AddressError::PermissionDenied.code()));
                }
                receiver
            }
            Err(error) => return Ok(Err(error.code())),
        };
        if receiver == sender {
            return Ok(Err(AddressError::PermissionDenied.code()));
        }
        Ok(Ok(receiver.to_owned()))
    }

    fn send(
        &self,
        (sender, service): (&str, &Mutex<RuntimeService>),
        services: &MessageServices,
        clock: &MessageClock<'_>,
        (position, action): (usize, &Value),
        stuck: &mut BTreeSet<String>,
    ) -> Result<()> {
        let id = action["id"].as_str().ok_or("missing action ID")?;
        let recorded = self.store.receiver(sender, id)?;
        let (now, emitted, scoped, resolved) = {
            let mut service = lock(service)?;
            let now = clock(&mut service)?;
            let resolved = match &recorded {
                Some(receiver) => Ok(receiver.clone()),
                None => self.resolve(&service, sender, action)?,
            };
            let emitted = service
                .state
                .runtime
                .records
                .heads()
                .find(|record| {
                    record["actions"]
                        .as_array()
                        .is_some_and(|all| all.iter().any(|a| a["id"] == id))
                })
                .and_then(|record| record["logical_time"].as_u64())
                .unwrap_or_default();
            (now, emitted, service.task_scope.is_some(), resolved)
        };
        let target = resolved
            .as_ref()
            .ok()
            .and_then(|receiver| services.get(receiver));
        // A recorded message may already have arrived. Never report a failure
        // without having read the receiver's inbox.
        if let Some(receiver) = &recorded {
            let Some(target) = target else {
                stuck.insert(receiver.clone());
                return Ok(());
            };
            let arrived = lock(target)?.has_message(sender, id);
            if arrived.inspect_err(|_| _ = stuck.insert(receiver.clone()))? {
                return self.succeed(service, action, now);
            }
        }
        let refuse = |code| lock(service)?.reject_action(action, now, code);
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
            return Ok(());
        }
        // Record nothing for a receiver that is not open: it can still expire.
        let Some(target) = services.get(&receiver) else {
            return Ok(());
        };
        if recorded.is_none() {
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
                    .messages
                    .as_ref()
                    .zip(kind.as_str())
                    .is_some_and(|(b, name)| b.granted.contains(name));
                if !subscribed || !granted {
                    drop(target);
                    refuse("permission_denied")?;
                    stuck.remove(&receiver);
                    return Ok(());
                }
                self.append(&mut target, clock, (sender, position, emitted), action)?;
            }
        }
        self.succeed(service, action, now)?;
        stuck.remove(&receiver);
        Ok(())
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

    fn succeed(&self, service: &Mutex<RuntimeService>, action: &Value, now: u64) -> Result<()> {
        let mut service = lock(service)?;
        let now = now.max(service.state.runtime.time);
        let mut next = service.state.clone();
        let terminal = json!({"source":action["coglet"],"kind":"action.outcome",
            "seq":service.dispatch_snapshot().next_source_seq,"logical_time":now,
            "correlation_id":action["correlation_id"],"payload":{"id":action["id"],
            "correlation_id":action["correlation_id"],"status":"succeeded","result":{}}});
        RuntimeService::stage_terminal(&mut next, terminal, now)?;
        service.commit_dispatch(next)
    }
}
