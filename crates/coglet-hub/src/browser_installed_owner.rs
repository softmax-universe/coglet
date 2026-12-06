//! Explicit construction of the finite installed router from one loaded device.
//!
//! The supervisor supplies existing independent Authority witnesses and the
//! original browser session, attached only AFTER native publisher authentication,
//! actual browser opt-in enrollment and bearer verification. This module neither
//! establishes that native proof nor installs/starts guests, grants consent,
//! selects a clock origin, or enables the default RuntimeHost browser path.
use crate::browser_installed_router::BrowserInstalledRouter;
use crate::memory_boundary::Witness;
use crate::{Error, Result, Store};
use coglet_runtime::DeviceHandler;
use coglet_runtime::browser_work::{BrowserBinding, BrowserRouterRole};
use coglet_runtime::socket::BrowserWorkAdapterSession;
use std::sync::Arc;
use std::time::Duration;

/// Attach both intent owners through the SAME production DeviceHandler, then
/// transfer them and the original browser channel to the bounded router.
///
/// No caller-created registration or separate origin/executor handler is
/// accepted. Authentication uses the installed signing key, current delegation,
/// reviewed Wasm and managed code history. The two already-running services must
/// have established the same retained native epoch via the existing explicit
/// startup selection; this function never repairs or infers clock continuity.
///
/// Each attachment burns its original-owner claim, including on partial failure.
/// Failure is terminal for these supplied sessions; do not retry with replacement
/// channels. Store validates both signed witnesses against its current Authority
/// transaction before pinning the pair. Neither attachment nor pinning supplies
/// private execution/disclosure authority or native browser operation grants.
/// The caller must still qualify the typed actuator/provider/lifecycle bridge;
/// successful construction is NOT qualification or browser-work activation.
#[allow(clippy::too_many_arguments)]
pub async fn open(
    store: Store,
    handler: &DeviceHandler,
    household: &str,
    binding: &BrowserBinding,
    browser: BrowserWorkAdapterSession,
    origin_witness: Witness,
    executor_witness: Witness,
    lifetime: Duration,
) -> Result<BrowserInstalledRouter> {
    // Refuse obvious mismatches before consuming either one-shot intent claim.
    if !binding.valid()
        || lifetime.is_zero()
        || lifetime > Duration::from_secs(30)
        || origin_witness.target == executor_witness.target
        || executor_witness.target != binding.browser_executor
        || origin_witness.hub != executor_witness.hub
        || origin_witness.device != executor_witness.device
        || browser.session().surface() != binding.browser_adapter
    {
        return Err(Error::Denied);
    }
    let registration = handler
        .authenticate_browser_registration(binding)
        .await
        .map_err(|_| Error::Denied)?;
    if registration.router() != executor_witness.hub.to_string()
        || registration.device() != executor_witness.device.to_string()
    {
        return Err(Error::Denied);
    }
    let origin_service = handler
        .share_service(&origin_witness.target)
        .ok_or(Error::Unavailable)?;
    let executor_service = handler
        .share_service(&executor_witness.target)
        .ok_or(Error::Unavailable)?;
    if Arc::ptr_eq(&origin_service, &executor_service)
        || !browser.session().belongs_to_service(&executor_service)
    {
        return Err(Error::Denied);
    }
    handler
        .verify_browser_clock_origin(&origin_witness.target, binding)
        .await
        .map_err(|_| Error::Denied)?;
    let origin = handler
        .attach_browser_work_router(&origin_witness.target, binding, BrowserRouterRole::Origin)
        .await
        .map_err(|_| Error::Denied)?;
    let executor = handler
        .attach_browser_work_router(
            &executor_witness.target,
            binding,
            BrowserRouterRole::Executor,
        )
        .await
        .map_err(|_| Error::Denied)?;
    // open revalidates exact service ownership and native epoch after attachment,
    // atomically authenticates/pins both witnesses and negotiates the two intent
    // surfaces. No request, action ID, callback or private payload enters here.
    BrowserInstalledRouter::open(
        store,
        handler,
        household,
        origin,
        executor,
        browser,
        registration,
        origin_witness,
        executor_witness,
        lifetime,
    )
    .await
}
