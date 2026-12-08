//! Trusted-local original managed target admission, never an RPC or JSON proof.
use super::*;
use crate::{WorkRetirementBinding, WorkRetirementReceipt};

impl DeviceHandler {
    /// Compose an original native barrier while retaining canonical WAL custody.
    /// The caller must hold the sole Store writer and authorize BOTH the exact
    /// original Work Witness/link and the separate local operator before entry.
    /// `install=false` is lookup-only and never creates a missing barrier.
    /// No listener, adapter, engine or guest is started by this operation.
    pub fn with_original_work_retirement<T>(
        &self,
        binding: &WorkRetirementBinding,
        install: bool,
        finish: impl FnOnce(WorkRetirementReceipt<'_>) -> Result<T>,
    ) -> Result<T> {
        let target = binding.request["executor"]
            .as_str()
            .ok_or("missing executor")?;
        let consume = |service: &mut RuntimeService| {
            self.check_gateway_policy(target, service)?;
            let identity = service
                .managed_identity()
                .ok_or("unmanaged original Work WAL")?;
            self.verify_install_identity(target, identity)?;
            if identity["config"]["grants"] != *self.effective_grants(target)? {
                return Err("original Work target grants differ from configuration".into());
            }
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
            finish(receipt.admit(
                self.inner.config.hub.to_string(),
                self.inner.config.device.to_string(),
            ))
        };
        // A live handler's sole coordinator is already admitted. Locking it
        // preserves the same original flock and excludes every native entry.
        let services = self.inner.services.lock().map_err(|_| "unavailable")?;
        if let Some(shared) = services.get(target) {
            let mut service = shared.lock().map_err(|_| "unavailable")?;
            return consume(&mut service);
        }
        // Hold service-map exclusion through the composition, so background
        // ordinary recovery cannot open/publish a second owner or repair a tail.
        // Never use a path preflight followed by a second WAL open.
        let path = self.wal(target);
        let store = DurableStore::open_work_retirement(&path)?;
        let state = store.state().ok_or("incomplete original Work WAL")?;
        self.verify_install_identity(target, &state["managed"]["identity"])?;
        let setup = state
            .pointer("/runtime/initial_setup")
            .ok_or("missing original setup")?
            .clone();
        self.check_setup_profile(target, &setup)?;
        let mut service = RuntimeService::from_work_retirement_store(
            &path,
            store,
            &setup,
            QUEUE,
            self.pin(target)?.extension_catalog()?,
            self.gateway_policy(target)?,
        )?;
        consume(&mut service)
    }
}
