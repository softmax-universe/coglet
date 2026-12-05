//! Bounded one-shot synchronous signing. Dropping a waiter cannot free its worker.
use crate::{Error, Result};
use tokio::sync::{OwnedSemaphorePermit, watch};
use tokio::time::Instant;

pub(super) struct Guard {
    cancelled: watch::Receiver<bool>,
    deadline: Instant,
}
impl Guard {
    pub(super) fn ready(&self) -> Result<()> {
        if *self.cancelled.borrow() {
            return Err(Error::Denied);
        }
        if Instant::now() >= self.deadline {
            return Err(Error::DeadlineExceeded);
        }
        Ok(())
    }
}
struct Cancel(watch::Sender<bool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}

pub(super) async fn run<T: Send + 'static>(
    permit: OwnedSemaphorePermit,
    deadline: Instant,
    work: impl FnOnce(&Guard) -> Result<T> + Send + 'static,
) -> Result<T> {
    let (cancel, cancelled) = watch::channel(false);
    let _cancel = Cancel(cancel);
    let child = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let guard = Guard {
            cancelled,
            deadline,
        };
        guard.ready()?;
        work(&guard)
    });
    tokio::time::timeout_at(deadline, child)
        .await
        .map_err(|_| Error::DeadlineExceeded)?
        .map_err(|_| Error::Unavailable)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::time::Duration;
    use tokio::sync::{Semaphore, oneshot};

    // A blocked synchronous signer must not block timers on a single-thread
    // reactor. Both abandonment paths retain worker capacity until real exit.
    async fn abandoned_signer(timeout: bool) {
        let capacity = Arc::new(Semaphore::new(1));
        let permit = capacity.clone().try_acquire_owned().unwrap();
        let retained = Arc::new(AtomicBool::new(false));
        let output = retained.clone();
        let (entered, started) = oneshot::channel();
        let (release, blocked) = mpsc::channel();
        let (exited, done) = oneshot::channel();
        let deadline = Instant::now()
            + if timeout {
                Duration::from_millis(150)
            } else {
                Duration::from_secs(5)
            };
        let waiter = tokio::spawn(run(permit, deadline, move |guard| {
            entered.send(()).unwrap();
            blocked.recv().unwrap();
            let result = guard.ready();
            if result.is_ok() {
                output.store(true, Ordering::SeqCst);
            }
            exited.send(()).unwrap();
            result
        }));
        started.await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert_eq!(capacity.available_permits(), 0);
        if timeout {
            assert!(matches!(
                waiter.await.unwrap(),
                Err(Error::DeadlineExceeded)
            ));
        } else {
            waiter.abort();
            assert!(waiter.await.unwrap_err().is_cancelled());
        }
        assert!(capacity.clone().try_acquire_owned().is_err());
        assert!(!retained.load(Ordering::SeqCst));
        release.send(()).unwrap();
        done.await.unwrap();
        let _returned = tokio::time::timeout(Duration::from_secs(1), capacity.acquire())
            .await
            .unwrap()
            .unwrap();
        assert!(!retained.load(Ordering::SeqCst));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn dropped_restore_signer_keeps_capacity_and_discards_output() {
        abandoned_signer(false).await;
    }
    #[tokio::test(flavor = "current_thread")]
    async fn timed_out_restore_signer_keeps_capacity_and_discards_output() {
        abandoned_signer(true).await;
    }
    #[tokio::test(flavor = "current_thread")]
    async fn expired_restore_signer_never_calls_callback() {
        let capacity = Arc::new(Semaphore::new(1));
        let result = run(
            capacity.clone().try_acquire_owned().unwrap(),
            Instant::now(),
            |_| -> Result<()> { panic!("expired callback invoked") },
        )
        .await;
        assert!(matches!(result, Err(Error::DeadlineExceeded)));
        let _returned = capacity.acquire().await.unwrap();
    }
}
