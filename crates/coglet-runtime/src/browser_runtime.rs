//! Registration-to-live-runtime comparison, never a guest-supplied attestation.
use super::*;
use crate::browser_work::BrowserRegistration;
impl RuntimeService {
    /// Verify this is still the exact authenticated installed code observation.
    /// DeviceHandler must separately recheck current key delegation. This does
    /// not confer grants, disclosure, enrollment, or an execution lease.
    pub fn check_browser_registration(&self, registration: &BrowserRegistration) -> Result<()> {
        let b = registration.binding();
        let (files, revision, generation) = self.managed_patch_basis()?;
        if self.code_pending()
            || !b.valid()
            || self.state.runtime.manifest["id"] != b.browser_executor
            || revision != registration.revision()
            || generation != registration.code_generation()
            || digest(&crate::cbor(&self.managed_code_history()?)?) != registration.history_digest
            || digest(
                &hex::decode(files.get("bin/step.wasm").ok_or("missing executable")?)
                    .map_err(|_| "invalid executable")?,
            ) != b.wasm_sha256
        {
            return Err("permission_denied: stale browser registration".into());
        }
        Ok(())
    }
}
