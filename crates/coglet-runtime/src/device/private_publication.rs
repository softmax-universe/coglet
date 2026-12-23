//! ADR-0038 read/step/status/receipt and tail publication on the existing receiver
//! and transport `Session`. No wire/schema/RPC change: the receiver supplies a
//! `ReplyPublication` through the default-off `OperationHandler::publication`
//! hook, and stream-wide `ManageStream::guard_tail` custody. The transport (not
//! the handler) holds the fence at every real write and terminal FIN.
//!
//! Capture (inside the authority/State section, after the per-request gate):
//! exact peer, local, method, target, actor, ticket, correlation, request and
//! reply digests, and the per-source `(epoch, export revision)` stamps. Before
//! EVERY write poll the transport calls `with_poll` on a blocking thread, which
//! re-runs fresh bounded Authority, the pin's path limits, the WAL/export
//! classification and compares the stamps; a revoke/rebind (revision bump), an
//! owner transfer, a fenced binding or a changed binding refuses. Authority's
//! writer transaction, runtime lock and per-target fence span the actual poll
//! on that same worker; no guard is handed back across a reactor scheduling gap.
//! `drain_private_fence` (prepare / unbind) cancels every registered stream;
//! the transport resets it before the registration is dropped and waits for it.
//!
//! Guarantee classes (do not conflate them):
//! * SYNCHRONOUS, local: prepare / unbind (`cancel_private_publications`) wake
//!   every registered stream at once and the caller waits for the reset drain.
//! * SYNCHRONOUS, at a write: every write poll re-runs the full durable check.
//! * PERIODIC DETECTION, independent Authority state: while the transport is
//!   blocked on peer flow credit or waiting for FIN acknowledgement NO write
//!   poll occurs, so `cancelled()` additionally re-runs the same durable check
//!   every `REVALIDATE_EVERY` on a blocking worker (bounded concurrency, one
//!   in flight per stream, no lock held while waiting). A peer/grant/scope/
//!   ticket/delegation revocation or expiry, a trusted-clock loss or the
//!   request deadline committed by ANOTHER Authority connection therefore
//!   triggers a reset after the next completed check. Freshness expires after
//!   `MAX_CHECK_AGE`, including worker/permit queueing, and then fails closed.
//!   These are scheduler-driven timers, not a real-time guarantee or an atomic
//!   external revoke-and-drain boundary: bytes already accepted
//!   by QUIC before the revocation, or sent in that window, cannot be recalled,
//!   and nothing here makes an external revoke wait for the drain.
use super::*;
use crate::execution::PrivateStamp;
use coglet_proto::transport::{PublicationRefused, ReplyPublication};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::Duration;
use tokio::sync::{Notify, Semaphore, watch};

/// Bound on reads between handler return and the transport hook.
const MAX_PENDING: usize = 256;
/// Target interval between fresh checks of a stream that is not polling.
const REVALIDATE_EVERY: Duration = Duration::from_millis(250);
/// Fail closed if fresh checks cannot complete, including resource queueing.
const MAX_CHECK_AGE: Duration = Duration::from_secs(2);
/// Process-wide cap on concurrent off-reactor revalidations.
static REVALIDATIONS: Semaphore = Semaphore::const_new(4);

#[cfg(test)]
#[path = "../private_publication/revalidation_custody_tests.rs"]
mod revalidation_custody_tests;

pub(super) struct Registry {
    cancel: watch::Sender<u64>,
    active: AtomicUsize,
    #[cfg(any(test, feature = "integration-test-support"))]
    pending: AtomicUsize,
    #[cfg(any(test, feature = "integration-test-support"))]
    polls: AtomicUsize,
    #[cfg(any(test, feature = "integration-test-support"))]
    acknowledged: AtomicUsize,
    #[cfg(any(test, feature = "integration-test-support"))]
    tail_poll_hook: std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    idle: Notify,
}
pub(super) type Registries = BTreeMap<String, Arc<Registry>>;

