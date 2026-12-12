//! Current DeviceHandler authority composed at the original native final writer.
use super::*;
use crate::browser_work::{BrowserProviderAttempt, BrowserProviderWriter};
use std::task::{Context, Poll};

type ProviderPoll = Result<Poll<std::io::Result<bool>>>;

/// Opaque borrowed final poll. Constructed only while the ORIGINAL origin and
/// executor locks are held, in that order. It exposes no provider result bytes.
/// A trusted Store composes its sole IMMEDIATE writer using this local seam;
/// never acquire a second Authority writer inside that Store transaction.
struct NativeBrowserProviderPoll<'a, 'writer, 'cx> {
    handler: &'a DeviceHandler,
    origin: &'a mut RuntimeService,
    consumer: &'a RuntimeService,
    owner: &'a str,
    identity: crate::browser_work::BrowserProviderPollIdentity,
    owner_generation: u64,
    executor_generation: u64,
    speech: &'a crate::SurfaceSession,
    attempt: &'a mut BrowserProviderAttempt,
    writer: &'a mut crate::NativeBrowserProviderWriter<'writer>,
    cx: &'a mut Context<'cx>,
}
impl crate::execution::browser_provider_host::NativeBrowserProviderPoll
    for NativeBrowserProviderPoll<'_, '_, '_>
{
    fn owner(&self) -> &str {
        self.owner
    }
    fn executor(&self) -> &str {
        &self.identity.origin.binding.browser_executor
    }
    fn owner_generation(&self) -> u64 {
        self.owner_generation
    }
    fn executor_generation(&self) -> u64 {
        self.executor_generation
    }
    fn request(&self) -> Result<Value> {
        self.origin
            .native_provider_store_request(&self.identity.request)
    }
    fn binding(&self) -> &coglet_types::browser_work::BrowserBinding {
        &self.identity.origin.binding
    }
    /// Current independently established logical epochs, never caller clocks.
    fn sample(&self) -> Result<(Option<u64>, u64, u64)> {
        Ok((
            (self.handler.clock_fn())(),
            self.origin.supervised_clock_mapping()?.0,
            self.consumer.supervised_clock_mapping()?.0,
        ))
    }
    fn readiness(&self) -> Result<crate::browser_work::BrowserExecutionReadiness> {
        self.consumer
            .native_provider_store_readiness(&self.identity)
    }
    fn poll(&mut self, store_check: &dyn Fn(Option<u64>, u64, u64) -> Result<()>) -> ProviderPoll {
        self.poll_guarded(store_check, |_, _| Ok(()))
    }
    fn poll_receiver(
        &mut self,
        registration: &crate::browser_work::BrowserRegistration,
        origin_router: &crate::SurfaceSession,
        executor_router: &crate::SurfaceSession,
        browser: &crate::SurfaceSession,
        check: &dyn Fn(Option<u64>, u64, u64) -> Result<()>,
    ) -> ProviderPoll {
        if self.readiness()?.pin != registration.pin() {
            return Err("permission_denied".into());
        }
        self.origin.check_browser_origin_work(
            origin_router,
            &self.identity.request,
            self.origin.supervised_clock_mapping()?.0,
        )?;
        self.consumer.browser_work_readiness(
            registration,
            executor_router,
            browser,
            &self.identity.request,
            self.consumer.supervised_clock_mapping()?.0,
        )?;
        let owner = self.owner;
        self.poll_guarded(check, |consumer, origin_now| {
            origin_router.authorize(owner, "intent.report", "event", origin_now)?;
            crate::browser_work::check_browser_grants(
                registration,
                executor_router,
                executor_router.surface(),
                executor_router.grant_epoch(),
                browser,
                browser.grant_epoch(),
                consumer.supervised_clock_mapping()?.0,
            )
        })
    }
}

