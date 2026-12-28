//! Production trusted-local provisioning. No remote or implicit actor authority.
use super::{
    PeerIdentity, Request,
    server::{Handler, Reply},
};
use crate::kernel::saga::Executor;
use crate::{Error, Kernel, Result};
use coglet_proto::transport::Session;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    future::Future,
    io,
    pin::Pin,
    sync::{Arc, Mutex},
};
mod observe;
mod peer;
mod provision;
pub(crate) mod sender;
pub use crate::kernel::operator::SpawnPolicy;
pub use observe::{ObservationMapping, ObservationPolicy};
pub use sender::{SenderMapping, SenderPolicy};
type Observers = BTreeMap<String, tokio::sync::watch::Sender<Value>>;
type ObservationObservers = BTreeMap<String, tokio::sync::watch::Sender<bool>>;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryAudience {
    pub actor: String,
    pub purpose: crate::memory_boundary::Purpose,
    pub max_expires_unix_s: u64,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryPolicy {
    pub source: crate::memory_boundary::SourceBinding,
    pub operations: Vec<String>,
    pub grants: Vec<MemoryAudience>,
}
fn memory_operation(op: &str) -> bool {
    matches!(
        op,
        "memory.source.bind" | "memory.grant.provision" | "memory.grant.revoke"
    )
}
fn worker_capability_operation(op: &str) -> bool {
    matches!(op, "worker.capability.grant" | "worker.capability.revoke")
}

/// `hub.rpc` sits outside the `hub-method` schema. Only `peer.allow` requests
/// accept it; the other grant operations still refuse it at validation.
fn grantable_method(method: &Value) -> bool {
    method == coglet_proto::rpc::METHOD || super::valid_current("hub-method", method)
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantPolicy {
    pub peer: String,
    pub method: String,
    pub target: Option<String>,
    pub max_expires_unix_s: u64,
}
/// Trusted startup configuration, never populated from socket input. Authority
/// is non-ticket only; no wildcard operations, methods, targets or peers.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provisioning {
    pub uid: u32,
    pub actor: String,
    pub operations: Vec<String>,
    pub max_window_ms: u64,
    pub grants: Vec<GrantPolicy>,
    /// Absent means NO memory configuration authority, never a wildcard.
    #[serde(default)]
    pub memory_sources: Vec<MemoryPolicy>,
}
impl Provisioning {
    pub fn validate(&self, service_uid: u32) -> Result<()> {
        if self.uid != service_uid
            || !super::valid("source-id", &json!(self.actor))
            || self.max_window_ms > 300000
            || self.operations.len() > 64
            || self.grants.len() > 1024
            || self.operations.iter().enumerate().any(|(i, op)| {
                !matches!(
                    op.as_str(),
                    "grant.provision"
                        | "grant.revoke"
                        | "enrollment.window"
                        | "enrollment.invite"
                        | "deploy"
                        | "push"
                        | "stop"
                        | "status"
                        | "device.dispatch"
                        | "device.list"
                        | "peer.policy.set"
                        | "peer.revoke"
                        | "peer.allow"
                        | "private_row.get"
                        | "private_row.put"
                        | "coglet.register"
                        | "coglet.provision"
                ) && !memory_operation(op)
                    && !worker_capability_operation(op)
                    || self.operations[..i].contains(op)
            })
            || self.grants.iter().any(|g| {
                g.peer.parse::<iroh::EndpointId>().is_err()
                    || !grantable_method(&json!(g.method))
                    || !super::valid_current("hub-target", &json!(g.target))
            })
        {
            return Err(Error::Invalid);
        }
        if self.memory_sources.len() > 256 {
            return Err(Error::Invalid);
        }
        for (i, m) in self.memory_sources.iter().enumerate() {
            m.source.validate()?;
            if self.memory_sources[..i]
                .iter()
                .any(|p| p.source.source == m.source.source)
                || m.operations.is_empty()
                || m.operations.len() > 3
                || m.grants.len() > 256
                || m.operations
                    .iter()
                    .enumerate()
                    .any(|(i, op)| !memory_operation(op) || m.operations[..i].contains(op))
            {
                return Err(Error::Invalid);
            }
            for g in &m.grants {
                crate::memory_boundary::purpose(&g.purpose)?;
                if !super::valid("source-id", &json!(g.actor)) {
                    return Err(Error::Invalid);
                }
            }
        }
        Ok(())
    }
    pub(crate) fn permits(&self, peer: PeerIdentity, request: &Request) -> bool {
        let r = request.value();
        if peer.uid != self.uid || !self.operations.iter().any(|op| r["op"] == *op) {
            return false;
        }
        let p = &r["params"];
        match r["op"].as_str() {
            Some(op) if memory_operation(op) => self.memory_sources.iter().any(|m| {
                if !m.operations.iter().any(|allowed| allowed == op) {
                    return false;
                }
                if op == "memory.source.bind" {
                    return serde_json::from_value::<crate::memory_boundary::SourceBinding>(
                        p.clone(),
                    )
                    .is_ok_and(|s| s == m.source);
                }
                serde_json::from_value::<crate::memory_boundary::AccessGrant>(p.clone()).is_ok_and(
                    |g| {
                        g.source == m.source
                            && m.grants.iter().any(|a| {
                                a.actor == g.actor
                                    && a.purpose == g.purpose
                                    && g.expires_unix_s <= a.max_expires_unix_s
                            })
                    },
                )
            }),
            Some("grant.provision" | "grant.revoke") => self.permits_grant(p),
            Some(op) if worker_capability_operation(op) => {
                let Some(sup) = p["supervisor"].as_str() else {
                    return false;
                };
                let Some(wrk) = p["worker"].as_str() else {
                    return false;
                };
                sup != wrk
                    && self
                        .grants
                        .iter()
                        .any(|g| g.method == "hub.events" && g.target.as_deref() == Some(sup))
                    && self
                        .grants
                        .iter()
                        .any(|g| g.method == "hub.events" && g.target.as_deref() == Some(wrk))
            }
            Some("enrollment.window") => p["duration_ms"]
                .as_u64()
                .is_some_and(|n| n <= self.max_window_ms),
            Some("enrollment.invite") => {
                self.grants.iter().any(|g| p["expected_device"] == g.peer)
                    && p["grants"]
                        .as_array()
                        .is_some_and(|gs| gs.iter().all(|g| self.permits_grant(g)))
            }
            // As for an invite, even an empty list needs a peer the policy names.
            Some("peer.allow") => {
                self.grants.iter().any(|g| p["peer"] == g.peer)
                    && p["grants"]
                        .as_array()
                        .is_some_and(|gs| gs.iter().all(|g| self.permits_grant(g)))
            }
            Some(
                "device.dispatch" | "device.list" | "peer.policy.set" | "private_row.get"
                | "private_row.put" | "peer.revoke",
            ) => true,
            _ => false, // A qualified saga owns downstream dispatch, never this configuration handler.
        }
    }
    pub(crate) fn permits_with_dynamic(
        &self,
        peer: PeerIdentity,
        request: &Request,
        allow_dynamic: bool,
    ) -> bool {
        if self.permits(peer, request) {
            return true;
        }
        if !allow_dynamic {
            return false;
        }
        let r = request.value();
        if peer.uid != self.uid || !self.operations.iter().any(|op| r["op"] == *op) {
            return false;
        }
        let p = &r["params"];
        match r["op"].as_str() {
            Some("grant.provision" | "grant.revoke") => self.permits_dynamic_grant(p),
            Some("enrollment.invite") => p["grants"]
                .as_array()
                .is_some_and(|gs| gs.iter().all(|g| self.permits_dynamic_grant(g))),
            Some("peer.allow") => p["grants"].as_array().is_some_and(|gs| {
                gs.iter()
                    .all(|g| self.permits_grant(g) || self.permits_dynamic_grant(g))
            }),
            _ => false,
        }
    }
    fn permits_dynamic_grant(&self, p: &Value) -> bool {
        p["peer"]
            .as_str()
            .is_some_and(|s| s.parse::<iroh::EndpointId>().is_ok())
            && grantable_method(&p["method"])
            && super::valid_current("hub-target", &p["target"])
    }
    fn permits_grant(&self, p: &Value) -> bool {
        self.grants.iter().any(|g| {
            p["peer"] == g.peer
                && p["method"] == g.method
                && p["target"] == json!(g.target)
                && p.get("expires_unix_s")
                    .is_none_or(|v| v.as_u64().is_some_and(|n| n <= g.max_expires_unix_s))
        })
    }
}
mod current_session;
pub use current_session::CurrentSession;

pub struct Service {
    kernel: Kernel,
    sender_policy: tokio::sync::Mutex<Option<Arc<SenderPolicy>>>,
    provisioning: Option<Provisioning>,
    dynamic_spawns: Option<SpawnPolicy>,
    executor: Option<Executor>,
    sessions: Arc<Mutex<BTreeMap<String, (u64, Session)>>>,
    // Access only under sessions, in that order. Retirement is irreversible.
    session_lifetimes: Mutex<BTreeMap<String, Arc<std::sync::atomic::AtomicBool>>>,
    observers: Arc<Mutex<Observers>>,
    observation_observers: Arc<Mutex<ObservationObservers>>,
    observation: Option<Arc<ObservationPolicy>>,
    slots: Arc<Mutex<observe::Slots>>,
    observation_admission: tokio::sync::Mutex<()>,
    wake: tokio::sync::Notify,
    execution: tokio::sync::Mutex<()>,
    private_rows: Option<Arc<crate::private_rows::PrivateRows>>,
    allow_dynamic_enrollment: bool,
}
impl Service {
    pub(crate) fn turn_kernel(&self) -> Kernel {
        self.kernel.clone()
    }
    pub fn new(kernel: Kernel, service_uid: u32, provisioning: Provisioning) -> Result<Self> {
        provisioning.validate(service_uid)?;
        Ok(Self {
            kernel,
            sender_policy: tokio::sync::Mutex::new(None),
            provisioning: Some(provisioning),
            dynamic_spawns: None,
            executor: None,
            sessions: Arc::new(Mutex::new(BTreeMap::new())),
            session_lifetimes: Mutex::default(),
            observers: Arc::new(Mutex::new(BTreeMap::new())),
            observation_observers: Arc::default(),
            observation: None,
            slots: Arc::default(),
            observation_admission: tokio::sync::Mutex::new(()),
            wake: tokio::sync::Notify::new(),
            execution: tokio::sync::Mutex::new(()),
            private_rows: None,
            allow_dynamic_enrollment: false,
        })
    }
    /// Listen but refuse admission until explicit local mapping is supplied.
    pub fn unprovisioned(kernel: Kernel) -> Self {
        Self {
            kernel,
            sender_policy: tokio::sync::Mutex::new(None),
            provisioning: None,
            dynamic_spawns: None,
            executor: None,
            sessions: Arc::new(Mutex::new(BTreeMap::new())),
            session_lifetimes: Mutex::default(),
            observers: Arc::new(Mutex::new(BTreeMap::new())),
            observation_observers: Arc::default(),
            observation: None,
            slots: Arc::default(),
            observation_admission: tokio::sync::Mutex::new(()),
            wake: tokio::sync::Notify::new(),
            execution: tokio::sync::Mutex::new(()),
            private_rows: None,
            allow_dynamic_enrollment: false,
        }
    }
    pub fn with_private_rows(
        mut self,
        private_rows: Arc<crate::private_rows::PrivateRows>,
    ) -> Self {
        self.private_rows = Some(private_rows);
        self
    }
    pub fn with_dynamic_enrollment(mut self, allow: bool) -> Self {
        self.allow_dynamic_enrollment = allow;
        self
    }
    pub fn with_executor(mut self, executor: Executor) -> Self {
        self.executor = Some(executor);
        self
    }
    /// Detach and close any active session whose peer has been revoked.
    pub fn evict_revoked(&self) {
        let revoked: Vec<(String, Session)> = {
            let Ok(mut sessions) = self.sessions.lock() else {
                return;
            };
            let keys: Vec<String> = sessions
                .keys()
                .filter(|k| {
                    k.parse::<iroh::EndpointId>()
                        .is_ok_and(|id| self.kernel.is_peer_revoked(id))
                })
                .cloned()
                .collect();
            if keys.is_empty() {
                return;
            }
            let mut lifetimes = self
                .session_lifetimes
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut removed = Vec::with_capacity(keys.len());
            for key in keys {
                if let Some(old) = lifetimes.remove(&key) {
                    old.store(false, std::sync::atomic::Ordering::Release);
                }
                if let Some((_, session)) = sessions.remove(&key) {
                    removed.push((key, session));
                }
            }
            removed
        };
        for (_, session) in revoked {
            session.close(2, b"peer revoked");
        }
    }

    /// Authenticated sessions only; downstream Authority still checks every poll.
    pub fn attach(&self, session: Session) -> Result<()> {
        self.attach_token(session, 0)
    }
    fn attach_token(&self, session: Session, token: u64) -> Result<()> {
        if self.kernel.is_peer_revoked(session.peer()) {
            session.close(2, b"peer revoked");
            return Err(Error::Denied);
        }
        let mut sessions = self.sessions.lock().map_err(|_| Error::Denied)?;
        if sessions.len() >= 128 && !sessions.contains_key(&session.peer().to_string()) {
            return Err(Error::Full);
        }
        if sessions
            .get(&session.peer().to_string())
            .is_none_or(|(old, _)| *old <= token)
        {
            let mut lifetimes = self.session_lifetimes.lock().map_err(|_| Error::Denied)?;
            if let Some(old) = lifetimes.insert(
                session.peer().to_string(),
                Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ) {
                old.store(false, std::sync::atomic::Ordering::Release);
            }
            sessions.insert(session.peer().to_string(), (token, session));
        }
        self.wake.notify_one();
        Ok(())
    }
    /// Snapshot only an actually selected enrolled connection. Gateway callers
    /// retain the token and must reject loss/replacement rather than follow it.
    pub fn gateway_session(&self, device: &str) -> Option<(u64, Session)> {
        self.sessions
            .lock()
            .ok()?
            .get(device)
            .filter(|(_, session)| session.selected_version().is_some())
            .cloned()
    }
    pub fn detach(&self, peer: iroh::EndpointId, token: u64) {
        if let Ok(mut sessions) = self.sessions.lock()
            && sessions
                .get(&peer.to_string())
                .is_some_and(|(old, _)| *old == token)
        {
            // Poison is a refusal for consumers. Still retire all pins before
            // removing the entry; no callback runs under this second mutex.
            let mut lifetimes = self
                .session_lifetimes
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(old) = lifetimes.remove(&peer.to_string()) {
                old.store(false, std::sync::atomic::Ordering::Release);
            }
            sessions.remove(&peer.to_string());
        }
    }
    /// A committed enrollment makes this authenticated connection eligible for
    /// dispatch. The peer may not yet have consumed protocol selection on its
    /// independent enrollment stream; the saga retains peer `unauthenticated`
    /// refusals as queued and reconciles original mutation IDs before retrying.
    pub fn connection(
        self: &Arc<Self>,
        session: Session,
        token: u64,
    ) -> Arc<dyn coglet_proto::transport::OperationHandler> {
        Arc::new(Connection {
            service: self.clone(),
            session,
            token,
        })
    }
    /// The caller owns this task and must abort/join it on process shutdown.
    /// Socket waiters never own or cancel admitted execution.
    pub async fn run(self: Arc<Self>) {
        self.recover_observations().await;
        let mut changes = self.kernel.subscribe_changes();
        loop {
            self.evict_revoked();
            if let (Some(p), Some(executor)) = (&self.provisioning, &self.executor)
                && let Ok(pending) = self.kernel.saga_pending(p.uid).await
            {
                for request in pending {
                    let _execution = self.execution.lock().await;
                    let id = request.value()["operation_id"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let sessions = match self.sessions.lock() {
                        Ok(s) => s.iter().map(|(k, (_, v))| (k.clone(), v.clone())).collect(),
                        Err(_) => return,
                    };
                    let peer = PeerIdentity {
                        uid: p.uid,
                        gid: None,
                        pid: None,
                    };
                    let outcome = self
                        .kernel
                        .saga_pass(peer, request.clone(), p.clone(), executor.clone(), sessions)
                        .await;
                    let outcome = match outcome {
                        Ok(response) => Ok(response),
                        Err(error) => {
                            self.kernel
                                .saga_preflight_failure(p.uid, request, error)
                                .await
                        }
                    };
                    if let Ok(response) = outcome
                        && let Ok(mut observers) = self.observers.lock()
                    {
                        if let Some(sender) = observers.get(&id) {
                            sender.send_replace(response.clone());
                        }
                        if response["receipt"]["state"] != "queued" {
                            observers.remove(&id);
                        }
                    }
                }
            }
            self.drain_pending_provisions().await;
            tokio::select! {
                _ = self.wake.notified() => {},
                _ = changes.changed() => { self.evict_revoked(); },
                _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
            }
        }
    }
}
struct Connection {
    service: Arc<Service>,
    session: Session,
    token: u64,
}
impl coglet_proto::transport::OperationHandler for Connection {
    fn handle<'a>(
        &'a self,
        context: coglet_proto::transport::RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let reply = if request["method"] == "hub.browser_work" {
                self.service
                    .kernel
                    .browser_work(self.session.clone(), context, request)
                    .await
            } else {
                self.service.kernel.handle(context, request).await
            };
            if reply["type"] == "reply" {
                let _ = self.service.attach_token(self.session.clone(), self.token);
            }
            reply
        })
    }
}
pub(crate) fn common_error(error: &Error) -> Value {
    use coglet_proto::authority::AuthorityError;
    let code = match error {
        Error::Invalid | Error::Authority(AuthorityError::InvalidArgument) => "invalid_argument",
        Error::Conflict(_) => "conflict",
        Error::Full | Error::Authority(AuthorityError::ResourceExhausted) => "resource_exhausted",
        Error::Authority(AuthorityError::Unauthenticated) => "unauthenticated",
        _ => "permission_denied",
    };
    json!({"code":code,"message":code,"retryable":false,"details":{}})
}
impl Service {
    fn non_persisted_applied(id: &Value, op: &Value, result: Value) -> Value {
        json!({
            "version": "local-1",
            "operation_id": id,
            "op": op,
            "receipt": {"operation_id": id, "state": "applied", "step": 0, "error": null},
            "result": result,
            "error": null
        })
    }

