//! Off-reactor, writer-bound polling. No transaction is held across Pending.
use super::*;
use std::task::{Context, Poll, Wake, Waker};
use tokio::sync::Notify;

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
    fn recheck(&self) -> Duration;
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
        validate_peering("peer-route", &request).map_err(err)?;
        if fence.recheck().is_zero() {
            return Err(err("zero atomic route recheck"));
        }
        let corr = request["correlation_id"].clone();
        let session = self.clone();
        let mut io = Box::pin(async move { session.exchange_io(&request).await });
        let wake = Arc::new(WakePoll(Notify::new()));
        let expires = Instant::now() + DEFAULT_STREAM_TIMEOUT;
        loop {
            let (gate, session, wake_worker) = (fence.clone(), self.clone(), wake.clone());
            let (next, outcome) = tokio::task::spawn_blocking(move || {
                let waker = Waker::from(wake_worker);
                let mut cx = Context::from_waker(&waker);
                let result = gate.poll(&mut || {
                    // Recheck after writer acquisition, immediately before I/O.
                    if !session.is_mutually_enrolled() || Instant::now() >= expires {
                        return Poll::Ready(Err(err("atomic peering session expired or revoked")));
                    }
                    io.as_mut().poll(&mut cx)
                });
                match result {
                    Ok(Poll::Pending) => (Some(io), None),
                    Ok(Poll::Ready(r)) => (None, Some(r)),
                    Err(e) => (None, Some(Err(e))),
                }
                // io drops here on terminal/refusal, resetting StreamGuard(1).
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
            io = next.expect("pending retains I/O");
            tokio::select! {
                _ = wake.0.notified() => {},
                _ = tokio::time::sleep(fence.recheck()) => {},
            }
        }
    }
}