pub(super) fn new_registry() -> Arc<Registry> {
    Arc::new(Registry {
        cancel: watch::channel(0).0,
        active: AtomicUsize::new(0),
        #[cfg(any(test, feature = "integration-test-support"))]
        pending: AtomicUsize::new(0),
        #[cfg(any(test, feature = "integration-test-support"))]
        polls: AtomicUsize::new(0),
        #[cfg(any(test, feature = "integration-test-support"))]
        acknowledged: AtomicUsize::new(0),
        #[cfg(any(test, feature = "integration-test-support"))]
        tail_poll_hook: std::sync::Mutex::new(None),
        idle: Notify::new(),
    })
}

pub(super) fn new_registries(targets: &BTreeMap<String, TargetPin>) -> Registries {
    targets
        .keys()
        .map(|id| (id.clone(), new_registry()))
        .collect()
}

/// Closed local selector: never infer an operation's custody from a wire path.
#[derive(Clone)]
pub(super) enum PrivateSelector {
    ReadPath(String),
    StepOperation(String),
    Status,
    Tail,
    Receipt { id: String, method: String },
}
impl PrivateSelector {
    fn method(&self) -> &'static str {
        match self {
            Self::ReadPath(_) => "manage.read",
            Self::StepOperation(_) => "manage.step",
            Self::Status => "hub.status",
            Self::Tail => "manage.tail_log",
            Self::Receipt { .. } => "hub.receipt",
        }
    }
    pub(super) fn gate(
        &self,
        service: &RuntimeService,
        actor: &str,
        ticket: Option<&str>,
    ) -> Result<Vec<PrivateStamp>> {
        match self {
            Self::ReadPath(path) => service.private_read_gate(actor, path),
            Self::Status => service.private_status_gate(actor),
            Self::Tail => service.private_tail_gate(actor),
            Self::StepOperation(id) => service.private_step_export_gate(actor, ticket, id),
            Self::Receipt { id, method } => {
                if service.private_unclassified_export_gate().is_ok() {
                    return Ok(Vec::new());
                }
                if method != "manage.step" {
                    return Err("permission_denied".into());
                }
                service.private_step_export_gate(actor, ticket, id)
            }
        }
    }
}

pub(super) struct ReadBinding {
    selector: PrivateSelector,
    invocation: Arc<()>,
    target: String,
    actor: String,
    ticket: Option<String>,
    request: Value,
    result_digest: String,
    stamps: Vec<PrivateStamp>,
    peer: EndpointId,
    local: EndpointId,
    deadline: tokio::time::Instant,
}

pub(super) struct PendingRead {
    binding: Arc<ReadBinding>,
}

fn value_digest(value: &Value) -> String {
    digest(&serde_json::to_vec(value).unwrap_or_default())
}

fn read_key(context: &RequestContext) -> String {
    format!("{:p}", Arc::as_ptr(&context.invocation))
}

struct ReadPublication {
    handler: DeviceHandler,
    /// `None`: no exactly matching captured binding. Always refuses.
    binding: Option<Arc<ReadBinding>>,
    registry: Arc<Registry>,
    seen: watch::Receiver<u64>,
    /// Last fresh durable check (a write poll or a revalidation) that passed.
    /// Shared with `cancelled()` futures, which the transport re-creates.
    checked: Arc<std::sync::Mutex<tokio::time::Instant>>,
    /// At most one revalidation worker per stream.
    revalidating: Arc<AtomicBool>,
    /// Sticky across dropped monitor futures and detached blocking workers.
    refused: watch::Sender<bool>,
}

struct InFlight(Arc<AtomicBool>);
impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn mark(checked: &std::sync::Mutex<tokio::time::Instant>) {
    if let Ok(mut at) = checked.try_lock() {
        *at = tokio::time::Instant::now();
    }
}

