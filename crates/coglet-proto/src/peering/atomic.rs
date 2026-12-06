//! Off-reactor, writer-bound polling. No transaction is held across Pending.
use super::*;
use std::task::{Context, Poll, Wake, Waker};
use tokio::sync::Notify;

#[cfg(test)]
#[path = "atomic_custody_tests.rs"]
mod custody_tests;

/// Trusted local owner of the authorization boundary for one transport poll.
/// Implementations acquire their writer, rederive current authority and sample
/// time before calling `poll` exactly once, and release it before returning.
/// This runs on a blocking worker, never the reactor. `poll` MUST NOT wait.
/// Refusal must be sticky. Retain capacity in this owner: dropping an async
/// waiter cannot cancel a blocking worker that is already waiting for a writer.
pub trait AtomicRouteFence: Send + Sync + 'static {
    fn poll(
        &self,
        poll: &mut dyn FnMut() -> Poll<Result<Value, TransportError>>,
    ) -> Result<Poll<Result<Value, TransportError>>, TransportError>;
    /// Queue-inclusive start instant supplied before spawn_blocking. Legacy
    /// component fences may keep their existing policy via the default.
    fn poll_queued(
        &self,
        _enqueued: std::time::Instant,
        poll: &mut dyn FnMut() -> Poll<Result<Value, TransportError>>,
    ) -> Result<Poll<Result<Value, TransportError>>, TransportError> {
        self.poll(poll)
    }
    fn recheck(&self) -> Duration;
    /// Called only after the ordered I/O owner retains this fence, before any
    /// validation or poll. That owner destroys all I/O before releasing it.
    fn transport_attached(&self) {}
}

// A Pending worker result owns both the stream future and the fence. A caller
// may disappear while the result is queued in a JoinHandle. Retaining the fence
// only in the worker closure releases capacity before that queued I/O is reset.
// Field order is intentional: destroy/reset I/O BEFORE releasing fence capacity.
struct OwnedRoute<F> {
    io: Pin<Box<F>>,
    fence: Arc<dyn AtomicRouteFence>,
}

type RoutePoll<F> = (Option<OwnedRoute<F>>, Option<Result<Value, TransportError>>);
impl<F: Future<Output = Result<Value, TransportError>>> OwnedRoute<F> {
    fn new(io: F, fence: Arc<dyn AtomicRouteFence>) -> Self {
        let owned = Self {
            io: Box::pin(io),
            fence,
        };
        owned.fence.transport_attached();
        owned
    }
    fn poll_once(
        mut self,
        waker: Waker,
        enqueued: std::time::Instant,
        mut ready: impl FnMut() -> bool,
    ) -> RoutePoll<F> {
        let gate = self.fence.clone();
        let mut cx = Context::from_waker(&waker);
        let result = gate.poll_queued(enqueued, &mut || {
            if !ready() {
                return Poll::Ready(Err(err("atomic peering session expired or revoked")));
            }
            self.io.as_mut().poll(&mut cx)
        });
        match result {
            Ok(Poll::Pending) => (Some(self), None),
            Ok(Poll::Ready(r)) => (None, Some(r)),
            Err(e) => (None, Some(Err(e))),
        }
        // Terminal/refused self drops here: I/O resets before fence capacity.
    }
}

struct WakePoll(Notify);
impl Wake for WakePoll {
    fn wake(self: Arc<Self>) {
        self.0.notify_one();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.notify_one();
    }
}

impl PeeringSession {
    /// Like `route_fenced`, but the fence encloses the actual nonblocking I/O
    /// poll on a blocking worker. Each worker is joined, including on refusal;
    /// there is no detached timeout worker. Deadline/cancellation belong in the
    /// fence. A Pending poll releases the writer before waiting for a wake or
    /// recheck. Dropping this future may leave ONE worker finishing; that worker
    /// retains the fence/capacity and drops/reset-stops its abandoned streams.
    /// Already transmitted bytes cannot be retracted; ambiguous effects remain
    /// subject to original-ID receipt reconciliation.
    pub async fn route_atomic(
        &self,
        request: Value,
        fence: Arc<dyn AtomicRouteFence>,
    ) -> Result<Value, TransportError> {
        let corr = request["correlation_id"].clone();
        let validation = validate_peering("peer-route", &request).map_err(err);
        let session = self.clone();
        let mut owned = OwnedRoute::new(
            async move { session.exchange_io_mode(&request, true).await },
            fence,
        );
        // Even validation refusal retires through the same ordered owner. An
        // unpolled exchange has no separately owned streams or queued bytes.
        validation?;
        if owned.fence.recheck().is_zero() {
            return Err(err("zero atomic route recheck"));
        }
        let wake = Arc::new(WakePoll(Notify::new()));
        let expires = Instant::now() + DEFAULT_STREAM_TIMEOUT;
        loop {
            let (session, wake_worker) = (self.clone(), wake.clone());
            let enqueued = std::time::Instant::now();
            let (next, outcome) = tokio::task::spawn_blocking(move || {
                owned.poll_once(Waker::from(wake_worker), enqueued, || {
                    // Recheck after writer acquisition, immediately before I/O.
                    session.is_mutually_enrolled() && Instant::now() < expires
                })
            })
            .await
            .map_err(err)?;
            if let Some(result) = outcome {
                let reply = result?;
                match reply["method"].as_str() {
                    Some("peer.accepted") => validate_peering("peer-accepted", &reply),
                    Some("peer.failure") => validate_peering("peer-failure", &reply),
                    _ => Err("unexpected reply to peer.route".into()),
                }
                .map_err(err)?;
                if reply["correlation_id"] != corr {
                    return Err(err("peer.route correlation mismatch"));
                }
                return Ok(reply);
            }
            owned = next.expect("pending retains I/O and fence capacity");
            tokio::select! {
                _ = wake.0.notified() => {},
                _ = tokio::time::sleep(owned.fence.recheck()) => {},
            }
        }
    }
}
