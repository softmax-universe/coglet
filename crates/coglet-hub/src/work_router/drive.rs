//! Async glue: ONE message over an already mutually-enrolled
//! `PeeringSession`. The Store mutex is never held across network I/O.
//!
//! This is a component dispatch seam, NOT a qualified installed driver.
//! [`dispatch`] samples its boundary once per send and takes an authority
//! bool from the caller: it does NOT fence revocation/deadlines throughout
//! blocked I/O and stays unqualified for private work. Use
//! [`LiveDriver::dispatch`], which derives authority only from the Store's
//! durable Authority/peering state and fences every transport poll.
use super::*;
use coglet_proto::{
    peering::{AtomicRouteFence, PeeringSession},
    transport::TransportError,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU8, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

/// Boundary samples taken fresh by the driver for every send.
#[derive(Clone)]
pub struct DriveContext {
    pub authority_current: Arc<dyn Fn() -> bool + Send + Sync>,
    pub clock: Arc<dyn Fn() -> WorkClock + Send + Sync>,
    pub receiver_clock_offset: Option<i64>,
}

pub async fn dispatch(
    store: &Arc<Mutex<Store>>,
    session: &PeeringSession,
    ctx: &DriveContext,
    role: WorkRole,
    request: &str,
    kind: MsgKind,
) -> Result<Option<String>> {
    if matches!(kind, MsgKind::Report | MsgKind::Cancel) {
        if !(ctx.authority_current)() {
            return Err(Error::Denied);
        }
        return LiveDriver::new(
            ctx.clock.clone(),
            ctx.receiver_clock_offset,
            LiveLimits::default(),
        )?
        .dispatch(store, session, role, request, kind)
        .await;
    }
    let plan = {
        let (s, r, c) = (store.clone(), request.to_owned(), ctx.clone());
        let ready = session.is_mutually_enrolled();
        tokio::task::spawn_blocking(move || {
            s.lock()
                .map_err(|_| Error::Unavailable)?
                .work_router_begin_dispatch(
                    role,
                    &r,
                    kind,
                    ready,
                    c.receiver_clock_offset,
                    (c.authority_current)(),
                    &(c.clock)(),
                )
        })
        .await
        .map_err(|_| Error::Unavailable)??
    };
    let Some(plan) = plan else { return Ok(None) };
    // Blocked I/O happens here; any answer (or none) is recorded afterwards.
    let reply = session.route(plan.route.clone()).await.ok();
    let s = store.clone();
    tokio::task::spawn_blocking(move || {
        s.lock()
            .map_err(|_| Error::Unavailable)?
            .work_router_record_dispatch(role, &plan, reply.as_ref())
    })
    .await
    .map_err(|_| Error::Unavailable)?
    .map(Some)
}

/// Bounds for the live driver. `freshness` bounds worker-side Store/writer
/// acquisition and checking before one poll (not a renewable authority lease).
/// `check_interval` bounds a Pending wait before entering a new writer check.
/// An in-progress blocking worker is always joined, even after this bound.
#[derive(Clone, Copy, Debug)]
pub struct LiveLimits {
    pub max_in_flight: usize,
    pub freshness: Duration,
    pub check_interval: Duration,
}
impl Default for LiveLimits {
    fn default() -> Self {
        Self {
            max_in_flight: 4,
            freshness: Duration::from_millis(1000),
            check_interval: Duration::from_millis(100),
        }
    }
}

const REASON_NONE: u8 = 0;
const REASON_DENIED: u8 = 1;
const REASON_DEADLINE: u8 = 2;
const REASON_CANCELLED: u8 = 3;

/// Caller-drop/explicit cancellation, shared by caller, child and fence.
struct Cancel {
    flag: AtomicBool,
}
impl Cancel {
    fn fire(&self) {
        self.flag.store(true, Ordering::Release);
    }
}
/// Dropped caller => cancel the child driver (which resets the stream and
/// records the unknown effect). The child still owns the capacity permit.
struct CancelOnDrop(Arc<Cancel>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.fire();
    }
}

