//! Barrier controls on the real authenticated transport, never synthesized replies.
use super::Kernel;
use coglet_proto::transport::{OperationHandler, RequestContext};
use serde_json::Value;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
pub(super) struct Stall<K> {
    pub kernel: K,
    pub phase: AtomicUsize,
    pub entered: tokio::sync::Notify,
    pub release: std::sync::Mutex<Arc<tokio::sync::Semaphore>>,
    pub submissions: AtomicUsize,
}
impl<K: Kernel> Stall<K> {
    pub fn new(kernel: K) -> Arc<Self> {
        Arc::new(Self {
            kernel,
            phase: AtomicUsize::new(0),
            entered: tokio::sync::Notify::new(),
            release: std::sync::Mutex::new(Arc::new(tokio::sync::Semaphore::new(0))),
            submissions: AtomicUsize::new(0),
        })
    }
}
impl<K: Kernel> OperationHandler for Stall<K> {
    fn handle<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let release = self.release.lock().unwrap().clone();
            let phase = if request["method"] == "hub.events" {
                if request["params"]["events"].as_array().unwrap().is_empty() {
                    1
                } else {
                    self.submissions.fetch_add(1, Ordering::SeqCst);
                    2
                }
            } else {
                0
            };
            let stalled = phase != 0
                && self
                    .phase
                    .compare_exchange(phase, 0, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok();
            // Submission stall holds the ACK, not a cancellable fiction of storage.
            if stalled && phase == 1 {
                self.entered.notify_one();
                release.acquire().await.unwrap().forget();
            }
            let reply = self.kernel.handle(context, request).await;
            if stalled && phase == 2 {
                self.entered.notify_one();
                release.acquire().await.unwrap().forget();
            }
            reply
        })
    }
}