// Includes permit and blocking-pool queueing. A cancelled awaiter does not
// own the worker verdict; see revalidate_worker below.
async fn revalidate_bounded(
    limit: &'static Semaphore,
    expires: tokio::time::Instant,
    flight: InFlight,
    checked: Arc<std::sync::Mutex<tokio::time::Instant>>,
    refused: watch::Sender<bool>,
    check: impl FnOnce() -> bool + Send + 'static,
) -> std::result::Result<(), ()> {
    let result = tokio::time::timeout_at(expires, async {
        let permit = limit.acquire().await.map_err(|_| ())?;
        revalidate_worker(permit, flight, checked, refused.clone(), check)
            .await
            .map_err(|_| ())?
    })
    .await;
    if matches!(result, Ok(Ok(()))) {
        Ok(())
    } else {
        refused.send_replace(true);
        Err(())
    }
}

struct RefuseOnDrop(Option<watch::Sender<bool>>);
impl Drop for RefuseOnDrop {
    fn drop(&mut self) {
        if let Some(refused) = &self.0 {
            refused.send_replace(true);
        }
    }
}

// Record the verdict IN the worker, not in its awaiter: transport readiness
// can drop the monitor future and detach its JoinHandle at any instant.
fn revalidate_worker(
    permit: tokio::sync::SemaphorePermit<'static>,
    flight: InFlight,
    checked: Arc<std::sync::Mutex<tokio::time::Instant>>,
    refused: watch::Sender<bool>,
    check: impl FnOnce() -> bool + Send + 'static,
) -> tokio::task::JoinHandle<std::result::Result<(), ()>> {
    tokio::task::spawn_blocking(move || {
        let _held = (permit, flight);
        // Also refuse on panic if the JoinHandle was detached.
        let mut verdict = RefuseOnDrop(Some(refused));
        if check() {
            mark(&checked);
            verdict.0 = None;
            Ok(())
        } else {
            Err(())
        }
    })
}

impl Drop for ReadPublication {
    fn drop(&mut self) {
        self.registry.active.fetch_sub(1, Ordering::SeqCst);
        self.registry.idle.notify_waiters();
    }
}

impl ReplyPublication for ReadPublication {
    fn with_poll(
        &self,
        poll: &mut dyn FnMut() -> std::result::Result<(), PublicationRefused>,
    ) -> std::result::Result<(), PublicationRefused> {
        if *self.refused.borrow() {
            return Err(PublicationRefused);
        }
        let binding = self.binding.as_ref().ok_or(PublicationRefused)?;
        #[cfg(any(test, feature = "integration-test-support"))]
        if matches!(binding.selector, PrivateSelector::Tail) {
            // Test-local scheduling barrier in the ACTUAL transport-owned
            // blocking worker, before any checks/locks/write poll. It cannot
            // grant publication or bypass the fresh durable checks below.
            let hook = self.registry.tail_poll_hook.lock().unwrap().clone();
            if let Some(hook) = hook {
                hook();
            }
        }
        self.handler
            .private_read_enter(binding, &mut || {
                if *self.refused.borrow() || self.seen.has_changed().unwrap_or(true) {
                    return Err("permission_denied".into());
                }
                #[cfg(any(test, feature = "integration-test-support"))]
                self.registry.polls.fetch_add(1, Ordering::SeqCst);
                poll().map_err(|_| "permission_denied".into())
            })
            .map_err(|_| PublicationRefused)?;
        mark(&self.checked);
        Ok(())
    }

    fn pending(&self) {
        #[cfg(any(test, feature = "integration-test-support"))]
        self.registry.pending.fetch_add(1, Ordering::SeqCst);
    }

