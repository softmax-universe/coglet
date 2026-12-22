//! Trusted-local router embedding over the receiving runtime's Authority file.
//! No RPC, credential transport, remote database access or new grant method.
use crate::{
    Call, Completion, Provider, Result,
    driver::Receiver,
    http::{HttpConfig, HttpProvider, SecretStore},
    inference_lease::{
        Attribution, Clock, HostProvider, InferenceTransport, LeaseController, LeaseManager,
    },
};
use coglet_proto::authority::{Authority, Grant, Scope};
use serde_json::Value;
use std::sync::Arc;

/// Pins loaded by the local administrator from the SAME configuration as the
/// receiving DeviceHandler. Possessing these pins does not authenticate a caller.
#[derive(Clone)]
pub struct RuntimePins {
    pub hub: String,
    pub device: String,
    pub coglet: String,
    pub scope: Scope,
    pub grant_generation: u64,
    pub delegation_generation: u64,
}

/// Current ABI permission intersects the immutable local operations policy with
/// current enrollment, exact inbox actor/ticket grant and signed delegation.
/// `llm.complete` is NOT a proto grant method. Current `hub.inbox` authority is
/// an additional fail-closed prerequisite for spending, not an invented alias.
/// Requires local access to the receiver Authority; not a remote deployment API.
#[derive(Clone)]
pub struct RuntimeAuthority {
    authority: Authority,
    pins: RuntimePins,
    grants: Value,
    clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    require_confirmation: bool,
}
impl RuntimeAuthority {
    pub fn new(
        authority: Authority,
        pins: RuntimePins,
        grants: Value,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Result<Self> {
        let this = Self {
            authority,
            pins,
            grants,
            clock,
            require_confirmation: false,
        };
        this.local_policy(&this.pins.coglet)?;
        Ok(this)
    }
    /// Require the ordinary receipt and read grants used by a confirming host.
    /// This only tightens the trusted-local adapter; it grants no remote authority.
    pub fn requiring_confirmation(mut self) -> Self {
        self.require_confirmation = true;
        self
    }
    fn local_policy(&self, coglet: &str) -> Result<()> {
        if coglet != self.pins.coglet
            || self.grants["coglet"] != coglet
            || !self.grants["operations"].as_array().is_some_and(|ops| {
                ops.iter()
                    .any(|op| op.as_str().is_some_and(crate::is_llm_capability))
            })
        {
            return Err("permission_denied".into());
        }
        Ok(())
    }
    fn local_policy_for(&self, coglet: &str, capability: &str) -> Result<()> {
        if coglet != self.pins.coglet
            || self.grants["coglet"] != coglet
            || !crate::is_llm_capability(capability)
            || !self.grants["operations"]
                .as_array()
                .is_some_and(|ops| ops.iter().any(|op| op == capability))
        {
            return Err("permission_denied".into());
        }
        Ok(())
    }
    fn check_method(&self, coglet: &str, method: &str) -> Result<()> {
        let hub = self.pins.hub.parse().map_err(|_| "permission_denied")?;
        let device = self.pins.device.parse().map_err(|_| "permission_denied")?;
        let grant = Grant {
            method: method.into(),
            target: Some(coglet.into()),
            expires: 0,
            generation: self.pins.grant_generation,
        };
        self.authority.runtime_boundary(
            hub,
            device,
            coglet,
            &self.pins.scope,
            &grant,
            self.pins.delegation_generation,
            None,
            || (self.clock)(),
            |_, recheck| recheck().map(|_| ()),
        )
    }
    fn authorize_boundary(&self, coglet: &str) -> Result<()> {
        if self.require_confirmation {
            // Each check acquires its own current writer-fenced SQL snapshot;
            // this is not an authority lease held across transport I/O.
            self.check_method(coglet, "manage.read")?;
            self.check_method(coglet, "hub.receipt")?;
        }
        self.check_method(coglet, "hub.inbox")
    }
    /// Reads current SQL under its writer fence on EVERY call. No lease is cached
    /// across secret lookup, network wait, receiver append or process restart.
    /// Enforces `llm.complete` policy so legacy callers never accept `llm.chat`-only grants.
    pub fn authorize(&self, coglet: &str) -> Result<()> {
        self.local_policy_for(coglet, "llm.complete")?;
        self.authorize_boundary(coglet)
    }
    /// Worker-level acquisition boundary check: verifies at least one configured
    /// LLM capability (`llm.complete` or `llm.chat`) plus current SQL `hub.inbox`
    /// (and confirmation `manage.read`/`hub.receipt`) authority. Per-request
    /// dispatch/bind/delivery still enforces exact capability isolation via
    /// [`Self::authorize_capability`].
    pub fn authorize_worker(&self, coglet: &str) -> Result<()> {
        self.local_policy(coglet)?;
        self.authorize_boundary(coglet)
    }
    /// Exact per-capability authorization (`llm.complete` or `llm.chat`, ADR-0055).
    pub fn authorize_capability(&self, coglet: &str, capability: &str) -> Result<()> {
        self.local_policy_for(coglet, capability)?;
        self.authorize_boundary(coglet)
    }
    pub fn receiver<R: Receiver>(&self, inner: R) -> AuthorizedReceiver<R> {
        AuthorizedReceiver {
            authority: self.clone(),
            inner,
        }
    }
    /// Only a literal-loopback subscription pool, with no direct-provider fallback.
    /// The HttpProvider retains HTTPS/general adapters separately for other hosts.
    pub fn pool<S: SecretStore>(
        &self,
        config: HttpConfig,
        secrets: S,
        provider: String,
    ) -> Result<AuthorizedPool<S>> {
        config.validate_loopback()?;
        if provider.is_empty() {
            return Err("subscription pool must be literal loopback".into());
        }
        Ok(AuthorizedPool {
            authority: self.clone(),
            inner: HttpProvider::new(config, secrets)?,
            provider,
        })
    }
    /// Same literal-loopback pool, but dispatched through the shared memory-only
    /// lease and a mandatory four-label attribution envelope. Every SQL/embedder
    /// authority check of [`AuthorizedPool`] is preserved before and after the
    /// blocking lease/secret lookup.
    pub fn leased_pool<'a, C, S, K, T>(
        &self,
        config: &HttpConfig,
        leases: &'a LeaseManager<C, S, K>,
        attribution: Attribution,
        transport: T,
        provider: String,
    ) -> Result<AuthorizedLeasedPool<'a, C, S, K, T>> {
        let ceiling = config.validate_loopback()?;
        if provider.is_empty() {
            return Err("subscription pool must be literal loopback".into());
        }
        Ok(AuthorizedLeasedPool {
            authority: self.clone(),
            inner: HostProvider::new(leases, attribution, transport),
            provider,
            ceiling,
        })
    }
}