    fn non_persisted_failed(
        id: &Value,
        op: &Value,
        code: &str,
        message: &str,
        retryable: bool,
    ) -> Value {
        json!({
            "version": "local-1",
            "operation_id": id,
            "op": op,
            "receipt": {
                "operation_id": id,
                "state": "failed",
                "step": null,
                "error": {"code": code, "message": message, "retryable": retryable}
            },
            "result": null,
            "error": null
        })
    }

    fn non_persisted_timeout(id: &Value, op: &Value, message: &str) -> Value {
        json!({
            "version": "local-1",
            "operation_id": id,
            "op": op,
            "receipt": null,
            "result": null,
            "error": {"code": "unavailable", "message": message, "retryable": false}
        })
    }

    async fn handle_device_list(
        kernel: Kernel,
        sessions: Arc<Mutex<BTreeMap<String, (u64, Session)>>>,
        id: Value,
        op: Value,
    ) -> io::Result<Value> {
        let connected: std::collections::BTreeSet<String> = sessions
            .lock()
            .map(|s| {
                s.iter()
                    .filter(|(_, (_, sess))| sess.selected_version().is_some())
                    .map(|(k, _)| k.clone())
                    .collect()
            })
            .unwrap_or_default();
        match kernel.list_devices().await {
            Ok(mut devices) => {
                for item in &mut devices {
                    if let Some(obj) = item.as_object_mut()
                        && let Some(is_live) = obj
                            .get("peer")
                            .and_then(Value::as_str)
                            .map(|peer| connected.contains(peer))
                    {
                        obj.insert("connected".to_owned(), json!(is_live));
                    }
                }
                Ok(Self::non_persisted_applied(
                    &id,
                    &op,
                    json!({ "devices": devices }),
                ))
            }
            Err(e) => Ok(Self::non_persisted_failed(
                &id,
                &op,
                "unavailable",
                &e.to_string(),
                true,
            )),
        }
    }

