//! Trusted-local original managed target admission, never an RPC or JSON proof.
use super::*;
use crate::{WorkRetirementBinding, WorkRetirementReceipt};

/// Authenticated original managed history under continuous canonical WAL flock.
/// Not serializable or caller-constructible; no Store authority is implied.
pub struct WorkRetirementAdmission {
    service: Mutex<RuntimeService>,
    router: String,
    device: String,
}

impl WorkRetirementAdmission {
    /// Authenticated canonical custodian, available before any WAL append.
    pub fn custodian(&self) -> (&str, &str) {
        (&self.router, &self.device)
    }

    /// Compose Store-derived original Work custody with authenticated native
    /// install custody. This is binding DATA, not proof or authorization. The
    /// Store must recheck its original row and current authority under its writer.
    pub fn bind_original_work(
        &self,
        request: Value,
        link: Value,
        witness_digest: String,
        local_deadline: u64,
    ) -> Result<WorkRetirementBinding> {
        let service = self.service.lock().map_err(|_| "unavailable")?;
        service.bind_original_work(request, link, witness_digest, local_deadline)
    }
}

impl DeviceHandler {
    /// Open and authenticate without starting any recovery driver or guest.
    /// Artifact authentication precedes the caller's Store writer transaction;
    /// the owned original WAL flock is never released between these phases.
    pub async fn admit_original_work_retirement(
        &self,
        target: &str,
    ) -> Result<WorkRetirementAdmission> {
        if !self.inner.offline_recovery {
            return Err("Work retirement requires an offline recovery handler".into());
        }
        let path = self.wal(target);
        let store = DurableStore::open_work_retirement(&path)?;
        let state = store.state().ok_or("incomplete original Work WAL")?;
        self.verify_install_identity(target, &state["managed"]["identity"])?;
        let setup = state
            .pointer("/completed_segments/0/initial_setup")
            .or_else(|| state.pointer("/runtime/initial_setup"))
            .ok_or("missing original setup")?
            .clone();
        self.check_setup_profile(target, &setup)?;
        let service = RuntimeService::from_work_retirement_store(
            &path,
            store,
            &setup,
            QUEUE,
            self.pin(target)?.extension_catalog()?,
            self.gateway_policy(target)?,
        )?;
        self.check_gateway_policy(target, &service)?;
        let identity = service
            .managed_identity()
            .ok_or("unmanaged original Work WAL")?;
        if identity["config"]["grants"] != *self.effective_grants(target)? {
            return Err("original Work target grants differ from configuration".into());
        }
        let history = service.managed_code_history()?;
        // A valid signature on identity alone does not authenticate retained
        // manifest/code bytes. Authenticate every predecessor against artifacts.
        let authenticated = self.authenticate_code_history(target, &history).await?;
        service.managed_verify_code(&authenticated)?;
        Ok(WorkRetirementAdmission {
            service: Mutex::new(service),
            router: self.inner.config.hub.to_string(),
            device: self.inner.config.device.to_string(),
        })
    }

    /// Caller holds the sole Store writer and authorizes BOTH the exact original
    /// Work Witness/link and separate current local operator before entry.
    /// `install=false` is lookup-only. Callback retains the original WAL owner.
    pub fn with_original_work_retirement<T>(
        &self,
        admission: &WorkRetirementAdmission,
        binding: &WorkRetirementBinding,
        install: bool,
        finish: impl FnOnce(WorkRetirementReceipt<'_>) -> Result<T>,
    ) -> Result<T> {
        if admission.router != self.inner.config.hub.to_string()
            || admission.device != self.inner.config.device.to_string()
            || !self.inner.offline_recovery
        {
            return Err("foreign original Work admission".into());
        }
        let mut service = admission.service.lock().map_err(|_| "unavailable")?;
        if install {
            service.retire_unentered_work(binding.clone())?;
        }
        let receipt = service.work_retirement_receipt(
            binding.request["request"]
                .as_str()
                .ok_or("missing request")?,
        )?;
        if receipt.binding() != binding {
            return Err("original Work barrier differs from retained Store binding".into());
        }
        finish(receipt.admit(admission.router.clone(), admission.device.clone()))
    }
}
