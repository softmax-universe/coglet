//! Live custody of one actual runtime clock, never a configured timestamp pair.
use crate::{Result, RuntimeClockObservation, RuntimeService};
use std::sync::{Arc, Mutex, TryLockError};

/// Process-local supervisor clock source. Binding does not initialize a clock,
/// change its epoch, or open a WAL. It retains the exact service supplied by its
/// native owner, including its original WAL custody. Clones share a monotonic
/// observation floor and sticky invalidation; they cannot renew an old permit.
///
/// This is local clock evidence ONLY, not remote peer authentication, Work
/// admission, or permission to execute/disclose anything. No serde/config
/// constructor exists. A restarted supervisor must admit NEW work against new
/// custody; this object is deliberately neither serializable nor recoverable.
#[derive(Clone)]
pub struct RuntimeClockSource {
    inner: Arc<Source>,
}
struct Source {
    service: Arc<Mutex<RuntimeService>>,
    state: Mutex<WatchState>,
}
struct WatchState {
    last: RuntimeClockObservation,
    invalid: bool,
}
impl RuntimeClockSource {
    /// Bind only an already-open native service with an established healthy
    /// epoch. Lock acquisition is nonblocking: transient contention refuses this
    /// observation without confusing it with an invalid clock. Call outside the
    /// runtime mutex; do not introduce a service -> source lock order.
    pub fn bind(service: Arc<Mutex<RuntimeService>>) -> Result<Self> {
        let first = match service.try_lock() {
            Ok(runtime) => runtime.supervised_clock_observation()?,
            Err(TryLockError::WouldBlock) => return Err("runtime clock source busy".into()),
            Err(TryLockError::Poisoned(_)) => return Err("runtime clock source poisoned".into()),
        };
        Ok(Self {
            inner: Arc::new(Source {
                service,
                state: Mutex::new(WatchState {
                    last: first,
                    invalid: false,
                }),
            }),
        })
    }

    /// Sample the ORIGINAL service and require its original coglet/anchor plus
    /// nondecreasing logical AND continuous clocks. A clock/source failure is
    /// sticky even if a subsequent sample looks healthy. In particular rollback
    /// above the durable runtime boundary must not silently restore authority.
    pub fn observe(&self) -> Result<RuntimeClockObservation> {
        let mut state = match self.inner.state.try_lock() {
            Ok(state) => state,
            Err(TryLockError::WouldBlock) => return Err("runtime clock source busy".into()),
            Err(TryLockError::Poisoned(_)) => return Err("runtime clock source poisoned".into()),
        };
        if state.invalid {
            return Err("runtime clock source invalidated".into());
        }
        let observed = match self.inner.service.try_lock() {
            Ok(runtime) => runtime.supervised_clock_observation(),
            Err(TryLockError::WouldBlock) => return Err("runtime clock source busy".into()),
            Err(TryLockError::Poisoned(_)) => Err("runtime clock source poisoned".into()),
        };
        match observed {
            Ok(next)
                if next.coglet() == state.last.coglet()
                    && next.anchor() == state.last.anchor()
                    && next.instance() == state.last.instance()
                    && next.logical_us() >= state.last.logical_us()
                    && next.continuous_us() >= state.last.continuous_us() =>
            {
                state.last = next.clone();
                Ok(next)
            }
            _ => {
                state.invalid = true;
                Err("runtime clock source changed or rolled back".into())
            }
        }
    }

    /// Identity comparison, not timestamp/manifest equality. A newly bound source
    /// (including one for the same retained anchor after restart) cannot replace
    /// a request's original observation custody. Clones retain the same custody.
    pub fn same_source(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}
