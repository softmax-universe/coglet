//! Trusted local registration authentication; no wire or guest constructor.
use super::*;
use crate::browser_work::{BrowserBinding, BrowserRegistration};

impl DeviceHandler {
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
                "manage.start",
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
                "manage.start",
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
