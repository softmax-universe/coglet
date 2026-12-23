//! Native entry identity and trusted-local ingress session custody.
use super::*;

impl SurfaceSession {
    /// Staged rows that a step still has to consume.
    pub(crate) fn has_staged_inbox(&self) -> bool {
        self.service
            .as_ref()
            .is_some_and(|service| service.lock().is_ok_and(|s| s.has_staged_inbox()))
    }
    /// A full staged inbox empties at the next step. With nothing staged the
    /// frame can never fit, so the refusal stays fatal instead of retrying.
    pub(super) fn awaits_inbox_drain(&self, error: &str) -> bool {
        error == crate::execution::INBOX_FULL && self.has_staged_inbox()
    }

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