impl NativeBrowserProviderPoll<'_, '_, '_> {
    /// Re-enter the receiver gate at every physical write and Pending wake.
    fn poll_guarded(
        &mut self,
        store_check: &dyn Fn(Option<u64>, u64, u64) -> Result<()>,
        receiver_check: impl Fn(&RuntimeService, u64) -> Result<()>,
    ) -> ProviderPoll {
        let public_failure = self.attempt.public_failure;
        let gate = |origin_now| {
            self.handler.require_kill_clear()?;
            if !public_failure {
                let pin = self
                    .consumer
                    .browser_provider_executor_guard(&self.identity)?;
                if pin.delegation_generation != self.executor_generation
                    || pin.router != self.handler.inner.config.hub.to_string()
                    || pin.device != self.handler.inner.config.device.to_string()
                {
                    return Err("permission_denied".into());
                }
            }
            receiver_check(self.consumer, origin_now)?;
            let executor_now = self.consumer.supervised_clock_mapping()?.0;
            store_check((self.handler.clock_fn())(), origin_now, executor_now)?;
            self.handler.require_kill_clear()
        };
        let now = self.origin.supervised_clock_mapping()?.0;
        gate(now)?;
        self.origin.poll_browser_provider_result_with_boundary(
            self.speech,
            self.attempt,
            self.writer,
            now,
            self.cx,
            Some(&gate),
        )
    }
}

impl DeviceHandler {
    /// Trusted-local Store composition: origin -> executor -> Store writer.
    /// All original runtime/physical writer checks remain inside the opaque poll.
    /// The callback MUST intersect both current signed generations and exact
    /// Store witnesses in its own sole writer through the final syscall.
    pub fn with_native_browser_provider_poll(
        &self,
        owner: &str,
        speech: &crate::SurfaceSession,
        attempt: &mut BrowserProviderAttempt,
        writer: &mut crate::NativeBrowserProviderWriter<'_>,
        cx: &mut Context<'_>,
        apply: impl FnOnce(
            &mut dyn crate::execution::browser_provider_host::NativeBrowserProviderPoll,
        ) -> ProviderPoll,
    ) -> ProviderPoll {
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
            let mut origin = service.lock().map_err(|_| "permission_denied")?;
            let consumer = receiver.lock().map_err(|_| "permission_denied")?;
            if origin.browser_provider_owner_guard(attempt)? != (actual_owner, identity.clone()) {
                return Err("permission_denied".into());
            }
            apply(&mut NativeBrowserProviderPoll {
                handler: self,
                origin: &mut origin,
                consumer: &consumer,
                owner,
                identity,
                owner_generation: owner_pin.delegation_generation,
                executor_generation: executor_pin.delegation_generation,
                speech,
                attempt,
                writer,
                cx,
            })
        })();
        if result.is_err() {
            attempt.abandoned = true;
            writer.abort();
        }
        result
    }
    /// Receiver-owned signed delegations and kill fence through one local poll.
    pub fn with_browser_receiver_authority<T>(
        &self, owner: &str, executor: &str,
        apply: impl FnOnce(&dyn Fn() -> Result<()>) -> Result<T>,
    ) -> Result<T> {
        self.require_kill_clear()?;
        let origin = self.pin(owner)?.delegation_generation;
        let consumer = self.pin(executor)?.delegation_generation;
        self.inner.authority.browser_delegation_boundary(
            self.inner.config.hub, self.inner.config.device, [(owner, origin), (executor, consumer)],
            self.clock_fn(),
            |check| apply(&|| {
                check()?;
                self.require_kill_clear()
            }),
        )
    }

    /// Standalone signed-runtime boundary. Installed Store routing uses the
    /// transaction-aware seam above, NEVER nests this Authority writer in Store.
    pub fn poll_native_browser_provider_result(
        &self,
        owner: &str,
        speech: &crate::SurfaceSession,
        attempt: &mut BrowserProviderAttempt,
        writer: &mut crate::NativeBrowserProviderWriter<'_>,
        cx: &mut Context<'_>,
    ) -> ProviderPoll {
        self.with_native_browser_provider_poll(owner, speech, attempt, writer, cx, |poll| {
            let owner = poll.owner().to_owned();
            let executor = poll.executor().to_owned();
            self.inner.authority.browser_delegation_boundary(
                self.inner.config.hub,
                self.inner.config.device,
                [
                    (&owner, poll.owner_generation()),
                    (&executor, poll.executor_generation()),
                ],
                self.clock_fn(),
                |recheck| poll.poll(&|_, _, _| recheck().map(|_| ())),
            )
        })
    }
}