fn call_capability(call: &Call) -> &str {
    match call.request.get("capability") {
        None => "llm.complete",
        Some(v) => v.as_str().unwrap_or(""),
    }
}

pub struct AuthorizedLeasedPool<'a, C, S, K, T> {
    authority: RuntimeAuthority,
    inner: HostProvider<'a, C, S, K, T>,
    provider: String,
    ceiling: i64,
}
impl<C, S, K, T: InferenceTransport> AuthorizedLeasedPool<'_, C, S, K, T> {
    pub fn take_timings(&mut self) -> Option<crate::http::Timings> {
        self.inner.take_timings()
    }
    pub fn required_ceiling(&self) -> i64 {
        self.ceiling
    }
}
impl<C: LeaseController, S: SecretStore + Send, K: Clock, T: InferenceTransport>
    AuthorizedLeasedPool<'_, C, S, K, T>
{
    /// See [`AuthorizedPool::complete_checked`]; the lease lookup is inside the
    /// second fence, which runs immediately before the attributed send.
    pub fn complete_checked(
        &mut self,
        call: &Call,
        mut guard: impl FnMut() -> Result<()>,
    ) -> Result<Completion> {
        if call.provider != self.provider {
            return Err("unsupported pool route".into());
        }
        let authority = &self.authority;
        let cap = call_capability(call);
        let mut fence = || {
            guard()?;
            authority.authorize_capability(&call.coglet, cap)
        };
        fence().map_err(|_| "permission_denied".to_owned())?;
        self.inner.complete_checked(call, fence)
    }
}
impl<C: LeaseController, S: SecretStore + Send, K: Clock, T: InferenceTransport> Provider
    for AuthorizedLeasedPool<'_, C, S, K, T>
{
    fn complete(&mut self, call: &Call) -> Result<Completion> {
        self.complete_checked(call, || Ok(()))
    }
    fn complete_scoped(
        &mut self,
        call: &Call,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Completion> {
        self.complete_checked(call, check)
    }
}

/// The wrapped transport must authenticate the configured router and enforce
/// its own current receiver boundary. Neither a SQL check nor this wrapper makes
/// an arbitrary transport authenticated. The actual runtime allocates the line.
pub struct AuthorizedReceiver<R> {
    authority: RuntimeAuthority,
    pub inner: R,
}
impl<R: Receiver> Receiver for AuthorizedReceiver<R> {
    fn authorize(&mut self, coglet: &str) -> Result<()> {
        self.authority
            .authorize_capability(coglet, "llm.complete")?;
        self.inner.authorize(coglet)
    }
    fn authorize_capability(&mut self, coglet: &str, capability: &str) -> Result<()> {
        self.authority.authorize_capability(coglet, capability)?;
        self.inner.authorize_capability(coglet, capability)
    }
    fn deliver(&mut self, message: &Value) -> Result<()> {
        self.authority.local_policy(&self.authority.pins.coglet)?;
        self.authority
            .authorize_boundary(&self.authority.pins.coglet)?;
        if message["sender"] != self.authority.pins.scope.actor {
            return Err("permission_denied".into());
        }
        self.inner.deliver(message)
    }
    fn inbox_line(&mut self, id: &str) -> Result<Option<Vec<u8>>> {
        self.authority.local_policy(&self.authority.pins.coglet)?;
        self.authority
            .authorize_boundary(&self.authority.pins.coglet)?;
        self.authority
            .check_method(&self.authority.pins.coglet, "manage.read")?;
        self.inner.inbox_line(id)
    }
}

pub struct AuthorizedPool<S> {
    authority: RuntimeAuthority,
    inner: HttpProvider<S>,
    provider: String,
}
impl<S: SecretStore> AuthorizedPool<S> {
    pub fn take_timings(&mut self) -> Option<crate::http::Timings> {
        self.inner.take_timings()
    }
    pub fn required_ceiling(&self) -> i64 {
        self.inner.required_ceiling()
    }
    /// Intersect current runtime authority with an embedder-owned live transport
    /// or process fence before secret access AND after that blocking lookup.
    /// The guard cannot grant permission. Sample SQL authority after the guard,
    /// which may itself block; neither lock is held across HTTP I/O. A denial
    /// remains uncertain after claim and cannot manufacture a provider receipt.
    pub fn complete_checked(
        &mut self,
        call: &Call,
        mut guard: impl FnMut() -> Result<()>,
    ) -> Result<Completion> {
        if call.provider != self.provider {
            return Err("unsupported pool route".into());
        }
        let authority = &self.authority;
        let cap = call_capability(call);
        self.inner.complete_checked(call, || {
            guard()?;
            authority.authorize_capability(&call.coglet, cap)
        })
    }
}
impl<S: SecretStore> Provider for AuthorizedPool<S> {
    fn complete(&mut self, call: &Call) -> Result<Completion> {
        self.complete_checked(call, || Ok(()))
    }
    fn complete_scoped(
        &mut self,
        call: &Call,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Completion> {
        self.complete_checked(call, check)
    }
}
