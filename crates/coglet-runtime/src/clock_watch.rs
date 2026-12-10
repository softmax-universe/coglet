//! Live custody of one actual runtime clock, never a configured timestamp pair.
use crate::{Result, RuntimeClockObservation, RuntimeService};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, TryLockError};

/// Process-local supervisor clock source. Binding never initializes an epoch or
/// opens a WAL. Every binding to one live service shares its observation floor
/// and sticky invalidation; dropping/rebinding a source cannot erase rollback.
/// This is evidence ONLY, not remote authentication or writer permission.
#[derive(Clone)]
pub struct RuntimeClockSource {
    inner: Arc<Source>,
}
struct Source {
    service: Arc<Mutex<RuntimeService>>,
    original: RuntimeClockObservation,
    invalid: AtomicBool,
}
#[derive(Default)]
pub(crate) struct WatchState {
    last: Option<RuntimeClockObservation>,
    invalid: bool,
}
impl RuntimeService {
    /// Called while the ORIGINAL service is borrowed. No recursive service lock.
    /// This process-local floor is shared across independently bound sources;
    /// reopened services have a new instance and cannot prove older emissions.
    pub(crate) fn watched_clock_observation(&self) -> Result<RuntimeClockObservation> {
        let mut state = self
            .clock_watch
            .lock()
            .map_err(|_| "runtime clock source poisoned")?;
        if state.invalid {
            return Err("runtime clock source invalidated".into());
        }
        match self.supervised_clock_observation() {
            Ok(next)
                if state.last.as_ref().is_none_or(|last| {
                    next.coglet() == last.coglet()
                        && next.anchor() == last.anchor()
                        && next.instance() == last.instance()
                        && next.logical_us() >= last.logical_us()
                        && next.continuous_us() >= last.continuous_us()
                }) =>
            {
                state.last = Some(next.clone());
                Ok(next)
            }
            Err(error) if state.last.is_none() => Err(error),
            _ => {
                state.invalid = true;
                Err("runtime clock source changed or rolled back".into())
            }
        }
    }
}

/// Exact committed action plus a fresh sample of its ORIGINAL live emitter.
/// Relies on the runtime's trusted Engine and authenticated recovery contract;
/// it is not an independent guest replay or assignment/effect permission.
/// Deliberately not serializable; clones retain the original source custody.
#[derive(Clone)]
pub struct RuntimeWorkObservation {
    action: serde_json::Value,
    sample: RuntimeClockObservation,
    source: RuntimeClockSource,
}
impl RuntimeWorkObservation {
    pub fn action(&self) -> &serde_json::Value {
        &self.action
    }
    pub fn sample(&self) -> &RuntimeClockObservation {
        &self.sample
    }
    /// Fresh revalidation; never renews or changes the immutable action.
    pub fn observe_current(&self) -> Result<Self> {
        self.source.observe_work_request(&self.action)
    }
}
impl RuntimeClockSource {
    /// Bind only an already-open native service with an established healthy
    /// epoch. Contention refuses this observation without invalidating the clock.
    pub fn bind(service: Arc<Mutex<RuntimeService>>) -> Result<Self> {
        let original = match service.try_lock() {
            Ok(runtime) => runtime.watched_clock_observation()?,
            Err(TryLockError::WouldBlock) => return Err("runtime clock source busy".into()),
            Err(TryLockError::Poisoned(_)) => return Err("runtime clock source poisoned".into()),
        };
        Ok(Self {
            inner: Arc::new(Source {
                service,
                original,
                invalid: AtomicBool::new(false),
            }),
        })
    }
    /// Sample the original service with a service-wide sticky monotonic floor.
    pub fn observe(&self) -> Result<RuntimeClockObservation> {
        self.with_observation(|_, sample| Ok(sample.clone()))
    }
    /// Bounded asynchronous sampling outside writer ownership. Only coordinator
    /// contention may retry; the original clock identity and deadlines remain unchanged.
    #[cfg(feature = "device")]
    pub async fn observe_when_ready(&self) -> Result<RuntimeClockObservation> {
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                match self.observe() {
                    Err(error) if error == "runtime clock source busy" => {
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await
                    }
                    result => return result,
                }
            }
        })
        .await
        .map_err(|_| "runtime clock source busy".to_owned())?
    }
    /// Require the exact committed intent.request, original correlation/tuple
    /// and origin-domain deadline. No journal backfill or new-instance adoption.
    pub fn observe_work_request(
        &self,
        action: &serde_json::Value,
    ) -> Result<RuntimeWorkObservation> {
        self.with_observation(|runtime, sample| {
            runtime.original_work_action(action, sample)?;
            Ok(RuntimeWorkObservation {
                action: action.clone(),
                sample: sample.clone(),
                source: self.clone(),
            })
        })
    }
    /// Resolve a digest-pinned original action without accepting caller-supplied
    /// tuple fields. Used by the inherited native supervisor control channel.
    /// The digest is over canonical ABI action CBOR, not JSON serialization.
    pub fn observe_work_request_pin(
        &self,
        id: &str,
        action_sha256: &str,
    ) -> Result<RuntimeWorkObservation> {
        self.with_observation(|runtime, sample| {
            let action = runtime.original_work_action_pin(id, action_sha256)?;
            runtime.original_work_action(&action, sample)?;
            Ok(RuntimeWorkObservation {
                action,
                sample: sample.clone(),
                source: self.clone(),
            })
        })
    }

    /// Join a surface-delivered binding to the unique original native emission,
    /// without mistaking its translated action deadline for the WAL deadline.
    pub fn observe_work_request_binding(
        &self,
        request: &str,
        binding_sha256: &str,
    ) -> Result<RuntimeWorkObservation> {
        self.with_observation(|runtime, sample| {
            let action = runtime.original_work_binding(request, binding_sha256)?;
            runtime.original_work_action(&action, sample)?;
            Ok(RuntimeWorkObservation {
                action,
                sample: sample.clone(),
                source: self.clone(),
            })
        })
    }

    fn with_observation<T>(
        &self,
        consume: impl FnOnce(&RuntimeService, &RuntimeClockObservation) -> Result<T>,
    ) -> Result<T> {
        if self.inner.invalid.load(Ordering::Acquire) {
            return Err("runtime clock source invalidated".into());
        }
        let runtime = match self.inner.service.try_lock() {
            Ok(runtime) => runtime,
            Err(TryLockError::WouldBlock) => return Err("runtime clock source busy".into()),
            Err(TryLockError::Poisoned(_)) => {
                self.inner.invalid.store(true, Ordering::Release);
                return Err("runtime clock source poisoned".into());
            }
        };
        let observed = runtime.watched_clock_observation();
        let sample = match observed {
            Ok(sample)
                if sample.coglet() == self.inner.original.coglet()
                    && sample.anchor() == self.inner.original.anchor()
                    && sample.instance() == self.inner.original.instance() =>
            {
                sample
            }
            Err(error) => {
                self.inner.invalid.store(true, Ordering::Release);
                return Err(error);
            }
            _ => {
                self.inner.invalid.store(true, Ordering::Release);
                return Err("runtime clock source changed or rolled back".into());
            }
        };
        consume(&runtime, &sample)
    }
    /// Equal timestamps/anchors do not substitute a request's retained source.
    pub fn same_source(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}
