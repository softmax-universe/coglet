//! Worker-custody controls, not private wire/provider qualification.
use super::*;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

type Order = Arc<Mutex<Vec<&'static str>>>;
struct ProbeIo {
    order: Order,
    ready: bool,
}
impl Future for ProbeIo {
    type Output = Result<Value, TransportError>;
    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
        if self.ready {
            Poll::Ready(Ok(Value::Null))
        } else {
            Poll::Pending
        }
    }
}
impl Drop for ProbeIo {
    fn drop(&mut self) {
        self.order.lock().unwrap().push("io");
    }
}
struct Fence {
    order: Order,
    deny: AtomicBool,
    barrier: Option<(
        std::sync::mpsc::SyncSender<()>,
        Mutex<std::sync::mpsc::Receiver<()>>,
    )>,
    _permit: OwnedSemaphorePermit,
}
impl AtomicRouteFence for Fence {
    fn poll(
        &self,
        poll: &mut dyn FnMut() -> Poll<Result<Value, TransportError>>,
    ) -> Result<Poll<Result<Value, TransportError>>, TransportError> {
        if let Some((entered, release)) = &self.barrier {
            entered.send(()).unwrap();
            release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }
        if self.deny.load(Ordering::Acquire) {
            Err(err("test refusal"))
        } else {
            Ok(poll())
        }
    }
    fn recheck(&self) -> Duration {
        Duration::from_millis(10)
    }
}
impl Drop for Fence {
    fn drop(&mut self) {
        self.order.lock().unwrap().push("fence");
    }
}
fn owned(
    ready: bool,
    deny: bool,
    barrier: Option<(
        std::sync::mpsc::SyncSender<()>,
        Mutex<std::sync::mpsc::Receiver<()>>,
    )>,
) -> (OwnedRoute<ProbeIo>, Arc<Semaphore>, Order) {
    let slots = Arc::new(Semaphore::new(1));
    let order = Arc::new(Mutex::new(Vec::new()));
    let route = OwnedRoute {
        io: Box::pin(ProbeIo {
            order: order.clone(),
            ready,
        }),
        fence: Arc::new(Fence {
            order: order.clone(),
            deny: AtomicBool::new(deny),
            barrier,
            _permit: slots.clone().try_acquire_owned().unwrap(),
        }),
    };
    (route, slots, order)
}
fn waker() -> Waker {
    Waker::from(Arc::new(WakePoll(Notify::new())))
}

#[tokio::test]
async fn queued_pending_worker_retains_capacity_until_io_destruction() {
    let (route, slots, order) = owned(false, false, None);
    let worker = tokio::task::spawn_blocking(move || route.poll_once(waker(), || true));
    tokio::time::timeout(Duration::from_secs(5), async {
        while !worker.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // The worker returned Pending, but nobody consumed its queued output yet.
    assert_eq!(slots.available_permits(), 0);
    assert!(order.lock().unwrap().is_empty());
    let result = worker.await.unwrap();
    assert!(result.0.is_some());
    assert!(result.1.is_none());
    assert_eq!(slots.available_permits(), 0);
    drop(result);
    assert_eq!(slots.available_permits(), 1);
    assert_eq!(*order.lock().unwrap(), ["io", "fence"]);
}

#[tokio::test]
async fn abandoned_blocking_worker_releases_capacity_only_after_pending_io_destruction() {
    let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
    let (route, slots, order) = owned(false, false, Some((entered_tx, Mutex::new(release_rx))));
    let worker = tokio::task::spawn_blocking(move || route.poll_once(waker(), || true));
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(worker); // Like dropping route_atomic while its writer-bound poll runs.
    assert_eq!(slots.available_permits(), 0);
    assert!(order.lock().unwrap().is_empty());
    release_tx.send(()).unwrap();
    let recovered = tokio::time::timeout(Duration::from_secs(5), slots.clone().acquire_owned())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(*order.lock().unwrap(), ["io", "fence"]);
    drop(recovered);
    assert_eq!(slots.available_permits(), 1);
}

#[test]
fn terminal_and_refused_worker_destroy_io_before_releasing_capacity() {
    for (ready, deny, session_ready) in [
        (true, false, true),
        (false, true, true),
        (false, false, false),
    ] {
        let (route, slots, order) = owned(ready, deny, None);
        let result = route.poll_once(waker(), || session_ready);
        assert!(result.0.is_none());
        assert_eq!(result.1.unwrap().is_ok(), ready && !deny && session_ready);
        assert_eq!(slots.available_permits(), 1);
        assert_eq!(*order.lock().unwrap(), ["io", "fence"]);
    }
}
