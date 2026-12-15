//! Trusted-local binding to the existing enrolled/pinned transport, no new grants.
use super::*;
use crate::transcript_export::{Export, Slot, TranscriptExportPin};
/// Retain only while serving the enrolled connection. Drop disables future polls.
pub struct TranscriptExportGuard(Slot);
impl Drop for TranscriptExportGuard {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.0.lock()
            && let Some(export) = slot.take()
        {
            export.active.store(false, Ordering::SeqCst);
        }
    }
}
impl DeviceHandler {
    #[cfg(all(
        any(test, feature = "integration-test-support"),
        feature = "native-engine"
    ))]
    pub(crate) fn transcript_export_test_open(
        &self,
        target: &str,
        setup: &Value,
    ) -> Result<Arc<Mutex<RuntimeService>>> {
        self.open_service(target, setup)
    }

    pub fn bind_transcript_export(
        &self,
        session: &coglet_proto::transport::Session,
        pin: Option<TranscriptExportPin>,
    ) -> Result<Option<TranscriptExportGuard>> {
        let Some(pin) = pin else {
            return Ok(None);
        };
        if session.local() != self.inner.config.device
            || session.peer() != self.inner.config.hub
            || pin.local_target == pin.target
            || self.inner.config.targets.contains_key(&pin.target)
            || !pin.source.strip_prefix("surface:").is_some_and(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
            || !pin.target.strip_prefix("coglet:").is_some_and(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
        {
            return Err("permission_denied: transcript export pins".into());
        }
        self.pin(&pin.local_target)?;
        let mut slot = self
            .inner
            .transcript_export
            .lock()
            .map_err(|_| "unavailable")?;
        if slot.is_some() {
            return Err("transcript export already bound".into());
        }
        *slot = Some(Arc::new(Export {
            pin,
            session: session.clone(),
            runtime: tokio::runtime::Handle::try_current().map_err(|_| "unavailable")?,
            flight: Arc::new(tokio::sync::Semaphore::new(1)),
            active: AtomicBool::new(true),
            authority_revision: Mutex::new(0),
        }));
        Ok(Some(TranscriptExportGuard(
            self.inner.transcript_export.clone(),
        )))
    }
}