    #[cfg(any(test, feature = "integration-test-support"))]
    fn acknowledged(&self) {
        self.registry.acknowledged.fetch_add(1, Ordering::SeqCst);
    }

    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        let mut seen = self.seen.clone();
        let handler = self.handler.clone();
        let binding = self.binding.clone();
        let (checked, revalidating) = (self.checked.clone(), self.revalidating.clone());
        let refused = self.refused.clone();
        let mut refusal = refused.subscribe();
        Box::pin(async move {
            let Some(binding) = binding else { return };
            loop {
                if *refusal.borrow() {
                    return;
                }
                let last = match checked.try_lock() {
                    Ok(at) => *at,
                    Err(_) => {
                        refused.send_replace(true);
                        return;
                    }
                };
                let expires = (last + MAX_CHECK_AGE).min(binding.deadline);
                let due = (last + REVALIDATE_EVERY).min(expires);
                tokio::select! {
                    _ = seen.changed() => return,
                    _ = refusal.changed() => return,
                    _ = tokio::time::sleep_until(due) => {}
                }
                if tokio::time::Instant::now() >= expires {
                    refused.send_replace(true);
                    return;
                }
                let fresher = checked
                    .try_lock()
                    .is_ok_and(|at| *at + REVALIDATE_EVERY > tokio::time::Instant::now());
                if fresher || revalidating.swap(true, Ordering::SeqCst) {
                    tokio::select! {
                        _ = seen.changed() => return,
                        _ = refusal.changed() => return,
                        _ = tokio::time::sleep_until(expires.min(tokio::time::Instant::now() + REVALIDATE_EVERY / 4)) => continue,
                    }
                }
                let flight = InFlight(revalidating.clone());
                let (handler, binding) = (handler.clone(), binding.clone());
                let check = revalidate_bounded(
                    &REVALIDATIONS,
                    expires,
                    flight,
                    checked.clone(),
                    refused.clone(),
                    move || handler.private_read_enter(&binding, &mut || Ok(())).is_ok(),
                );
                // Absolute freshness timer covers BOTH semaphore/blocking-pool
                // queueing and execution. Detached workers retain their bounds
                // and record refusal even if this future is dropped at a wake.
                tokio::select! {
                    _ = seen.changed() => return,
                    _ = refusal.changed() => return,
                    result = check => {
                        if result.is_err() {
                            refused.send_replace(true);
                            return;
                        }
                    }
                }
            }
        })
    }
}

impl DeviceHandler {
    /// Bind once, before exposing this handler to a Session. This composes the
    /// original receiver with the embedding's existing sole Store; it does not
    /// install a separate guest-entry provider or enable native execution.
    pub fn with_receiver_publication_authority(
        self,
        authority: Arc<dyn crate::ReceiverPublicationAuthority>,
    ) -> Result<Self> {
        if !self.inner.offline_recovery
            || Arc::strong_count(&self.inner) != 1
            || self.inner.producer_started.load(Ordering::SeqCst)
            || !self
                .inner
                .services
                .lock()
                .map_err(|_| "unavailable")?
                .is_empty()
        {
            return Err("permission_denied".into());
        }
        self.inner
            .receiver_publication_authority
            .set(authority)
            .map_err(|_| "permission_denied")?;
        Ok(self)
    }

    /// Install the sole-Store composition BEFORE any recovery worker can take
    /// ownership. Stock constructors and serialized configuration stay unchanged.
    pub fn new_with_receiver_publication_authority(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        publication: Arc<dyn crate::ReceiverPublicationAuthority>,
    ) -> Result<Self> {
        Self::new_for_work_recovery(config, authority, validator, clock)?
            .with_receiver_publication_authority(publication)?
            .start_composed_receiver()
    }

    pub(super) fn start_composed_receiver(mut self) -> Result<Self> {
        Arc::get_mut(&mut self.inner)
            .ok_or("receiver startup already shared")?
            .offline_recovery = false;
        self.resume_manage_patches()?;
        self.resume_receiver()?;
        Ok(self)
    }
    #[cfg(any(test, feature = "integration-test-support"))]
    pub(super) fn test_private_acknowledged(&self, target: &str) -> usize {
        self.private_registry(target)
            .unwrap()
            .acknowledged
            .load(Ordering::SeqCst)
    }

