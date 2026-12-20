//! Bounded off-reactor polling of the actual Session request future.
//! This is transport plumbing, not a memory authorization implementation.
#[cfg(test)]
#[path = "fenced_tests.rs"]
mod tests;
use super::*;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};
use tokio::sync::{Notify, OwnedSemaphorePermit};

/// Trusted-local current-authority owner for one pinned receiver operation.
/// `poll` must acquire its sole-Store writer, validate the exact request and all
/// current source/purpose/lifecycle gates, sample fresh time, call the callback
/// exactly once, and release the writer before returning Pending. It must not
/// wait on I/O, reenter Store/Authority, or treat a previous check as a lease.
/// Refusal must remain sticky for the operation. No implementation is supplied
/// here: installing this plumbing does not qualify private memory or a provider.
pub trait InboxFence: Send + Sync + 'static {
    fn poll(
        &self,
        request: &Value,
        poll: &mut dyn FnMut() -> Poll<Result<Value>>,
    ) -> Result<Poll<Result<Value>>>;

    /// Final current gate after all local decoding, including an absent result.
    /// Bind the exact original delivery ID, target, actor and optional ticket.
    fn check_return(&self, target: &str, scope: &Scope, id: &str) -> Result<()>;

    /// Validate decoded canonical bytes, or absence, before final authority check.
    fn check_line(&self, _line: Option<&[u8]>) -> Result<()> {
        Ok(())
    }

    /// Maximum interval without a wake before current gates are polled again.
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
struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

// Declaration order is custody: reset/drop I/O BEFORE releasing its slot,
// including when a detached JoinHandle drops a completed Pending result.
struct RetainedIo {
    io: Pin<Box<dyn Future<Output = Result<Value>> + Send>>,
    _capacity: Arc<OwnedSemaphorePermit>,
}

pub(super) async fn drive(
    request: Value,
    io: Pin<Box<dyn Future<Output = Result<Value>> + Send>>,
    fence: Arc<dyn InboxFence>,
    deadline: Instant,
    capacity: Arc<OwnedSemaphorePermit>,
) -> Result<Value> {
    let mut io = RetainedIo {
        io,
        _capacity: capacity.clone(),
    };
    let interval = fence.recheck();
    if interval.is_zero() || interval > Duration::from_secs(1) {
        return Err(InboxError::Invalid);
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel = Cancel(cancelled.clone());
    let wake = Arc::new(WakePoll(Notify::new()));
    loop {
        let (gate, request, cancel, wake_worker) = (
            fence.clone(),
            request.clone(),
            cancelled.clone(),
            wake.clone(),
        );
        // Both caller and worker retain capacity. Dropping/expiring the caller
        // cannot create unbounded detached workers blocked on a SQLite writer.
        let (next, outcome) = tokio::task::spawn_blocking(move || {
            let waker = Waker::from(wake_worker);
            let mut cx = Context::from_waker(&waker);
            let mut called = false;
            let result = gate.poll(&request, &mut || {
                if called {
                    return Poll::Ready(Err(InboxError::Invalid));
                }
                called = true;
                // This check runs AFTER writer acquisition and immediately
                // before polling actual Session I/O, never a JoinHandle proxy.
                if cancel.load(Ordering::Acquire) {
                    return Poll::Ready(Err(InboxError::Unavailable));
                }
                if Instant::now() >= deadline {
                    return Poll::Ready(Err(InboxError::Deadline));
                }
                io.io.as_mut().poll(&mut cx)
            });
            match result {
                Ok(Poll::Pending) => (Some(io), None),
                Ok(Poll::Ready(r)) => (None, Some(r)),
                Err(e) => (None, Some(Err(e))),
            }
            // On terminal/refusal, dropping the real request future invokes
            // the shared transport StreamGuard reset/stop(1). Queued bytes may
            // already have effects; only original-ID receipt can reconcile them.
        })
        .await
        .map_err(|_| InboxError::Unavailable)?;
        if let Some(outcome) = outcome {
            return outcome;
        }
        io = next.ok_or(InboxError::Unavailable)?;
        tokio::select! {
            _ = wake.0.notified() => {},
            _ = tokio::time::sleep(interval) => {},
            _ = tokio::time::sleep_until(deadline) => {},
        }
    }
}
