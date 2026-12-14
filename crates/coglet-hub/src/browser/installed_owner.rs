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
use coglet_runtime::browser_work::{
    BrowserBinding, BrowserRegistration, BrowserRouterRole, BrowserRouterSession,
};
use coglet_runtime::socket::BrowserWorkAdapterSession;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Attach both intent owners through the same production DeviceHandler
/// while servicing SDK control in either installed composition.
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
pub(crate) async fn attach_intent_owners(
    handler: &DeviceHandler,
    binding: &BrowserBinding,
    browser: &mut BrowserWorkAdapterSession,
    origin_witness: &Witness,
    executor_witness: &Witness,
    lifetime: Duration,
) -> Result<(
    BrowserRegistration,
    BrowserRouterSession,
    BrowserRouterSession,
    Instant,
)> {
    // Refuse obvious mismatches before consuming either one-shot intent claim.
    if !binding.valid()
        || lifetime.is_zero()
        || lifetime > Duration::from_micros(crate::browser::LEASE_US)
        || origin_witness.target == executor_witness.target
        || executor_witness.target != binding.browser_executor
        || origin_witness.hub != executor_witness.hub
        || origin_witness.device != executor_witness.device
        || browser.session().surface() != binding.browser_adapter
    {
        return Err(Error::Denied);
    }
    let executor_service = handler
        .share_service(&binding.browser_executor)
        .ok_or(Error::Unavailable)?;
    if !browser.session().belongs_to_service(&executor_service) {
        return Err(Error::Denied);
    }
    let deadline = Instant::now()
        .checked_add(lifetime)
        .ok_or(Error::DeadlineExceeded)?;
    {
        let prepare = async {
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
            if Arc::ptr_eq(&origin_service, &executor_service) {
                return Err(Error::Denied);
            }
            handler
                .verify_browser_clock_origin(&origin_witness.target, binding)
                .await
                .map_err(|_| Error::Denied)?;
            let origin = handler
                .attach_browser_work_router(
                    &origin_witness.target,
                    binding,
                    BrowserRouterRole::Origin,
                )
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
            Ok::<_, Error>((registration, origin, executor, deadline))
        };
        tokio::pin!(prepare);
        loop {
            tokio::select! {
                result = &mut prepare => return result,
                _ = tokio::time::sleep(Duration::from_millis(10)) => {
                    if std::time::Instant::now() >= deadline { browser.close(); return Err(Error::DeadlineExceeded); }
                    // Control only: never dispatch an action or run a guest while
                    // signed startup awaits. Real SDK peers enforce their own 3s
                    // health lease even during installation verification.
                    let _ = browser.poll_receive().map_err(|_| Error::Unavailable)?;
                    let _ = browser.poll_control().map_err(|_| Error::Unavailable)?;
                }
            }
        }
    }
}

/// Transfer the authenticated original owners and browser channel to the local Store router.
#[allow(clippy::too_many_arguments)]
pub async fn open(
    store: Store,
    handler: &DeviceHandler,
    household: &str,
    binding: &BrowserBinding,
    mut browser: BrowserWorkAdapterSession,
    origin_witness: Witness,
    executor_witness: Witness,
    lifetime: Duration,
) -> Result<BrowserInstalledRouter> {
    let (registration, origin, executor, deadline) = attach_intent_owners(
        handler,
        binding,
        &mut browser,
        &origin_witness,
        &executor_witness,
        lifetime,
    )
    .await?;
    let lifetime = deadline
        .checked_duration_since(std::time::Instant::now())
        .ok_or(Error::DeadlineExceeded)?;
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