    #[cfg(any(test, feature = "integration-test-support"))]
    pub(super) fn test_tail_poll_hook(
        &self,
        target: &str,
        hook: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        *self
            .private_registry(target)
            .unwrap()
            .tail_poll_hook
            .lock()
            .unwrap() = hook;
    }

    /// Admission for ONE tail on the existing stream. No pending result capture:
    /// its bytes are sampled incrementally, but the identity/epochs/revisions are
    /// fixed for the entire stream. Any new dependency requires a fresh request.
    pub(super) fn private_tail_publication(
        &self,
        context: &RequestContext,
        request: &Value,
    ) -> Result<Option<Arc<dyn ReplyPublication>>> {
        let target = request["target"].as_str().ok_or("permission_denied")?;
        let scope = Self::scope(request);
        let setup = self.original_setup(target)?.ok_or("permission_denied")?;
        let service = self.open_service(target, &setup)?;
        let (stamps, private) = {
            let locked = service.lock().map_err(|_| "unavailable")?;
            (
                locked.private_tail_gate(&scope.actor)?,
                locked.private_unclassified_export_gate().is_err(),
            )
        };
        let binding = Arc::new(ReadBinding {
            selector: PrivateSelector::Tail,
            invocation: context.invocation.clone(),
            target: target.into(),
            actor: scope.actor,
            ticket: scope.ticket,
            request: request.clone(),
            result_digest: String::new(),
            stamps,
            peer: context.peer,
            local: context.local,
            // SAME bounded terminal-delivery grace as Session::respond, not an
            // authority extension. Grant/ticket/delegation expiry is rechecked.
            deadline: context.deadline + Duration::from_secs(1),
        });
        self.private_read_enter(&binding, &mut || Ok(()))?;
        if !private && self.inner.receiver_publication_authority.get().is_none() {
            // Preserve public tail's existing typed refusal on revocation. Its
            // sampler MUST remain public-only for this entire invocation; it
            // can never upgrade itself to an owner-positive private stream.
            return Ok(None);
        }
        let registry = self.private_registry(target).ok_or("permission_denied")?;
        registry.active.fetch_add(1, Ordering::SeqCst);
        Ok(Some(Arc::new(ReadPublication {
            handler: self.clone(),
            binding: Some(binding),
            seen: registry.cancel.subscribe(),
            checked: Arc::new(std::sync::Mutex::new(tokio::time::Instant::now())),
            revalidating: Arc::new(AtomicBool::new(false)),
            refused: watch::channel(false).0,
            registry,
        })))
    }

    /// Called from the authority/State section after `private_read_gate`.
    pub(super) fn capture_private_read(
        &self,
        context: &RequestContext,
        request: &Value,
        actor: &str,
        ticket: Option<&str>,
        result: &Value,
        classification: (PrivateSelector, Vec<PrivateStamp>),
    ) -> Result<()> {
        let (selector, stamps) = classification;
        let binding = Arc::new(ReadBinding {
            selector,
            invocation: context.invocation.clone(),
            target: request["target"]
                .as_str()
                .ok_or("invalid_argument")?
                .to_owned(),
            actor: actor.to_owned(),
            ticket: ticket.map(str::to_owned),
            request: request.clone(),
            result_digest: value_digest(result),
            stamps,
            peer: context.peer,
            local: context.local,
            deadline: context.deadline,
        });
        let mut pending = self
            .inner
            .private_pending_reads
            .lock()
            .map_err(|_| "unavailable")?;
        let now = tokio::time::Instant::now();
        pending.retain(|_, p| p.binding.deadline > now);
        if pending.len() >= MAX_PENDING {
            return Err("permission_denied".into());
        }
        if pending
            .insert(read_key(context), PendingRead { binding })
            .is_some()
        {
            return Err("permission_denied".into());
        }
        Ok(())
    }