    async fn handle_peer_policy_set(
        kernel: Kernel,
        id: Value,
        op: Value,
        req: Value,
    ) -> io::Result<Value> {
        let p = &req["params"];
        let Ok(peer) = p["peer"].as_str().unwrap_or_default().parse() else {
            return Ok(Self::non_persisted_failed(
                &id,
                &op,
                "invalid_argument",
                "invalid peer",
                false,
            ));
        };
        let role = p["role"].as_str().map(str::to_owned);
        let node_id = p["node_id"].as_str().map(str::to_owned);
        let browser_allowed = p["browser_allowed"].as_bool().unwrap_or(false);
        match kernel
            .set_peer_policy(peer, role, node_id, browser_allowed)
            .await
        {
            Ok(()) => Ok(Self::non_persisted_applied(
                &id,
                &op,
                json!({"peer": peer.to_string()}),
            )),
            Err(e) => Ok(Self::non_persisted_failed(
                &id,
                &op,
                "invalid_argument",
                &e.to_string(),
                false,
            )),
        }
    }

    async fn handle_private_row(
        private_rows: Option<Arc<crate::private_rows::PrivateRows>>,
        id: Value,
        op: Value,
        req: Value,
    ) -> io::Result<Value> {
        let Some(rows) = private_rows else {
            return Ok(Self::non_persisted_failed(
                &id,
                &op,
                "unavailable",
                "private_rows not configured",
                false,
            ));
        };
        let p = req["params"].clone();
        let is_put = op == "private_row.put";
        let outcome: std::result::Result<Result<Value>, tokio::task::JoinError> =
            tokio::task::spawn_blocking(move || {
                let Some(store) = p["store"].as_str() else {
                    return Err(Error::Invalid);
                };
                let Some(row_id) = p["id"].as_str().filter(|s| !s.is_empty()) else {
                    return Err(Error::Invalid);
                };
                if is_put {
                    let Some(val) = p["value"].as_str() else {
                        return Err(Error::Invalid);
                    };
                    rows.put(store, row_id, val)?;
                    Ok(json!({"ok": true}))
                } else {
                    let val = rows.get(store, row_id)?;
                    Ok(json!({"value": val}))
                }
            })
            .await;
        match outcome {
            Ok(Ok(val)) => Ok(Self::non_persisted_applied(&id, &op, val)),
            Ok(Err(e)) => Ok(Self::non_persisted_failed(
                &id,
                &op,
                "unavailable",
                &e.to_string(),
                false,
            )),
            Err(_) => Ok(Self::non_persisted_failed(
                &id,
                &op,
                "unavailable",
                "private_row task failed",
                false,
            )),
        }
    }

