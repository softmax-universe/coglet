//! Service-owned provider admission and retirement. No serving entry point and
//! no RemainingAuthority implementation: this does not qualify private ingress.
use super::*;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, oneshot},
    task::{Id, JoinSet},
};

type RunResult = std::result::Result<Outcome, RunError>;

/// All original invocation resources move into the blocking owner. In particular,
/// a concrete child authority must OWN its runtime/root/WAL, not a saved receipt.
/// The extra cancellation here never replaces independently current Work checks.
pub(super) struct Invocation<A, S, C> {
    pub store: Store,
    pub session: CurrentSession,
    pub witness: Witness,
    pub intent: Intent,
    pub call: Call,
    /// Moved exactly once into preparation, while the resource owner stays intact.
    pub config: Option<HttpConfig>,
    pub secrets: S,
    pub authority: A,
    pub clock: C,
    pub deadline: Instant,
}

/// Diagnostic completion contains no reply or private data. Dropping a waiter
/// requests cancellation; it cannot abort or detach the service's I/O owner.
pub(super) struct Attempt {
    cancel: Arc<AtomicBool>,
    completed: oneshot::Receiver<RunResult>,
}
impl Attempt {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
    pub async fn completion(
        &mut self,
    ) -> std::result::Result<RunResult, oneshot::error::RecvError> {
        (&mut self.completed).await
    }
}
impl Drop for Attempt {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Field order is a safety invariant on return AND unwind: all invocation-owned
/// resources retire before service custody and, finally, the admission slot.
struct Worker<J, K> {
    invocation: J,
    _custody: Arc<K>,
    _slot: OwnedSemaphorePermit,
}

/// The embedding service transfers its actual exclusive lease into K. A borrowed
/// marker is insufficient. Every queued/running worker retains that custody even
/// if the async supervisor is dropped. Only completed drain certifies retirement.
pub(super) struct Driver<K> {
    custody: Arc<K>,
    slots: Arc<Semaphore>,
    limit: usize,
    tasks: JoinSet<()>,
    active: HashMap<Id, Arc<AtomicBool>>,
    closed: bool,
    panicked: bool,
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum AdmissionError {
    Closed,
    Full,
}
#[derive(Debug, PartialEq, Eq)]
pub(super) struct WorkerPanicked;

impl<K: Send + Sync + 'static> Driver<K> {
    pub fn new(limit: usize, custody: K) -> Result<Self> {
        if !(1..=128).contains(&limit) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            custody: Arc::new(custody),
            slots: Arc::new(Semaphore::new(limit)),
            limit,
            tasks: JoinSet::new(),
            active: HashMap::new(),
            closed: false,
            panicked: false,
        })
    }

    fn joined(&mut self, result: std::result::Result<(Id, ()), tokio::task::JoinError>) {
        let id = match result {
            Ok((id, ())) => id,
            Err(error) => {
                // Never format/forward a potentially private panic payload.
                self.panicked = true;
                error.id()
            }
        };
        self.active.remove(&id);
    }

    pub fn submit<A, S, C>(
        &mut self,
        invocation: Invocation<A, S, C>,
    ) -> std::result::Result<Attempt, AdmissionError>
    where
        A: RemainingAuthority + Send + 'static,
        S: SecretStore + Send + 'static,
        C: Fn() -> Option<u64> + Send + 'static,
    {
        if self.closed {
            return Err(AdmissionError::Closed);
        }
        while let Some(result) = self.tasks.try_join_next_with_id() {
            self.joined(result);
        }
        // A released permit can precede task-completion publication. Bound the
        // retained task/cancel registry separately rather than assuming equality.
        if self.active.len() >= self.limit {
            return Err(AdmissionError::Full);
        }
        let slot = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| AdmissionError::Full)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (finished, completed) = oneshot::channel();
        let mut worker = Worker {
            invocation,
            _custody: self.custody.clone(),
            _slot: slot,
        };
        // NO await/cancellation point between reservation, spawn and registration.
        let task = self.tasks.spawn_blocking(move || {
            let job = &mut worker.invocation;
            let control = Control {
                deadline: job.deadline,
                cancelled: &worker_cancel,
            };
            let result = match job.config.take() {
                Some(config) => execute(
                    &mut job.store,
                    &job.session,
                    &job.witness,
                    &job.intent,
                    &job.call,
                    config,
                    &mut job.secrets,
                    &control,
                    &mut job.authority,
                    &job.clock,
                ),
                None => Err(RunError::NotClaimed),
            };
            // completion cannot race resource destruction; send failure is normal
            // caller abandonment, never a reason to panic or resend an attempt.
            drop(worker);
            let _ = finished.send(result);
        });
        self.active.insert(task.id(), cancel.clone());
        Ok(Attempt { cancel, completed })
    }

    /// Idempotent and cancellation-safe. Dropping this future leaves all pending
    /// joins in self, with admission closed and cancellation already irreversible.
    /// A blocked secret lookup/destructor can delay drain; never claim otherwise.
    pub async fn drain(&mut self) -> std::result::Result<(), WorkerPanicked> {
        self.close();
        while let Some(result) = self.tasks.join_next_with_id().await {
            self.joined(result);
        }
        if self.panicked {
            Err(WorkerPanicked)
        } else {
            Ok(())
        }
    }
}
impl<K> Driver<K> {
    #[cfg(test)]
    pub(super) fn available(&self) -> usize {
        self.slots.available_permits()
    }

    fn close(&mut self) {
        self.closed = true;
        self.slots.close();
        for cancel in self.active.values() {
            cancel.store(true, Ordering::Release);
        }
    }
}
impl<K> Drop for Driver<K> {
    fn drop(&mut self) {
        // JoinSet abort cannot stop a running blocking task. Its worker retains
        // the original resources/lease; Drop is NOT successful synchronous drain.
        self.close();
    }
}
