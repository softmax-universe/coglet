//! Trusted local registration authentication; no wire or guest constructor.
use super::*;
use crate::browser_work::{BrowserBinding, BrowserRegistration};

#[derive(PartialEq, Eq)]
pub(super) struct BrowserClockOrigin {
    owner: String,
    binding: BrowserBinding,
    pub(super) epoch: crate::execution::BrowserClockEpoch,
}

impl DeviceHandler {
    /// Separate in-process intent adapter for this exact signed composition.
    /// Does not replace the browser channel, speech source, or supply any grant.
    pub async fn attach_browser_work_router(
        &self,
        owner: &str,
        binding: &BrowserBinding,
        role: crate::browser_work::BrowserRouterRole,
    ) -> Result<crate::browser_work::BrowserRouterSession> {
        if self.inner.browser_clock_binding.as_ref() != Some(binding) {
            return Err("unavailable: installed browser composition not selected".into());
        }
        let registration = self.authenticate_browser_registration(binding).await?;
        let pin = self.pin(owner)?;
        self.inner
            .authority
            .authorize_delegation(
                self.inner.config.hub,
                self.inner.config.device,
                owner,
                "hub.start",
                self.clock_fn(),
                pin.delegation_generation,
            )
            .map_err(|_| "permission_denied: router delegation")?;
        let service = self.share_service(owner).ok_or("unavailable")?;
        let history = service
            .lock()
            .map_err(|_| "unavailable")?
            .managed_code_history()?;
        let setup = self.authenticate_code_history(owner, &history).await?;
        {
            let runtime = service.lock().map_err(|_| "unavailable")?;
            if runtime.code_pending() || runtime.managed_code_history()? != history {
                return Err("unavailable: router code changing".into());
            }
            runtime.managed_verify_code(&setup)?;
        }
        self.require_kill_clear()?;
        // One in-process intent owner per actual runtime incarnation. Burn the
        // claim on partial failure; never create competing source sessions.
        if !self
            .inner
            .adapter_started
            .lock()
            .map_err(|_| "unavailable")?
            .insert(format!("browser-intent:{owner}"))
        {
            return Err("permission_denied: original browser router already claimed".into());
        }
        let gate = self.inner.gates.get(owner).cloned();
        if self.inner.config.profile.is_some() && gate.is_none() {
            return Err("unavailable: browser router output gate missing".into());
        }
        crate::browser_work::BrowserRouterSession::attach(service, owner, &registration, role, gate)
    }

    /// Transfer ONE original native-authenticated browser stream to its finite
    /// installed host owner. The caller MUST first verify native peer signing,
    /// real browser opt-in enrollment and bearer authentication; UID alone is
    /// not that proof. No RPC, generated key, enrollment, operation or private
    /// consent is supplied here. Attachment cannot be replaced/reconnected.
    #[cfg(unix)]
    pub async fn attach_browser_work_stream(
        &self,
        owner: &str,
        binding: &BrowserBinding,
        stream: std::os::unix::net::UnixStream,
        lifetime: std::time::Duration,
    ) -> Result<crate::socket::BrowserWorkAdapterSession> {
        if self.inner.browser_clock_binding.as_ref() != Some(binding) {
            return Err("unavailable: installed browser channel not selected".into());
        }
        self.verify_browser_clock_origin(owner, binding).await?;
        let registration = self.authenticate_browser_registration(binding).await?;
        let (adapter, surface) = self
            .inner
            .adapters
            .get(&binding.browser_executor)
            .ok_or("unavailable: installed browser adapter missing")?;
        let service = self
            .share_service(&binding.browser_executor)
            .ok_or("unavailable")?;
        {
            let mut locked = service.lock().map_err(|_| "unavailable")?;
            locked.check_browser_registration(&registration)?;
            // Sticky containment BEFORE any browser private receipt can arrive.
            // This creates no execution or disclosure consent.
            locked.install_browser_work_boundary(&registration)?;
        }
        let gate = self.inner.gates.get(&binding.browser_executor).cloned();
        if self.inner.config.profile.is_some() && gate.is_none() {
            return Err("unavailable: browser output gate missing".into());
        }
        self.require_kill_clear()?;
        let mut started = self
            .inner
            .adapter_started
            .lock()
            .map_err(|_| "unavailable")?;
        if !started.insert(binding.browser_executor.clone()) {
            return Err("permission_denied: original browser channel already claimed".into());
        }
        // Burn the claim even on a partial/uncertain attachment failure. A fresh
        // process still has to honor the retained runtime recovery fences.
        crate::socket::BrowserWorkAdapterSession::from_authenticated_stream(
            stream,
            surface.clone(),
            service,
            adapter.uid,
            gate,
            lifetime,
        )
    }

