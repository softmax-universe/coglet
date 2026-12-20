//! Native entry identity and trusted-local ingress session custody.
use super::*;

impl SurfaceSession {
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn private_ingress_live(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.execution_live.clone()
    }
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn private_ingress_coordinator(
        &self,
    ) -> Result<(std::sync::Arc<std::sync::Mutex<()>>, u64)> {
        let service = self
            .service
            .as_ref()
            .ok_or("permission_denied")?
            .lock()
            .map_err(|_| "unavailable")?;
        Ok((
            service.surface_commit_gate.clone(),
            service.private_ingress_revision(self.surface())?,
        ))
    }
    #[cfg(any(feature = "device", feature = "native-engine"))]
    pub(crate) fn native_entry_binding(&self) -> NativeEntryBinding {
        NativeEntryBinding {
            surface: self.surface().into(),
            epoch: self.epoch,
            live: self.execution_live.clone(),
            gate: self.gate.clone(),
            #[cfg(feature = "native-engine")]
            reconciliation: (!self.closed && self.negotiated)
                .then(|| {
                    self.last_received.checked_add(3_000_000).map(|until| {
                        (
                            self.binding.permitted_coglets.clone(),
                            self.runtime_clock,
                            until,
                        )
                    })
                })
                .flatten(),
            #[cfg(unix)]
            native_mcp: self.native_mcp.clone(),
        }
    }
}