/// Owns driver capacity even while an uncancellable blocking worker waits
/// for the Store. Cancellation is checked after the writer/checks, before
/// I/O. Every worker encloses the actual poll, not a renewable lease.
struct LiveFence {
    refused: AtomicU8,
    polled: AtomicBool,
    store: Arc<Mutex<Store>>,
    receiver: Option<Arc<Mutex<coglet_runtime::RuntimeService>>>,
    peer: PeeringSession,
    role: WorkRole,
    request: String,
    plan: DispatchPlan,
    offset: Option<i64>,
    clock: Arc<dyn Fn() -> WorkClock + Send + Sync>,
    cancel: Arc<Cancel>,
    freshness: Duration,
    interval: Duration,
    _permit: tokio::sync::OwnedSemaphorePermit,
}
impl LiveFence {
    fn refuse(&self, reason: u8) {
        let _ =
            self.refused
                .compare_exchange(REASON_NONE, reason, Ordering::AcqRel, Ordering::Acquire);
    }
    fn reason(&self) -> u8 {
        self.refused.load(Ordering::Acquire)
    }
}
impl AtomicRouteFence for LiveFence {
    fn poll(
        &self,
        poll: &mut dyn FnMut() -> std::task::Poll<std::result::Result<Value, TransportError>>,
    ) -> std::result::Result<
        std::task::Poll<std::result::Result<Value, TransportError>>,
        TransportError,
    > {
        let started = Instant::now();
        let result = (|| {
            if self.reason() != REASON_NONE || self.cancel.flag.load(Ordering::Acquire) {
                self.refuse(REASON_CANCELLED);
                return Err(Error::Denied);
            }
            let mut store = self.store.lock().map_err(|_| Error::Unavailable)?;
            store.work_router_poll_dispatch_inner(
                self.role,
                &self.request,
                &self.plan,
                self.offset,
                || (self.clock)(),
                || {
                    if self.cancel.flag.load(Ordering::Acquire) {
                        self.refuse(REASON_CANCELLED);
                        return Err(Error::Denied);
                    }
                    if started.elapsed() >= self.freshness {
                        return Err(Error::Denied);
                    }
                    self.polled.store(true, Ordering::Release);
                    Ok(poll())
                },
                self.receiver.as_ref().map(|r| (r, &self.peer)),
            )?
        })();
        // An exact receiver-busy pre-poll fence performed no transport operation.
        // Keep the same child, plan and attempt; re-enter the writer on its next
        // bounded wake rather than turning coordinator contention into revocation.
        if matches!(result, Err(Error::WorkReceiverBusy)) {
            return Ok(std::task::Poll::Pending);
        }
        result.map_err(|e| {
            self.refuse(if matches!(e, Error::DeadlineExceeded) {
                REASON_DEADLINE
            } else {
                REASON_DENIED
            });
            TransportError("work router dispatch fenced".into())
        })
    }
    fn recheck(&self) -> Duration {
        self.interval
    }
}

/// Writer-bound WorkRouter dispatcher. Each nonblocking transport poll runs
/// off reactor inside the same Store transaction as all local authorization
/// reads. Driver capacity survives caller drop and blocking-worker cleanup.
/// Private links remain refused: receiver, provider and return boundaries
/// still require their own qualification; this is not revoke-and-drain for
/// bytes already queued or transmitted to the remote peer.
#[derive(Clone)]
pub struct LiveDriver {
    receiver: Option<Arc<Mutex<coglet_runtime::RuntimeService>>>,
    clock: Arc<dyn Fn() -> WorkClock + Send + Sync>,
    receiver_clock_offset: Option<i64>,
    limits: LiveLimits,
    capacity: Arc<Semaphore>,
}