    /// Explicit trusted-local opt-in for a signed installed consumer's NEXT
    /// authorized start. Selection writes no runtime WAL, starts no guest and
    /// grants no operation/private authority. Existing incompatible anchors are
    /// NEVER rewritten; the authorized start refuses them. Call before starting
    /// a pristine consumer. The source must already be managed/running with a
    /// healthy durable native epoch. No caller clock pair or remote API exists.
    pub async fn select_browser_clock_origin(
        &self,
        owner: &str,
        binding: &BrowserBinding,
    ) -> Result<()> {
        if owner == binding.browser_executor {
            return Err("invalid_argument: distinct browser clock owners required".into());
        }
        self.pin(owner)?;
        if self
            .inner
            .browser_clock_binding
            .as_ref()
            .is_some_and(|b| b != binding)
        {
            return Err("permission_denied: browser startup binding mismatch".into());
        }
        self.authenticate_browser_registration(binding).await?;
        let source = self
            .share_service(owner)
            .ok_or("unavailable: browser origin not running")?;
        let epoch = {
            let source = source.lock().map_err(|_| "unavailable")?;
            if source.managed_identity().is_none() || source.managed_status()["state"] != "running"
            {
                return Err("unavailable: browser origin not running".into());
            }
            source.browser_clock_epoch()?
        };
        let target = self
            .share_service(&binding.browser_executor)
            .ok_or("unavailable")?;
        let target = target.lock().map_err(|_| "unavailable")?;
        // Running targets may only select their exact already-retained epoch.
        // An idle installed target is checked again at its authorized start.
        if target.managed_status()["state"] == "running" && target.browser_clock_epoch()? != epoch {
            return Err("unavailable: incompatible browser runtime clock epoch".into());
        }
        let selected = BrowserClockOrigin {
            owner: owner.into(),
            binding: binding.clone(),
            epoch,
        };
        self.require_kill_clear()?;
        let mut origins = self
            .inner
            .browser_clock_origins
            .lock()
            .map_err(|_| "unavailable")?;
        if let Some(old) = origins.get(&binding.browser_executor) {
            if old != &selected {
                return Err("permission_denied: browser clock selection cannot be replaced".into());
            }
        } else {
            origins.insert(binding.browser_executor.clone(), selected);
        }
        drop(origins);
        drop(target);
        // Recovery may expose only a running target with matching retained epoch.
        self.start_adapter(&binding.browser_executor);
        Ok(())
    }

    /// Revalidate actual established epochs after start/recovery, before using
    /// zero-offset WorkLinks. A previous selection or same-host label is NOT
    /// proof. Both services retain and sample their OWN native clock anchors.
    /// This is continuity metadata only, never permission or a current work lease.
    pub async fn verify_browser_clock_origin(
        &self,
        owner: &str,
        binding: &BrowserBinding,
    ) -> Result<()> {
        if owner == binding.browser_executor {
            return Err("permission_denied".into());
        }
        self.pin(owner)?;
        if self
            .inner
            .browser_clock_binding
            .as_ref()
            .is_some_and(|b| b != binding)
        {
            return Err("permission_denied: browser startup binding mismatch".into());
        }
        self.authenticate_browser_registration(binding).await?;
        let source = self.share_service(owner).ok_or("unavailable")?;
        let epoch = {
            let source = source.lock().map_err(|_| "unavailable")?;
            if source.managed_identity().is_none() || source.managed_status()["state"] != "running"
            {
                return Err("unavailable: browser origin not running".into());
            }
            source.browser_clock_epoch()?
        };
        let target = self
            .share_service(&binding.browser_executor)
            .ok_or("unavailable")?;
        let target = target.lock().map_err(|_| "unavailable")?;
        if target.managed_status()["state"] != "running" {
            return Err("unavailable: browser consumer not running".into());
        }
        if target.browser_clock_epoch()? != epoch {
            return Err("unavailable: incompatible browser runtime clock epoch".into());
        }
        self.require_kill_clear()
    }

    /// Observe exact key-backed delegation and authenticated installed artifact.
    /// Does not register a bridge or activate browser execution. Call again to
    /// recheck current code/delegation before each admission/publication boundary.
    pub async fn authenticate_browser_registration(
        &self,
        binding: &BrowserBinding,
    ) -> Result<BrowserRegistration> {
        if !binding.valid() {
            return Err("invalid_argument: browser binding".into());
        }
        self.require_kill_clear()?;
        let target = &binding.browser_executor;
        let pin = self.pin(target)?;
        // This verifies the actual coglet signing key, exact hub/device and the
        // current locally approved delegation, not a role-name-derived identity.
        self.inner
            .authority
            .authorize_delegation(
                self.inner.config.hub,
                self.inner.config.device,
                target,
                "hub.start",
                self.clock_fn(),
                pin.delegation_generation,
            )
            .map_err(|_| "permission_denied: browser delegation")?;
        let (_, setup, _) = self
            .recover_setup(target)
            .await?
            .ok_or("unavailable: browser consumer not installed")?;
        let executable = setup
            .pointer("/initial_files/~1code~1bin~1step.wasm")
            .and_then(Value::as_str)
            .ok_or("unavailable: browser executable missing")?;
        if digest(&hex::decode(executable).map_err(|_| "unavailable: browser executable invalid")?)
            != binding.wasm_sha256
            || setup["manifest"]["id"] != *target
        {
            return Err("permission_denied: browser artifact mismatch".into());
        }
        let service = self.share_service(target).ok_or("unavailable")?;
        let history = service
            .lock()
            .map_err(|_| "unavailable")?
            .managed_code_history()?;
        let authenticated = self.authenticate_code_history(target, &history).await?;
        let locked = service.lock().map_err(|_| "unavailable")?;
        if locked.code_pending() || locked.managed_code_history()? != history {
            return Err("unavailable: browser code changing".into());
        }
        if authenticated != setup {
            return Err("unavailable: browser code changed".into());
        }
        locked.managed_verify_code(&authenticated)?;
        let (_, revision, generation) = locked.managed_patch_basis()?;
        let history_digest = digest(&crate::cbor(&history)?);
        drop(locked);
        self.inner
            .authority
            .authorize_delegation(
                self.inner.config.hub,
                self.inner.config.device,
                target,
                "hub.start",
                self.clock_fn(),
                pin.delegation_generation,
            )
            .map_err(|_| "permission_denied: browser delegation")?;
        self.require_kill_clear()?;
        Ok(BrowserRegistration {
            binding: binding.clone(),
            revision,
            code_generation: generation,
            delegation_generation: pin.delegation_generation,
            history_digest,
            router: self.inner.config.hub.to_string(),
            device: self.inner.config.device.to_string(),
        })
    }
}
