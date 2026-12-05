//! Capacity/cancellation component controls; real encrypted I/O lives in
//! tests/session_inbox/fenced.rs. A blocked test fence is not private authority.
use super::*;
use std::sync::{Condvar, Mutex, atomic::AtomicUsize};
use tokio::sync::{Semaphore, mpsc};

struct Blocked {
    entered: mpsc::UnboundedSender<()>,
    release: (Mutex<bool>, Condvar),
}
impl Blocked {
    fn release(&self) {
        *self.release.0.lock().unwrap() = true;
        self.release.1.notify_all();
    }
}
struct Release(Arc<Blocked>);
impl Drop for Release {
    fn drop(&mut self) {
        self.0.release();
    }
}
impl InboxFence for Blocked {
    fn poll(
        &self,
        _: &Value,
        poll: &mut dyn FnMut() -> Poll<Result<Value>>,
    ) -> Result<Poll<Result<Value>>> {
        self.entered.send(()).unwrap();
        let mut released = self.release.0.lock().unwrap();
        while !*released {
            released = self.release.1.wait(released).unwrap();
        }
        Ok(poll())
    }
    fn check_return(&self, _: &str, _: &Scope, _: &str) -> Result<()> {
        Ok(())
    }
    fn recheck(&self) -> Duration {
        Duration::from_millis(1)
    }
}
// Keep the test callback itself a literal one-step future.
struct Counted {
    polls: Arc<AtomicUsize>,
    drops: Arc<AtomicUsize>,
}
impl Future for Counted {
    type Output = Result<Value>;
    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
        self.polls.fetch_add(1, Ordering::SeqCst);
        Poll::Ready(Ok(Value::Null))
    }
}
impl Drop for Counted {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropped_callers_retain_all_blocked_worker_slots_and_never_poll_io() {
    let slots = Arc::new(Semaphore::new(4));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let gate = Arc::new(Blocked {
        entered: tx,
        release: (Mutex::new(false), Condvar::new()),
    });
    let release = Release(gate.clone());
    let polls = Arc::new(AtomicUsize::new(0));
    let drops = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for _ in 0..4 {
        let capacity = Arc::new(slots.clone().try_acquire_owned().unwrap());
        let io = Box::pin(Counted {
            polls: polls.clone(),
            drops: drops.clone(),
        });
        tasks.push(tokio::spawn(drive(
            json!({}),
            io,
            gate.clone(),
            Instant::now() + Duration::from_secs(5),
            capacity,
        )));
    }
    for _ in 0..4 {
        tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
    }
    for task in tasks {
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }
    assert_eq!(slots.available_permits(), 0);
    assert!(slots.clone().try_acquire_owned().is_err());
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    drop(release);
    // A capacity slot returns only after its original worker dropped the request.
    let mut retained = Vec::new();
    for _ in 0..4 {
        retained.push(
            tokio::time::timeout(Duration::from_secs(3), slots.clone().acquire_owned())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    assert_eq!(polls.load(Ordering::SeqCst), 0);
    assert_eq!(drops.load(Ordering::SeqCst), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deadline_after_blocked_writer_never_polls_io() {
    let slots = Arc::new(Semaphore::new(1));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let gate = Arc::new(Blocked {
        entered: tx,
        release: (Mutex::new(false), Condvar::new()),
    });
    let release = Release(gate.clone());
    let polls = Arc::new(AtomicUsize::new(0));
    let drops = Arc::new(AtomicUsize::new(0));
    let deadline = Instant::now() + Duration::from_millis(100);
    let io = Box::pin(Counted {
        polls: polls.clone(),
        drops: drops.clone(),
    });
    let task = tokio::spawn(drive(
        json!({}),
        io,
        gate,
        deadline,
        Arc::new(slots.clone().try_acquire_owned().unwrap()),
    ));
    tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap();
    tokio::time::sleep_until(deadline).await;
    drop(release);
    assert_eq!(task.await.unwrap(), Err(InboxError::Deadline));
    assert_eq!(polls.load(Ordering::SeqCst), 0);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(slots.available_permits(), 1);
}