    /// Reactor-side, non-blocking: register the stream and hand the transport
    /// its publication. A reply whose capture is missing or does not match the
    /// exact request/reply still gets a (refusing) publication: fail closed.
    pub(super) fn private_read_publication(
        &self,
        context: &RequestContext,
        request: &Value,
        reply: &Value,
    ) -> Option<Arc<dyn ReplyPublication>> {
        if !matches!(
            request["method"].as_str(),
            Some("manage.read" | "manage.step" | "hub.receipt" | "hub.status")
        ) || reply.get("result").is_none()
        {
            return None;
        }
        let registry = self.private_registry(request["target"].as_str()?)?;
        let captured = self
            .inner
            .private_pending_reads
            .try_lock()
            .ok()
            .and_then(|mut pending| pending.remove(&read_key(context)))
            .map(|p| p.binding);
        let binding = captured.filter(|b| {
            Arc::ptr_eq(&b.invocation, &context.invocation)
                && b.peer == context.peer
                && b.local == context.local
                && b.request == *request
                && reply["correlation_id"] == request["correlation_id"]
                && value_digest(&reply["result"]) == b.result_digest
        });
        registry.active.fetch_add(1, Ordering::SeqCst);
        Some(Arc::new(ReadPublication {
            handler: self.clone(),
            binding,
            seen: registry.cancel.subscribe(),
            checked: Arc::new(std::sync::Mutex::new(tokio::time::Instant::now())),
            revalidating: Arc::new(AtomicBool::new(false)),
            refused: watch::channel(false).0,
            registry,
        }))
    }