    async fn handle_device_dispatch(
        kernel: Kernel,
        sessions: Arc<Mutex<BTreeMap<String, (u64, Session)>>>,
        id: Value,
        op: Value,
        req: Value,
    ) -> io::Result<Value> {
        let p = &req["params"];
        let peer_str = p["peer"].as_str().unwrap_or_default().to_owned();
        let Ok(target_peer) = peer_str.parse::<iroh::EndpointId>() else {
            return Ok(Self::non_persisted_failed(
                &id,
                &op,
                "invalid_argument",
                "invalid peer",
                false,
            ));
        };
        if !super::valid_current("device-command-name", &p["command"])
            || !super::valid("profile-map", &p["args"])
        {
            return Ok(Self::non_persisted_failed(
                &id,
                &op,
                "invalid_argument",
                "invalid command or args",
                false,
            ));
        }
        match kernel.is_peer_enrolled(target_peer).await {
            Ok(true) => {}
            Ok(false) => {
                return Ok(Self::non_persisted_failed(
                    &id,
                    &op,
                    "permission_denied",
                    "peer not enrolled or revoked",
                    false,
                ));
            }
            Err(_) => {
                return Ok(Self::non_persisted_failed(
                    &id,
                    &op,
                    "unavailable",
                    "kernel busy checking peer enrollment",
                    true,
                ));
            }
        }
        let session = sessions.lock().ok().and_then(|s| {
            s.get(&peer_str)
                .filter(|(_, sess)| sess.selected_version().is_some())
                .map(|(_, sess)| sess.clone())
        });
        let Some(session) = session else {
            return Ok(Self::non_persisted_failed(
                &id,
                &op,
                "unavailable",
                "peer not connected",
                true,
            ));
        };
        let corr = hex::encode(&iroh::SecretKey::generate().to_bytes()[..16]);
        let timeout_ms = req["timeout_ms"].as_u64().unwrap_or(5000).clamp(1, 300_000);
        let cmd_req = json!({
            "method": "device.command",
            "target": null,
            "correlation_id": corr,
            "timeout_ms": timeout_ms,
            "params": {
                "command": p["command"],
                "args": p["args"]
            }
        });
        match session.request(cmd_req).await {
            Ok(reply) if reply["type"] == "reply" => Ok(Self::non_persisted_applied(
                &id,
                &op,
                reply["result"].clone(),
            )),
            Ok(reply) => {
                let err = &reply["error"];
                Ok(Self::non_persisted_failed(
                    &id,
                    &op,
                    err["code"].as_str().unwrap_or("unavailable"),
                    err["message"].as_str().unwrap_or("device command rejected"),
                    err["retryable"].as_bool().unwrap_or(false),
                ))
            }
            Err(e) => Ok(Self::non_persisted_failed(
                &id,
                &op,
                "unavailable",
                &format!("device request failed after dispatch; outcome unknown: {e}"),
                false,
            )),
        }
    }

