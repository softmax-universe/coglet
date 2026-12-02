//! ADR-0038 manage.read unary reply publication fence on the existing receiver
//! and transport `Session`. No wire/schema/RPC change: the receiver supplies a
//! `ReplyPublication` through the default-off `OperationHandler::publication`
//! hook, so the transport (not the handler) holds the fence at the real write.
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
use super::*;
use crate::execution::PrivateStamp;
use coglet_proto::transport::{PublicationRefused, ReplyPublication};
use std::sync::atomic::AtomicUsize;
use std::time::Duration;
use tokio::sync::{Notify, watch};

/// Bound on reads between handler return and the transport hook.
const MAX_PENDING: usize = 256;

pub(super) struct Registry {
    cancel: watch::Sender<u64>,
    active: AtomicUsize,
    idle: Notify,
}
pub(super) type Registries = BTreeMap<String, Arc<Registry>>;

pub(super) fn new_registries(targets: &BTreeMap<String, TargetPin>) -> Registries {
    targets
        .keys()
        .map(|id| {
            (
                id.clone(),
                Arc::new(Registry {
                    cancel: watch::channel(0).0,
                    active: AtomicUsize::new(0),
                    idle: Notify::new(),
                }),
            )
        })
        .collect()
}

pub(super) struct ReadBinding {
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
        let binding = self.binding.as_ref().ok_or(PublicationRefused)?;
        self.handler
            .private_read_enter(binding, &mut || {
                if self.seen.has_changed().unwrap_or(true) {
                    return Err("permission_denied".into());
                }
                poll().map_err(|_| "permission_denied".into())
            })
            .map_err(|_| PublicationRefused)
    }

    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        let mut seen = self.seen.clone();
        Box::pin(async move {
            // Sender closed also means the handler is gone: treat as cancelled.
            let _ = seen.changed().await;
        })
    }
}

impl DeviceHandler {
    /// Called from the authority/State section after `private_read_gate`.
    pub(super) fn capture_private_read(
        &self,
        context: &RequestContext,
        request: &Value,
        actor: &str,
        ticket: Option<&str>,
        result: &Value,
        stamps: Vec<PrivateStamp>,
    ) -> Result<()> {
        let binding = Arc::new(ReadBinding {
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
        if request["method"] != "manage.read" {
            return None;
        }
        let registry = self
            .inner
            .private_publications
            .get(request["target"].as_str()?)?
            .clone();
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
            .inner
            .private_fences
            .get(&b.target)
            .cloned()
            .ok_or_else(deny)?
            .try_read_owned()
            .map_err(|_| deny())?;
        let pin = self.pin(&b.target).map_err(|_| deny())?.clone();
        let setup = self.original_setup(&b.target)?.ok_or_else(deny)?;
        let service = self.open_service(&b.target, &setup)?;
        let method = "manage.read";
        let path = b.request["params"]["path"].as_str().ok_or_else(deny)?;
        self.inner.authority.runtime_boundary_operation(
            self.inner.config.hub,
            self.inner.config.device,
            &b.target,
            &Scope {
                actor: b.actor.clone(),
                ticket: b.ticket.clone(),
            },
            &Self::grant(method, &b.target, pin.grant_generation),
            pin.delegation_generation,
            None,
            None,
            self.clock_fn(),
            |_, recheck| {
                recheck()?;
                if !pin.manage.permits(method, &b.request) {
                    return Err(deny());
                }
                let locked = service.lock().map_err(|_| "unavailable")?;
                recheck()?;
                if locked.managed_identity().is_none() {
                    return Err(deny());
                }
                let stamps = locked.private_read_gate(&b.actor, path)?;
                if stamps != b.stamps {
                    return Err(deny());
                }
                recheck()?;
                if tokio::time::Instant::now() >= b.deadline {
                    return Err(deny());
                }
                poll()
            },
        )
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
        let registry = self
            .inner
            .private_publications
            .get(target)
            .cloned()
            .ok_or("permission_denied")?;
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

    /// Registered, not yet released private transports (test/diagnostic).
    #[cfg(test)]
    pub(crate) fn active_private_publications(&self, target: &str) -> usize {
        self.inner
            .private_publications
            .get(target)
            .map_or(0, |r| r.active.load(Ordering::SeqCst))
    }
}