    /// Blocking: one write poll inside fresh authority + durable ownership
    /// checks. Never waits for network readiness or the target fence.
    fn private_read_enter(
        &self,
        b: &ReadBinding,
        poll: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        let deny = || "permission_denied".to_owned();
        if tokio::time::Instant::now() >= b.deadline {
            return Err(deny());
        }
        let _fence = self
            .private_fence(&b.target)
            .ok_or_else(deny)?
            .try_read_owned()
            .map_err(|_| deny())?;
        let pin = self.pin(&b.target).map_err(|_| deny())?.clone();
        let service = self
            .original_setup(&b.target)?
            .map(|setup| self.open_service(&b.target, &setup))
            .transpose()?;
        let method = b.selector.method();
        let scope = Scope {
            actor: b.actor.clone(),
            ticket: b.ticket.clone(),
        };
        let mut apply =
            |recheck: &dyn Fn() -> Result<u64>,
             audience: &dyn Fn(&[crate::PublicationSource]) -> Result<()>| {
                recheck()?;
                if !pin.manage.permits(method, &b.request) {
                    return Err(deny());
                }
                let locked = service
                    .as_ref()
                    .map(|service| service.lock().map_err(|_| "unavailable"))
                    .transpose()?;
                let stamps = if let Some(locked) = &locked {
                    recheck()?;
                    if locked.managed_identity().is_none() {
                        return Err(deny());
                    }
                    if matches!(b.selector, PrivateSelector::Tail)
                        && (pin.manage.read_paths.is_empty()
                            || locked.log_paths().iter().any(|path| {
                                !pin.manage.read_paths.iter().any(|entry| {
                                    entry == path
                                        || (entry.ends_with('/') && path.starts_with(entry))
                                })
                            }))
                    {
                        return Err(deny());
                    }
                    b.selector.gate(locked, &b.actor, b.ticket.as_deref())?
                } else if matches!(
                    b.selector,
                    PrivateSelector::Receipt { .. } | PrivateSelector::Status
                ) {
                    // A preinstall receipt contains no runtime observations.
                    // If a private runtime appears later, its classification is
                    // required on every subsequent poll.
                    Vec::new()
                } else {
                    return Err(deny());
                };
                if stamps != b.stamps {
                    return Err(deny());
                }
                recheck()?;
                if tokio::time::Instant::now() >= b.deadline {
                    return Err(deny());
                }
                audience(&stamps)?;
                poll()
            };
        if let Some(authority) = self.inner.receiver_publication_authority.get() {
            let request = crate::ReceiverPublicationRequest {
                hub: b.peer,
                device: b.local,
                target: &b.target,
                scope: &scope,
                request: &b.request,
                method,
                original_method: match &b.selector {
                    PrivateSelector::Receipt { method, .. } => Some(method.as_str()),
                    _ => None,
                },
                grant_generation: pin.grant_generation,
                delegation_generation: pin.delegation_generation,
            };
            return authority.with_current(&request, &mut |audience| {
                // The Store writer is already held: never reenter the separate
                // Authority connection. WAL/path/stamp checks remain unchanged.
                apply(&|| self.clock_fn()().ok_or_else(deny), audience)
            });
        }
        if let PrivateSelector::Receipt {
            method: original, ..
        } = &b.selector
        {
            if original == coglet_proto::provision::METHOD {
                // Connection-scoped authority: there is no per-target
                // `hub.provision` grant to join with `hub.receipt`.
                let policy = self.inner.dynamic_targets_policy.as_ref();
                return self.inner.authority.runtime_boundary_provision_receipt(
                    self.inner.config.hub,
                    self.inner.config.device,
                    &b.target,
                    &scope,
                    &Self::grant("hub.receipt", &b.target, pin.grant_generation),
                    policy.ok_or_else(deny)?.provision_grant_generation,
                    pin.delegation_generation,
                    self.clock_fn(),
                    |_, recheck| apply(recheck, &|_| Ok(())),
                );
            }
            self.inner.authority.runtime_boundary_receipt(
                self.inner.config.hub,
                self.inner.config.device,
                &b.target,
                &scope,
                &Self::grant(original, &b.target, pin.grant_generation),
                &Self::grant("hub.receipt", &b.target, pin.grant_generation),
                pin.delegation_generation,
                self.clock_fn(),
                |_, recheck| apply(recheck, &|_| Ok(())),
            )
        } else {
            self.inner.authority.runtime_boundary_operation(
                self.inner.config.hub,
                self.inner.config.device,
                &b.target,
                &scope,
                &Self::grant(method, &b.target, pin.grant_generation),
                pin.delegation_generation,
                None,
                None,
                self.clock_fn(),
                |_, recheck| apply(recheck, &|_| Ok(())),
            )
        }
    }

    /// Signal every registered private transport of `target` to reset, then
    /// wait (bounded) until each registration is dropped. The transport drops a
    /// registration only AFTER it reset the stream (or the peer acknowledged
    /// every byte), so returning means no queued private bytes remain.
    pub(super) async fn cancel_private_publications(
        &self,
        target: &str,
        wait: Duration,
    ) -> Result<()> {
        let registry = self.private_registry(target).ok_or("permission_denied")?;
        registry.cancel.send_modify(|generation| *generation += 1);
        tokio::time::timeout(wait, async {
            loop {
                let idle = registry.idle.notified();
                tokio::pin!(idle);
                idle.as_mut().enable();
                if registry.active.load(Ordering::SeqCst) == 0 {
                    return;
                }
                idle.await;
            }
        })
        .await
        .map_err(|_| "unavailable".to_owned())
    }

    #[cfg(any(test, feature = "integration-test-support"))]
    pub(crate) fn private_publication_polls(&self, target: &str) -> (usize, usize) {
        let r = self.private_registry(target).unwrap();
        (
            r.polls.load(Ordering::SeqCst),
            r.pending.load(Ordering::SeqCst),
        )
    }

    /// Registered, not yet released private transports (test/diagnostic).
    #[cfg(any(test, feature = "integration-test-support"))]
    pub(crate) fn active_private_publications(&self, target: &str) -> usize {
        self.private_registry(target)
            .map_or(0, |r| r.active.load(Ordering::SeqCst))
    }
}
