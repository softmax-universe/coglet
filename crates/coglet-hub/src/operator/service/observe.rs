//! ADR-0047 `local-2` service: protected observation policy, bounded worker
//! slots, finite worker with deadline/credit rechecks, and disclosure gates.
//! Store primitives do not authorize; every decision goes through `Kernel`.
use super::{ObservationObservers, Service, common_error};
use crate::operator::{PeerIdentity, Request, server::Reply};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

/// One exact device/target observation grant. `read_paths` are exact paths
/// (including separately listed `@step/N`); `tail` is independent of reads.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationMapping {
    pub device: String,
    pub target: String,
    pub read_paths: Vec<String>,
    pub tail: bool,
    pub max_expires_unix_s: u64,
}
/// Trusted startup configuration, never populated from socket input. The
/// downstream actor is explicit and non-ticket; it is never derived from UID.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationPolicy {
    pub uid: u32,
    pub actor: String,
    /// Aggregate private-result quota in bytes (permanent receipts excluded).
    pub quota_bytes: u64,
    /// At most 16 concurrent local-2 workers (operators may lower it).
    pub max_workers: usize,
    pub mappings: Vec<ObservationMapping>,
}
impl ObservationPolicy {
    pub fn validate(&self, service_uid: u32) -> Result<()> {
        if self.uid != service_uid
            || !crate::operator::valid("source-id", &json!(self.actor))
            || !crate::operator::valid_current("hub-context", &json!({"actor":self.actor}))
            || self.quota_bytes < crate::operator::private::RESULT_BOUND
            || self.quota_bytes > 256 * 1024 * 1024
            || !(1..=16).contains(&self.max_workers)
            || self.mappings.is_empty()
            || self.mappings.len() > 64
        {
            return Err(Error::Invalid);
        }
        let mut seen = BTreeSet::new();
        for m in &self.mappings {
            if m.device.parse::<iroh::EndpointId>().is_err()
                || !crate::operator::valid_current("hub-target", &json!(m.target))
                || m.read_paths.len() > 16
                || (m.read_paths.is_empty() && !m.tail)
                || m.read_paths
                    .iter()
                    .any(|p| !crate::operator::valid_current("hub-path", &json!(p)))
                || !seen.insert((m.device.clone(), m.target.clone()))
            {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }
    pub(crate) fn mapping(&self, device: &str, target: &str) -> Option<&ObservationMapping> {
        self.mappings
            .iter()
            .find(|m| m.device == device && m.target == target)
    }
    /// Pin only this exact authority mapping, not unrelated mappings or worker
    /// limits. An unrelated policy edit must not retire a retained observation.
    pub fn mapping_digest(&self, mapping: &ObservationMapping) -> String {
        hex::encode(Sha256::digest(
            serde_json::to_vec(&json!({"uid":self.uid,"actor":self.actor,"mapping":mapping}))
                .expect("serializable observation mapping"),
        ))
    }
}

/// Worker slots: one read and one tail per downstream peer, plus a total cap.
#[derive(Default)]
pub(super) struct Slots {
    total: usize,
    held: BTreeSet<(String, bool)>,
}
struct Slot {
    slots: Arc<Mutex<Slots>>,
    key: (String, bool),
}
impl Drop for Slot {
    fn drop(&mut self) {
        if let Ok(mut s) = self.slots.lock()
            && s.held.remove(&self.key)
        {
            s.total -= 1;
        }
    }
}
fn reserve(slots: &Arc<Mutex<Slots>>, max: usize, device: &str, tail: bool) -> Result<Slot> {
    let mut s = slots.lock().map_err(|_| Error::Denied)?;
    let key = (device.to_owned(), tail);
    if s.total >= max || s.held.contains(&key) {
        return Err(Error::Full);
    }
    s.held.insert(key.clone());
    s.total += 1;
    Ok(Slot {
        slots: slots.clone(),
        key,
    })
}

fn err(code: &str, retryable: bool) -> Value {
    json!({"code":code,"message":code,"retryable":retryable,"details":{}})
}
fn rejected(request: &Request, error: &Error) -> Reply {
    Reply::Rejected(
        json!({"version":"local-2","operation_id":request.value()["operation_id"],
        "op":request.value()["op"],"receipt":null,"result":null,"error":common_error(error)}),
    )
}
impl Service {
    /// This future is deliberately lazy: no private bytes are retrieved until
    /// this individual socket has finished waiting and is about to reply.
    fn observation_reply(
        &self,
        peer: PeerIdentity,
        request: Request,
        policy: Arc<ObservationPolicy>,
        ready: tokio::sync::watch::Receiver<bool>,
    ) -> Reply {
        let kernel = self.kernel.clone();
        Reply::Observation {
            ready,
            disclose: Box::pin(async move {
                Ok(
                    match kernel.observe_disclose(peer, request.clone(), policy).await {
                        Ok(response) => response,
                        Err(e) => {
                            json!({"version":"local-2","operation_id":request.value()["operation_id"],
                        "op":request.value()["op"],"receipt":null,"result":null,"error":common_error(&e)})
                        }
                    },
                )
            }),
        }
    }
    /// Enable local-2 observations. Without this, attach is denied.
    pub fn with_observation(mut self, service_uid: u32, policy: ObservationPolicy) -> Result<Self> {
        policy.validate(service_uid)?;
        self.observation = Some(Arc::new(policy));
        Ok(self)
    }
    /// Install the policy's exact local scopes after registrations exist.
    pub async fn provision_observation(&self) -> Result<()> {
        match &self.observation {
            Some(p) => self.kernel.provision_observation(p.clone()).await,
            None => Err(Error::Denied),
        }
    }
    pub(super) async fn recover_observations(&self) {
        if let Some(p) = &self.observation {
            let _ = self.kernel.observe_recover(p.uid).await;
        }
    }
    pub(super) async fn admit_observation(
        &self,
        peer: PeerIdentity,
        request: Request,
    ) -> io::Result<Reply> {
        let Some(policy) = self.observation.clone().filter(|p| p.uid == peer.uid) else {
            return Ok(rejected(&request, &Error::Denied));
        };
        // Serialize permanent admission and live-worker publication. An exact
        // concurrent retry must not race the per-peer slot check.
        let _admission_guard = self.observation_admission.lock().await;
        if let Err(e) = self.kernel.observe_recover(policy.uid).await {
            return Ok(rejected(&request, &e));
        }
        let id = request.value()["operation_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        match self.kernel.observe_known(peer, request.clone()).await {
            Err(e) => return Ok(rejected(&request, &e)),
            Ok(Some(_)) => {
                // Exact retry: freshly reauthorized, original observation only.
                return match self
                    .kernel
                    .observe_disclose(peer, request.clone(), policy.clone())
                    .await
                {
                    Ok(response) => {
                        if response["receipt"]["state"] == "queued" {
                            if let Some(receiver) = self
                                .observation_observers
                                .lock()
                                .ok()
                                .and_then(|o| o.get(&id).map(|s| s.subscribe()))
                            {
                                return Ok(self.observation_reply(peer, request, policy, receiver));
                            }
                            // No live worker owns this same-epoch original (panic
                            // or post-read storage failure). Never dispatch again.
                            let _ = self
                                .kernel
                                .observe_fail(peer, request.clone(), err("unavailable", true))
                                .await;
                            return match self
                                .kernel
                                .observe_disclose(peer, request.clone(), policy.clone())
                                .await
                            {
                                Ok(_) => Ok(self.observation_reply(
                                    peer,
                                    request,
                                    policy,
                                    tokio::sync::watch::channel(true).1,
                                )),
                                Err(e) => Ok(rejected(&request, &e)),
                            };
                        }
                        Ok(self.observation_reply(
                            peer,
                            request,
                            policy,
                            tokio::sync::watch::channel(true).1,
                        ))
                    }
                    Err(e) => Ok(rejected(&request, &e)),
                };
            }
            Ok(None) => {}
        }
        if let Err(e) = self
            .kernel
            .observe_preflight(request.clone(), policy.clone())
            .await
        {
            return Ok(rejected(&request, &e));
        }
        let device = request.value()["params"]["device"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let tail = request.value()["op"] == "manage.tail_log";
        // Reserve BEFORE the permanent ID: saturation consumes nothing.
        let slot = match reserve(&self.slots, policy.max_workers, &device, tail) {
            Ok(s) => s,
            Err(e) => return Ok(rejected(&request, &e)),
        };
        let response = match self
            .kernel
            .observe_admit(peer, request.clone(), policy.clone())
            .await
        {
            Ok(r) => r,
            Err(e) => return Ok(rejected(&request, &e)),
        };
        let receiver = {
            let mut observers = self
                .observation_observers
                .lock()
                .map_err(|_| io::Error::other("observer lock"))?;
            if let Some(sender) = observers.get(&id) {
                return Ok(self.observation_reply(peer, request, policy, sender.subscribe()));
            }
            if response["receipt"]["state"] != "queued" {
                return Ok(self.observation_reply(
                    peer,
                    request,
                    policy,
                    tokio::sync::watch::channel(true).1,
                ));
            }
            let (sender, receiver) = tokio::sync::watch::channel(false);
            observers.insert(id, sender);
            receiver
        };
        let ctx = Ctx {
            kernel: self.kernel.clone(),
            sessions: self.sessions.clone(),
            observation_observers: self.observation_observers.clone(),
            policy: policy.clone(),
        };
        let observer = WorkerObserver {
            observation_observers: self.observation_observers.clone(),
            id: request.value()["operation_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        };
        let reply = self.observation_reply(peer, request.clone(), policy, receiver);
        tokio::spawn(async move {
            let _observer = observer;
            ctx.work(peer, request, slot).await;
        });
        Ok(reply)
    }
}

struct WorkerObserver {
    observation_observers: Arc<Mutex<ObservationObservers>>,
    id: String,
}
impl Drop for WorkerObserver {
    fn drop(&mut self) {
        if let Ok(mut observers) = self.observation_observers.lock() {
            observers.remove(&self.id);
        }
    }
}
struct Ctx {
    kernel: crate::Kernel,
    sessions: Arc<Mutex<BTreeMap<String, (u64, coglet_proto::transport::Session)>>>,
    observation_observers: Arc<Mutex<ObservationObservers>>,
    policy: Arc<ObservationPolicy>,
}
impl Ctx {
    /// Finite admitted worker. Dropping the downstream future cancels/drains its
    /// stream; the slot is released on every exit. Never retries or resamples.
    async fn work(self, peer: PeerIdentity, request: Request, _slot: Slot) {
        let id = request.value()["operation_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let response = match self.sample(peer, &request).await {
            Ok(result) => match self
                .kernel
                .observe_commit(peer, request.clone(), self.policy.clone(), result)
                .await
            {
                // Private bytes stay in protected storage. Notify readiness;
                // each waiter separately authorizes its eventual disclosure.
                Ok(Ok(_)) => Some(()),
                Ok(Err(e)) => self.fail(peer, &request, outcome(&e)).await,
                Err(Error::Invalid) => self.fail(peer, &request, err("unavailable", false)).await,
                Err(Error::Denied) => {
                    self.fail(peer, &request, err("permission_denied", false))
                        .await
                }
                // Storage fault after reading: stay queued and fail closed until
                // the original failure can be durably recorded (recover/retry).
                Err(_) => None,
            },
            Err(error) => self.fail(peer, &request, error).await,
        };
        if let Ok(mut observers) = self.observation_observers.lock() {
            if response.is_some()
                && let Some(sender) = observers.get(&id)
            {
                sender.send_replace(true);
            }
            observers.remove(&id);
        }
    }
    async fn fail(&self, peer: PeerIdentity, request: &Request, error: Value) -> Option<()> {
        match self.kernel.observe_fail(peer, request.clone(), error).await {
            Ok(_) => Some(()),
            Err(Error::Invalid) => self
                .kernel
                .observe_fail(peer, request.clone(), err("unavailable", true))
                .await
                .ok()
                .map(|_| ()),
            Err(_) => None,
        }
    }
    async fn remaining(
        &self,
        peer: PeerIdentity,
        request: &Request,
    ) -> std::result::Result<u64, Value> {
        match self
            .kernel
            .observe_remaining(peer, request.clone(), self.policy.clone())
            .await
        {
            Ok(Ok(0)) => Err(err("deadline_exceeded", false)),
            Ok(Ok(n)) => Ok(n),
            Ok(Err(e)) => Err(outcome(&e)),
            Err(_) => Err(err("unavailable", true)),
        }
    }
    async fn sample(
        &self,
        peer: PeerIdentity,
        request: &Request,
    ) -> std::result::Result<Value, Value> {
        let v = request.value();
        let (device, target) = (
            v["params"]["device"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            v["params"]["target"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        );
        let admission = self
            .kernel
            .observe_known(peer, request.clone())
            .await
            .ok()
            .flatten()
            .ok_or_else(|| err("unavailable", true))?;
        // Subscribe BEFORE the fresh dispatch authorization to close the missed
        // notification interval. Credit also has its own fresh callback below.
        let mut changed = self.kernel.changes();
        let remaining = self.remaining(peer, request).await?;
        // A tail legitimately runs to its downstream deadline. Reserve margin so
        // terminal success + atomic commit beat the LOCAL deadline (local wins).
        let margin = (remaining / 4).clamp(1, 1000);
        let tail_ms = remaining
            .checked_sub(margin)
            .filter(|n| *n >= 1)
            .ok_or_else(|| err("deadline_exceeded", false))?;
        // A read is bounded by the LOCAL deadline (which fires first); its
        // downstream timeout is only slightly looser so expiry is classified here.
        let downstream_ms = if v["op"] == "manage.tail_log" {
            tail_ms
        } else {
            (remaining + 100).min(300_000)
        };
        let session = self
            .sessions
            .lock()
            .ok()
            .and_then(|s| s.get(&device).map(|(_, session)| session.clone()))
            .ok_or_else(|| err("unavailable", true))?;
        let tail = v["op"] == "manage.tail_log";
        let envelope = json!({"correlation_id":admission.child_id,
            "method":v["op"],"target":target,"timeout_ms":downstream_ms,
            "context":{"actor":admission.basis.actor},
            "params":if tail {v["params"]["tail"].clone()} else {v["params"]["read"].clone()}});
        let exchange = async {
            if tail {
                let credit_error = std::sync::Mutex::new(None);
                let result = session
                    .tail_log_authorized(envelope, || async {
                        match self.remaining(peer, request).await {
                            Ok(_) => Ok(()),
                            Err(e) => {
                                *credit_error.lock().expect("credit error") = Some(e);
                                Err(coglet_proto::transport::TransportError(
                                    "observation credit denied".into(),
                                ))
                            }
                        }
                    })
                    .await;
                if let Some(e) = credit_error.lock().expect("credit error").take() {
                    return Err(e);
                }
                match result {
                    Ok(t) => {
                        let mut bytes = Vec::new();
                        for chunk in &t.chunks {
                            bytes.extend_from_slice(chunk);
                        }
                        if t.terminal["type"] == "reply" {
                            Ok(json!({"hex":hex::encode(bytes),
                                "next_offset":t.terminal["result"]["next_offset"]}))
                        } else {
                            Err(downstream(&t.terminal))
                        }
                    }
                    Err(_) => Err(err("unavailable", true)),
                }
            } else {
                match session.request(envelope).await {
                    Ok(r) if r["type"] == "reply" => Ok(r["result"].clone()),
                    Ok(r) => Err(downstream(&r)),
                    Err(_) => Err(err("unavailable", true)),
                }
            }
        };
        tokio::pin!(exchange);
        let deadline = tokio::time::sleep(Duration::from_millis(remaining));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                result = &mut exchange => return result,
                _ = &mut deadline => return Err(err("deadline_exceeded", false)),
                // Any authority/revocation change rechecks BEFORE more credit or
                // chunks are accepted; denial drops (cancels) the stream.
                changed = changed.changed() => {
                    if changed.is_err() {
                        return Err(err("unavailable", true));
                    }
                    self.remaining(peer, request).await?;
                }
            }
        }
    }
}
fn outcome(e: &Error) -> Value {
    match e {
        Error::Full => err("deadline_exceeded", false),
        Error::Invalid => err("unavailable", false),
        Error::Storage(_)
        | Error::Encoding(_)
        | Error::Authority(coglet_proto::authority::AuthorityError::Storage) => {
            err("unavailable", true)
        }
        _ => err("permission_denied", false),
    }
}
/// Only a code and retryable survive; message/details are never copied.
fn downstream(frame: &Value) -> Value {
    let e = &frame["error"];
    match (e["code"].as_str(), e["retryable"].as_bool()) {
        (Some(code), Some(retryable)) => err(code, retryable),
        _ => err("unavailable", true),
    }
}