impl LiveDriver {
    /// `clock` must be a cheap, non-blocking trusted sample. It is sampled
    /// after writer acquisition and again after SQL before transport polling.
    pub fn new(
        clock: Arc<dyn Fn() -> WorkClock + Send + Sync>,
        receiver_clock_offset: Option<i64>,
        limits: LiveLimits,
    ) -> Result<Self> {
        if limits.max_in_flight == 0
            || limits.max_in_flight > 256
            || limits.check_interval.is_zero()
            || limits.freshness <= limits.check_interval
            || limits.freshness > Duration::from_secs(5)
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            receiver: None,
            clock,
            receiver_clock_offset,
            capacity: Arc::new(Semaphore::new(limits.max_in_flight)),
            limits,
        })
    }

    /// Select original receiver, not authority: every poll rechecks custody/time/policy.
    pub fn for_calibrated_receiver(
        mut self,
        receiver: Arc<Mutex<coglet_runtime::RuntimeService>>,
    ) -> Self {
        self.receiver = Some(receiver);
        self
    }

    /// Free driver slots (test/ops visibility).
    pub fn available(&self) -> usize {
        self.capacity.available_permits()
    }

    /// Dispatch ONE retained message. Order:
    /// 1 reserve driver capacity (full => `Error::Full`, NOTHING marked);
    /// 2 child driver (owns the permit until all I/O is finished/reset):
    ///   blocking `begin_dispatch` (durable `attempted` mark), then
    ///   `route_atomic` enclosing every transport poll in the Store writer;
    /// 3 outcome recorded by the child, so a dropped caller can neither
    ///   orphan active I/O nor lose the unknown effect.
    /// `Ok(Some(state))` is a recorded transport outcome; `Err(Denied|
    /// DeadlineExceeded)` means the live fence stopped it: before any poll the
    /// message is back to `prepared`, after a poll it is `unknown` and is
    /// only ever re-driven by `work_router_recover` with identical bytes.
    pub async fn dispatch(
        &self,
        store: &Arc<Mutex<Store>>,
        session: &PeeringSession,
        role: WorkRole,
        request: &str,
        kind: MsgKind,
    ) -> Result<Option<String>> {
        let permit = self
            .capacity
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Full)?;
        let cancel = Arc::new(Cancel {
            flag: AtomicBool::new(false),
        });
        let guard = CancelOnDrop(cancel.clone());
        let child = tokio::spawn(self.clone().run(
            permit,
            cancel,
            store.clone(),
            session.clone(),
            role,
            request.to_owned(),
            kind,
        ));
        let out = child.await.map_err(|_| Error::Unavailable)?;
        drop(guard);
        out
    }

    #[allow(clippy::too_many_arguments)]
    async fn run(
        self,
        _permit: tokio::sync::OwnedSemaphorePermit,
        cancel: Arc<Cancel>,
        store: Arc<Mutex<Store>>,
        session: PeeringSession,
        role: WorkRole,
        request: String,
        kind: MsgKind,
    ) -> Result<Option<String>> {
        // 2a durable begin, off the reactor. Capacity remains in this child.
        let begin = {
            let (s, r, c) = (store.clone(), request.clone(), self.clock.clone());
            let (ready, offset) = (session.is_mutually_enrolled(), self.receiver_clock_offset);
            let receiver = self.receiver.clone();
            let peer = session.clone();
            tokio::task::spawn_blocking(move || {
                let mut g = s.lock().map_err(|_| Error::Unavailable)?;
                let now = c();
                // Local atomic polling alone does not qualify the private
                // receiver/provider/return chain. Refuse before attempted.
                {
                    let tx =
                        g.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                    let (_, link) = guard_item(&tx, role, &r)?;
                    if link.private.is_some() {
                        return Err(Error::Denied);
                    }
                }
                // The Authority check is performed inside begin_dispatch's own
                // Immediate transactions; `true` carries no outside claim.
                g.begin_dispatch_impl(
                    role,
                    &r,
                    kind,
                    ready,
                    offset,
                    true,
                    &now,
                    receiver.as_ref().map(|r| (r, &peer)),
                )
            })
            .await
            .map_err(|_| Error::Unavailable)??
        };
        let Some((plan, _local_deadline)) = begin else {
            return Ok(None);
        };
        let fence = Arc::new(LiveFence {
            refused: AtomicU8::new(REASON_NONE),
            polled: AtomicBool::new(false),
            store: store.clone(),
            receiver: self.receiver.clone(),
            peer: session.clone(),
            role,
            request: request.clone(),
            plan: plan.clone(),
            offset: self.receiver_clock_offset,
            clock: self.clock.clone(),
            cancel: cancel.clone(),
            freshness: self.limits.freshness,
            interval: self.limits.check_interval,
            _permit,
        });
        // Never drop an uncancellable worker on a select/timeout. The fence
        // observes caller cancellation; each reset/drop worker is joined.
        let reply = session
            .route_atomic(plan.route.clone(), fence.clone())
            .await
            .ok();
        let got_reply = reply.is_some();
        let polled = fence.polled.load(Ordering::Acquire);
        let reason = fence.reason();
        // 3 record. Cancellation/refusal after any poll is UNKNOWN, never lost.
        let recorded = {
            let (s, p) = (store.clone(), plan.clone());
            tokio::task::spawn_blocking(move || {
                let mut g = s.lock().map_err(|_| Error::Unavailable)?;
                if reply.is_none() && !polled {
                    g.work_router_abort_unsent(role, &p)?;
                    Ok("prepared".to_owned())
                } else {
                    g.work_router_record_dispatch(role, &p, reply.as_ref())
                }
            })
            .await
            .map_err(|_| Error::Unavailable)??
        };
        // A reply that actually arrived is a recorded transport outcome even
        // if a refusal raced in right after it; only I/O the fence stopped
        // (no reply) reports the refusal.
        match (got_reply, reason) {
            (false, REASON_DEADLINE) => Err(Error::DeadlineExceeded),
            (false, REASON_DENIED | REASON_CANCELLED) => Err(Error::Denied),
            _ => Ok(Some(recorded)),
        }
    }
}
