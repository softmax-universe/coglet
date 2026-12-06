//! Metadata-only original invocation binding; never a token or durable receipt.
use super::*;
use coglet_proto::transport::{PublicationRefused, ReplyPublication};
use std::{result::Result, sync::Weak};

pub(super) struct Binding {
    invocation: Weak<()>,
    peer: EndpointId,
    generation: u64,
    deadline: tokio::time::Instant,
    expires: u64,
}
impl Binding {
    pub(super) fn new(c: &RequestContext, generation: u64, expires: u64) -> Self {
        Self {
            invocation: Arc::downgrade(&c.invocation),
            peer: c.peer,
            generation,
            deadline: c.deadline,
            expires,
        }
    }
    pub(super) fn live(&self) -> bool {
        self.invocation.strong_count() != 0 && self.deadline > tokio::time::Instant::now()
    }
}
pub(super) struct Publication {
    pub changed: tokio::sync::watch::Receiver<u64>,
    pub state: Arc<Mutex<State>>,
    pub boundary: Arc<Mutex<DispatchFence>>,
    pub context: RequestContext,
}
impl ReplyPublication for Publication {
    fn with_poll(
        &self,
        poll: &mut dyn FnMut() -> Result<(), PublicationRefused>,
    ) -> Result<(), PublicationRefused> {
        let s = self.state.lock().map_err(|_| PublicationRefused)?;
        let fence = self.boundary.lock().map_err(|_| PublicationRefused)?;
        let b = s
            .realtime_replies
            .iter()
            .find(|b| {
                b.invocation
                    .ptr_eq(&Arc::downgrade(&self.context.invocation))
            })
            .ok_or(PublicationRefused)?;
        if !b.live()
            || b.peer != self.context.peer
            || self.context.local != s.hub
            || fence.revoked.contains(&b.peer)
        {
            return Err(PublicationRefused);
        }
        let (now, _) = s
            .authorize_realtime(b.peer, Some(b.generation))
            .map_err(|_| PublicationRefused)?;
        // Authorization may block (Authority SQL); re-check the original request
        // deadline and token expiry after it, immediately before the actual poll.
        if now >= b.expires || !b.live() {
            return Err(PublicationRefused);
        }
        // State -> boundary is shared with operator configuration/revocation.
        // The actual poll and FIN run here; Pending releases both guards.
        poll()
    }
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        let mut changed = self.changed.clone();
        Box::pin(async move {
            tokio::select! {
                _ = tokio::time::sleep_until(self.context.deadline) => {},
                _ = changed.changed() => {},
            }
        })
    }
}
