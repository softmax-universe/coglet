//! Current DeviceHandler authority composed at the original native final writer.
use super::*;
use crate::browser_work::{BrowserProviderAttempt, BrowserProviderWriter};
use std::task::{Context, Poll};

impl DeviceHandler {
    /// One final native provider poll under BOTH exact owner/executor signed
    /// delegation guards and original runtime owners. Pending releases all
    /// custody; readiness never retains an authorization. No caller clock or
    /// caller-chosen registration is accepted. This is trusted-local, not RPC.
    pub fn poll_native_browser_provider_result(
        &self,
        owner: &str,
        speech: &crate::SurfaceSession,
        attempt: &mut BrowserProviderAttempt,
        writer: &mut crate::NativeBrowserProviderWriter<'_>,
        cx: &mut Context<'_>,
    ) -> Result<Poll<std::io::Result<bool>>> {
        let result = (|| {
            let owner_pin = self.pin(owner)?;
            let service = self.share_service(owner).ok_or("permission_denied")?;
            let (actual_owner, identity) = service
                .lock()
                .map_err(|_| "permission_denied")?
                .browser_provider_owner_guard(attempt)?;
            let executor = &identity.origin.binding.browser_executor;
            if owner != actual_owner || owner == executor {
                return Err("permission_denied".into());
            }
            let executor_pin = self.pin(executor)?;
            let receiver = self.share_service(executor).ok_or("permission_denied")?;
            if Arc::ptr_eq(&service, &receiver) {
                return Err("permission_denied".into());
            }
            self.inner.authority.browser_delegation_boundary(
                self.inner.config.hub,
                self.inner.config.device,
                [
                    (owner, owner_pin.delegation_generation),
                    (executor, executor_pin.delegation_generation),
                ],
                self.clock_fn(),
                |recheck| {
                    let mut origin = service.lock().map_err(|_| "permission_denied")?;
                    let consumer = receiver.lock().map_err(|_| "permission_denied")?;
                    if origin.browser_provider_owner_guard(attempt)?
                        != (actual_owner.clone(), identity.clone())
                    {
                        return Err("permission_denied".into());
                    }
                    let public_failure = attempt.public_failure;
                    let gate = |_origin_now| {
                        recheck()?;
                        self.require_kill_clear()?;
                        if !public_failure {
                            let pin = consumer.browser_provider_executor_guard(&identity)?;
                            if pin.delegation_generation != executor_pin.delegation_generation
                                || pin.router != self.inner.config.hub.to_string()
                                || pin.device != self.inner.config.device.to_string()
                            {
                                return Err("permission_denied".into());
                            }
                        }
                        self.require_kill_clear()?;
                        recheck().map(|_| ())
                    };
                    let now = origin.supervised_clock_mapping()?.0;
                    gate(now)?;
                    origin.poll_browser_provider_result_with_boundary(
                        speech,
                        attempt,
                        writer,
                        now,
                        cx,
                        Some(&gate),
                    )
                },
            )
        })();
        if result.is_err() {
            attempt.abandoned = true;
            writer.abort();
        }
        result
    }
}
