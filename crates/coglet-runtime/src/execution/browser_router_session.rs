//! Finite in-process intent adapter attachment for the explicit browser owner.
//! No generic pump, effect callback, credentials or private consent lives here.
use crate::browser_work::BrowserRegistration;
use crate::{Result, RuntimeService, SurfaceBinding, SurfaceSession};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

/// Exact role is trusted-local composition data, not a wire claim.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BrowserRouterRole {
    Origin,
    Executor,
}

/// Actual independent negotiated intent session. Browser/SDK sessions remain
/// distinct owners; this adapter cannot pump their private output.
pub struct BrowserRouterSession {
    session: SurfaceSession,
    service: Arc<Mutex<RuntimeService>>,
    role: BrowserRouterRole,
    sent: BTreeSet<String>,
    closed: bool,
    gate: Option<Arc<crate::OutputGate>>,
    #[cfg(feature = "native-engine")]
    wake: Option<std::thread::JoinHandle<Result<()>>>,
}
impl BrowserRouterSession {
    pub(crate) fn attach(
        service: Arc<Mutex<RuntimeService>>,
        owner: &str,
        registration: &BrowserRegistration,
        role: BrowserRouterRole,
        gate: Option<Arc<crate::OutputGate>>,
    ) -> Result<Self> {
        let source = {
            let runtime = service.lock().map_err(|_| "unavailable")?;
            runtime.require_managed_running()?;
            let path = if role == BrowserRouterRole::Origin {
                "/code/face/work.json"
            } else {
                "/code/browser-work/config.json"
            };
            let encoded = runtime
                .state
                .runtime
                .files
                .files()
                .get(path)
                .ok_or("unavailable: router configuration missing")?;
            let config: Value =
                serde_json::from_slice(&hex::decode(encoded).map_err(|_| "invalid_argument")?)
                    .map_err(|_| "invalid_argument")?;
            if runtime.state.runtime.manifest["id"] != owner {
                return Err("permission_denied: router owner".into());
            }
            if role == BrowserRouterRole::Origin {
                if config["browser"]
                    != serde_json::to_value(registration.binding())
                        .map_err(|_| "invalid_argument")?
                    || config["catalog_sha256"] != coglet_types::browser_work::INTENT_PIN
                {
                    return Err("permission_denied: origin binding".into());
                }
            } else {
                runtime.check_browser_registration(registration)?;
                if owner != registration.binding().browser_executor
                    || config["binding"]
                        != serde_json::to_value(registration.binding())
                            .map_err(|_| "invalid_argument")?
                {
                    return Err("permission_denied: executor binding".into());
                }
            }
            config["router_source"]
                .as_str()
                .ok_or("invalid_argument: router source")?
                .to_owned()
        };
        let mut session = SurfaceSession::with_service(
            SurfaceBinding::new(source, vec![owner.into()])?,
            service.clone(),
        )?;
        if let Some(gate) = &gate {
            session = session.with_output_gate(gate.clone());
        }
        session.buffer_read_diagnostics();
        Ok(Self {
            session,
            service,
            role,
            sent: BTreeSet::new(),
            closed: false,
            gate,
            #[cfg(feature = "native-engine")]
            wake: None,
        })
    }
    pub fn session(&self) -> &SurfaceSession {
        &self.session
    }
    pub fn service(&self) -> Arc<Mutex<RuntimeService>> {
        self.service.clone()
    }
    /// Administrator appends need the original committed WAL writer, not only
    /// the coordinator lock. Acquire before SQL authority; the detached guest
    /// must be able to reinstall its writer while this waits.
    #[cfg(feature = "device")]
    pub fn lock_committed(&self) -> Result<std::sync::MutexGuard<'_, RuntimeService>> {
        RuntimeService::lock_committed(&self.service)
    }
    /// Only adapter negotiation and original action admission replies. Assignment
    /// and report enter through Store's retained receiver joins, never this API.
    pub fn send(&mut self, message: &Value) -> Result<()> {
        if self.closed
            || !matches!(
                message["type"].as_str(),
                Some("hello" | "capabilities" | "grants" | "health" | "accept" | "event")
            )
            || (message["type"] == "event" && message["body"]["kind"] != "action.outcome")
        {
            return Err("permission_denied: browser router adapter message".into());
        }
        let now = self.runtime()?.supervised_clock_mapping()?.0;
        if self.session.send(&crate::cbor(message)?, now) != 0 {
            self.close();
            return Err("unavailable: router admission refused".into());
        }
        // No generic dispatch pump was called; only public negotiation replies
        // may exist. Draining prevents a hidden unbounded control queue.
        while let Some(raw) = self.session.pop() {
            let reply: Value = coglet_types::decode_profile(&raw)?
                .deserialized()
                .map_err(|e| format!("invalid control: {e}"))?;
            if !matches!(reply["type"].as_str(), Some("hello_reply" | "health")) {
                self.close();
                return Err("unavailable: router control refused".into());
            }
        }
        Ok(())
    }
    /// Current actual owner liveness, including when no work is pending. This
    /// is not per-effect authorization or a substitute for final writer guards.
    pub fn check_current(&self) -> Result<()> {
        if self.closed
            || self.session.is_closed()
            || self.gate.as_ref().is_some_and(|gate| !gate.is_open())
        {
            return Err("unavailable: browser router retired".into());
        }
        let runtime = self.runtime()?;
        runtime.require_managed_running()?;
        if runtime.code_pending() {
            return Err("unavailable: browser router code changing".into());
        }
        Ok(())
    }
    pub fn run_guest(&self) -> Result<()> {
        self.check_current()?;
        #[cfg(feature = "native-engine")]
        {
            let now = self.runtime()?.supervised_clock_mapping()?.0;
            RuntimeService::run_native(&self.service, &self.session, now)
        }
        #[cfg(not(feature = "native-engine"))]
        {
            Err("unavailable: native engine not built".into())
        }
    }
    /// Poll one bounded native wake without transferring the original session,
    /// output queue or cursor to the worker. The control owner must keep polling
    /// its original links while false. Health never renews prepared authority.
    pub fn poll_guest(&mut self) -> Result<bool> {
        self.check_current()?;
        #[cfg(feature = "native-engine")]
        {
            if let Some(wake) = &self.wake {
                if !wake.is_finished() {
                    return Ok(false);
                }
                self.wake
                    .take()
                    .unwrap()
                    .join()
                    .map_err(|_| "unavailable: native wake panicked")??;
                return Ok(true);
            }
            let now = self.runtime()?.supervised_clock_mapping()?.0;
            self.wake = RuntimeService::spawn_native(&self.service, &self.session, now)?;
            Ok(self.wake.is_none())
        }
        #[cfg(not(feature = "native-engine"))]
        Err("unavailable: native engine not built".into())
    }
    /// Publication must not reserve a terminal while the executor's compiled
    /// wake still owns unresolved custody. A finished thread is not sufficient:
    /// poll_guest must join and validate its result first.
    pub fn guest_idle(&self) -> bool {
        #[cfg(feature = "native-engine")]
        {
            self.wake.is_none()
        }
        #[cfg(not(feature = "native-engine"))]
        {
            true
        }
    }
    /// Select only an actual compiled Face intent action; never an arbitrary ID.
    pub fn next_act(&mut self) -> Result<Option<Value>> {
        if self.gate.as_ref().is_some_and(|gate| !gate.is_open()) {
            return Ok(None);
        }
        self.require_role(BrowserRouterRole::Origin)?;
        let service = self.service.clone();
        let mut runtime = service.lock().map_err(|_| "unavailable")?;
        let now = runtime.supervised_clock_mapping()?.0;
        let id = loop {
            let id = self.pending_id(&runtime, &["intent.request", "intent.cancel"]);
            let Some(id) = id else {
                return Ok(None);
            };
            if !runtime.release_expired_hold(&id, now)? {
                break id;
            }
            self.sent.insert(id);
        };
        let prepared = runtime.prepare_dispatch(&self.session, &id, now);
        let Some(bytes) = super::taint_gate::held(prepared)? else {
            return Ok(None);
        };
        let message: Value = coglet_types::decode_profile(&bytes)?
            .deserialized()
            .map_err(|e| format!("invalid act: {e}"))?;
        if message["type"] != "act" {
            return Err("permission_denied".into());
        }
        drop(runtime);
        self.sent.insert(id);
        Ok(Some(message["body"].clone()))
    }
    /// Actual compiled consumer completion under the existing browser custody
    /// preparation guard; not a caller-supplied report or generic dispatch.
    pub fn next_completion(
        &mut self,
        registration: &BrowserRegistration,
        browser: &SurfaceSession,
    ) -> Result<Option<Value>> {
        if self.gate.as_ref().is_some_and(|gate| !gate.is_open()) {
            return Ok(None);
        }
        self.require_role(BrowserRouterRole::Executor)?;
        let mut runtime = self.runtime()?;
        let now = runtime.supervised_clock_mapping()?.0;
        let id = self.pending_id(&runtime, &["intent.complete"]);
        let Some(id) = id else {
            return Ok(None);
        };
        let request = runtime.state.runtime.pending_actions[&id]["args"]["request"]
            .as_str()
            .ok_or("invalid request")?
            .to_owned();
        let token = runtime.prepare_browser_work_dispatch(
            registration,
            &self.session,
            browser,
            &request,
            &id,
            now,
        )?;
        let message: Value = coglet_types::decode_profile(&token.bytes[4..])?
            .deserialized()
            .map_err(|e| format!("invalid completion: {e}"))?;
        drop(runtime);
        self.sent.insert(id);
        Ok(Some(message["body"].clone()))
    }
    /// Metadata-only selector. It does not reserve or publish an effect. The
    /// Store must prepare and poll the original ID under current writer custody.
    pub fn pending_effect(&self, request: &str) -> Result<Option<String>> {
        self.require_role(BrowserRouterRole::Executor)?;
        let runtime = self.runtime()?;
        let work = runtime
            .state
            .browser_custody
            .work
            .get(request)
            .ok_or("unavailable")?;
        let id = runtime.state.dispatch_order.iter().find(|id| {
            !runtime.state.dispatches.contains_key(*id)
                && runtime
                    .state
                    .runtime
                    .pending_actions
                    .get(*id)
                    .is_some_and(|a| {
                        matches!(
                            a["capability"].as_str(),
                            Some("browser.open" | "browser.keep")
                        ) && a["correlation_id"] == work.correlation
                            && a["deadline"] == work.request["deadline"]
                    })
        });
        Ok(id.cloned())
    }
    fn require_role(&self, role: BrowserRouterRole) -> Result<()> {
        if self.role != role || self.closed {
            return Err("permission_denied".into());
        }
        Ok(())
    }
    fn runtime(&self) -> Result<std::sync::MutexGuard<'_, RuntimeService>> {
        self.service.lock().map_err(|_| "unavailable".into())
    }
    fn pending_id(&self, runtime: &RuntimeService, operations: &[&str]) -> Option<String> {
        let state = &runtime.state;
        state
            .dispatch_order
            .iter()
            .find(|id| {
                !self.sent.contains(*id)
                    && state.runtime.pending_actions.get(*id).is_some_and(|a| {
                        a["capability"]
                            .as_str()
                            .is_some_and(|op| operations.contains(&op))
                    })
            })
            .cloned()
    }
    pub fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            self.session.disconnect();
        }
    }
}
impl Drop for BrowserRouterSession {
    fn drop(&mut self) {
        self.close();
    }
}