    fn admit_non_persisted(&self, request: Request, id: Value, op: Value) -> Option<Reply> {
        let op_str = op.as_str()?;
        let kernel = self.kernel.clone();
        let sessions = self.sessions.clone();
        let private_rows = self.private_rows.clone();
        let req = request.value().clone();
        let timeout_msg = if op_str == "device.dispatch" {
            "operator deadline exceeded; dispatched device command outcome unknown"
        } else {
            "operator deadline exceeded"
        };
        let timeout_response = Self::non_persisted_timeout(&id, &op, timeout_msg);
        let future: Pin<Box<dyn Future<Output = io::Result<Value>> + Send>> = match op_str {
            "device.list" => Box::pin(Self::handle_device_list(kernel, sessions, id, op)),
            "peer.policy.set" => Box::pin(Self::handle_peer_policy_set(kernel, id, op, req)),
            "private_row.get" | "private_row.put" => {
                Box::pin(Self::handle_private_row(private_rows, id, op, req))
            }
            "device.dispatch" => {
                Box::pin(Self::handle_device_dispatch(kernel, sessions, id, op, req))
            }
            _ => return None,
        };
        Some(Reply::Async {
            future,
            timeout_response,
        })
    }
}
impl Handler for Service {
    fn admit(
        &self,
        peer: PeerIdentity,
        request: Request,
    ) -> Pin<Box<dyn Future<Output = io::Result<Reply>> + Send + '_>> {
        Box::pin(async move {
            if request.is_attach() {
                return self.admit_observation(peer, request).await;
            }
            if request.value()["op"] == "coglet.register" {
                let id = request.value()["operation_id"].clone();
                let op = request.value()["op"].clone();
                let (Some(p), Some(policy)) = (&self.provisioning, &self.dynamic_spawns) else {
                    return Ok(Reply::Rejected(
                        json!({"version":"local-1","operation_id":id,"op":op,"receipt":null,"result":null,"error":common_error(&Error::Denied)}),
                    ));
                };
                if peer.uid != p.uid || !p.operations.iter().any(|o| o == "coglet.register") {
                    return Ok(Reply::Rejected(
                        json!({"version":"local-1","operation_id":id,"op":op,"receipt":null,"result":null,"error":common_error(&Error::Denied)}),
                    ));
                }
                return match self
                    .kernel
                    .operator_register_coglet(peer, request, p.clone(), policy.clone())
                    .await
                {
                    Ok(response) => Ok(Reply::Admitted(tokio::sync::watch::channel(response).1)),
                    Err(error) => Ok(Reply::Rejected(
                        json!({"version":"local-1","operation_id":id,"op":op,"receipt":null,"result":null,"error":common_error(&error)}),
                    )),
                };
            }
            if request.value()["op"] == "coglet.provision" {
                let id = request.value()["operation_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let op = request.value()["op"].clone();
                let (Some(p), Some(_policy)) = (&self.provisioning, &self.dynamic_spawns) else {
                    return Ok(Reply::Rejected(
                        json!({"version":"local-1","operation_id":id,"op":op,"receipt":null,"result":null,"error":common_error(&Error::Denied)}),
                    ));
                };
                if peer.uid != p.uid || !p.operations.iter().any(|o| o == "coglet.provision") {
                    return Ok(Reply::Rejected(
                        json!({"version":"local-1","operation_id":id,"op":op,"receipt":null,"result":null,"error":common_error(&Error::Denied)}),
                    ));
                }
                let response = self.kernel.saga_admit(peer, request, p.clone()).await;
                return match response {
                    Ok(response) if response["receipt"]["state"] == "queued" => {
                        let mut observers = self
                            .observers
                            .lock()
                            .map_err(|_| io::Error::other("observer lock"))?;
                        let sender = observers
                            .entry(id)
                            .or_insert_with(|| tokio::sync::watch::channel(response).0);
                        let receiver = sender.subscribe();
                        self.wake.notify_one();
                        Ok(Reply::Admitted(receiver))
                    }
                    Ok(response) => Ok(Reply::Admitted(tokio::sync::watch::channel(response).1)),
                    Err(error) => Ok(Reply::Rejected(
                        json!({"version":"local-1","operation_id":id,"op":op,"receipt":null,"result":null,"error":common_error(&error)}),
                    )),
                };
            }
            let is_saga = matches!(
                request.value()["op"].as_str(),
                Some("deploy" | "push" | "stop" | "status")
            );
            if is_saga
                && self.executor.is_some()
                && let Some(p) = self.provisioning.as_ref().filter(|p| {
                    peer.uid == p.uid && p.operations.iter().any(|op| request.value()["op"] == *op)
                })
            {
                let id = request.value()["operation_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                // Store admission is already serialized by Kernel::work. Do not
                // hold a socket waiter behind network I/O from an older saga.
                let op = request.value()["op"].clone();
                let response = self.kernel.saga_admit(peer, request, p.clone()).await;
                return match response {
                    Ok(response) if response["receipt"]["state"] == "queued" => {
                        let mut observers = self
                            .observers
                            .lock()
                            .map_err(|_| io::Error::other("observer lock"))?;
                        let sender = observers
                            .entry(id)
                            .or_insert_with(|| tokio::sync::watch::channel(response).0);
                        let receiver = sender.subscribe();
                        self.wake.notify_one();
                        Ok(Reply::Admitted(receiver))
                    }
                    Ok(response) => Ok(Reply::Admitted(tokio::sync::watch::channel(response).1)),
                    Err(error) => Ok(Reply::Rejected(
                        json!({"version":"local-1","operation_id":id,"op":op,"receipt":null,"result":null,"error":common_error(&error)}),
                    )),
                };
            }
            let provisioning = self
                .provisioning
                .as_ref()
                .filter(|p| p.permits_with_dynamic(peer, &request, self.allow_dynamic_enrollment));
            let Some(provisioning) = provisioning else {
                return Ok(Reply::Rejected(
                    json!({"version":request.value()["version"],"operation_id":request.value()["operation_id"],"op":request.value()["op"],"receipt":null,"result":null,"error":common_error(&Error::Denied)}),
                ));
            };
            let id = request.value()["operation_id"].clone();
            let op = request.value()["op"].clone();
            if op == "peer.revoke" {
                return self.revoke_peer(request, id, op).await;
            }
            if op == "peer.allow" {
                return self.allow_peer(request, id, op).await;
            }
            if let Some(reply) = self.admit_non_persisted(request.clone(), id.clone(), op.clone()) {
                return Ok(reply);
            }
            match self
                .kernel
                .operator_configuration(
                    peer,
                    request,
                    provisioning.clone(),
                    self.allow_dynamic_enrollment,
                )
                .await
            {
                Ok(response) => Ok(Reply::Admitted(tokio::sync::watch::channel(response).1)),
                Err(error) => Ok(Reply::Rejected(
                    json!({"version":"local-1","operation_id":id,"op":op,"receipt":null,"result":null,"error":common_error(&error)}),
                )),
            }
        })
    }
}
