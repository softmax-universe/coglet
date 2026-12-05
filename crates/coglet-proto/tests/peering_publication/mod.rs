//! Real encrypted peering transport with synthetic publication policy only.
//! NOT installed private ingress, durable Authority revoke/drain or provider proof.
use super::*;
use coglet_proto::{
    peering::PeeringRouteReply,
    transport::{PublicationRefused, ReplyPublication},
};
use std::sync::{Condvar, Mutex, atomic::AtomicBool};

#[derive(Default)]
struct State {
    refuse: AtomicBool,
    cancel: AtomicBool,
    active: AtomicUsize,
    polls: AtomicUsize,
    io_polls: AtomicUsize,
    pending: AtomicUsize,
    acknowledged: AtomicUsize,
    dropped: AtomicUsize,
    entered: AtomicBool,
    hold: Mutex<bool>,
    release: Condvar,
    cancelled: tokio::sync::Notify,
}
struct ReleaseOnDrop(Arc<State>);
impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        *self.0.hold.lock().unwrap() = false;
        self.0.release.notify_all();
    }
}
struct Registration(Arc<State>);
impl Drop for Registration {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
        self.0.dropped.fetch_add(1, Ordering::SeqCst);
    }
}
impl ReplyPublication for Registration {
    fn with_poll(
        &self,
        poll: &mut dyn FnMut() -> Result<(), PublicationRefused>,
    ) -> Result<(), PublicationRefused> {
        self.0.polls.fetch_add(1, Ordering::SeqCst);
        let mut hold = self.0.hold.lock().unwrap();
        self.0.entered.store(true, Ordering::SeqCst);
        while *hold {
            hold = self.0.release.wait(hold).unwrap();
        }
        // Deliberately resample after the blocking boundary. A cancellation
        // while this worker is held must not authorize a late write.
        if self.0.refuse.load(Ordering::SeqCst) || self.0.cancel.load(Ordering::SeqCst) {
            return Err(PublicationRefused);
        }
        self.0.io_polls.fetch_add(1, Ordering::SeqCst);
        poll()
    }
    fn pending(&self) {
        self.0.pending.fetch_add(1, Ordering::SeqCst);
    }
    fn acknowledged(&self) {
        self.0.acknowledged.fetch_add(1, Ordering::SeqCst);
    }
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            loop {
                let notification = self.0.cancelled.notified();
                if self.0.cancel.load(Ordering::SeqCst) {
                    return;
                }
                notification.await;
            }
        })
    }
}
struct Handler {
    states: Vec<Arc<State>>,
    next: AtomicUsize,
    wrong_correlation: bool,
    failure: bool,
}
impl PeeringHandler for Handler {
    fn handle_enroll<'a>(
        &'a self,
        _ctx: PeeringContext,
        req: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move { peer_enrolled(req["correlation_id"].as_str().unwrap()) })
    }
    fn handle_route<'a>(
        &'a self,
        _ctx: PeeringContext,
        _req: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        panic!("guarded route must not fall back to ordinary handler")
    }
    fn handle_route_reply<'a>(
        &'a self,
        ctx: PeeringContext,
        req: Value,
    ) -> Pin<Box<dyn Future<Output = PeeringRouteReply> + Send + 'a>> {
        Box::pin(async move {
            assert!(ctx.mutual_enrolled);
            let corr = if self.wrong_correlation {
                "ff".repeat(16)
            } else {
                req["correlation_id"].as_str().unwrap().to_owned()
            };
            let reply = if self.failure {
                peer_failure(&corr, "permission_denied", false)
            } else {
                peer_accepted(&corr)
            };
            let state = self.states[self.next.fetch_add(1, Ordering::SeqCst)].clone();
            state.active.fetch_add(1, Ordering::SeqCst);
            PeeringRouteReply::guarded(reply, Arc::new(Registration(state)))
        })
    }
}
async fn until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("bounded publication observation");
}
async fn pair(state: Arc<State>, wrong_correlation: bool, failure: bool) -> PeerPair {
    pairs(vec![state], wrong_correlation, failure).await
}
async fn pairs(states: Vec<Arc<State>>, wrong_correlation: bool, failure: bool) -> PeerPair {
    pairs_window(states, wrong_correlation, failure, None).await
}
async fn pairs_window(
    states: Vec<Arc<State>>,
    wrong_correlation: bool,
    failure: bool,
    window: Option<u32>,
) -> PeerPair {
    let pair = PeerPair::with_handler_window(
        Some(Arc::new(Handler {
            states,
            next: AtomicUsize::new(0),
            wrong_correlation,
            failure,
        })),
        window,
    )
    .await;
    let (a, b) = (pair.a_ep.id(), pair.b_ep.id());
    let reply = pair
        .session_a
        .enroll(enroll_frame(
            &"c1".repeat(16),
            &pair.household,
            a,
            b,
            a,
            json!(["0.1"]),
        ))
        .await
        .unwrap();
    assert_eq!(reply["method"], "peer.enrolled");
    let reply = pair
        .session_b
        .enroll(enroll_frame(
            &"c2".repeat(16),
            &pair.household,
            b,
            a,
            a,
            json!(["0.1"]),
        ))
        .await
        .unwrap();
    assert_eq!(reply["method"], "peer.enrolled");
    assert!(pair.session_a.is_mutually_enrolled());
    assert!(pair.session_b.is_mutually_enrolled());
    pair
}
async fn begin(pair: &PeerPair) -> iroh::endpoint::RecvStream {
    let (mut send, recv) = pair.raw_a.open_bi().await.unwrap();
    write_frame(
        &mut send,
        &route_frame(
            &"d1".repeat(16),
            &pair.household,
            pair.a_ep.id(),
            pair.b_ep.id(),
        ),
    )
    .await
    .unwrap();
    send.finish().unwrap();
    recv
}
async fn reset(mut recv: iroh::endpoint::RecvStream) {
    let outcome = tokio::time::timeout(Duration::from_secs(5), recv.read_to_end(4096))
        .await
        .expect("publication must terminate");
    match outcome {
        Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) => {
            assert_eq!(code, 1u32.into());
        }
        other => panic!("expected exact reset(1), not an ordinary reply: {other:?}"),
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guarded_peering_success_and_failure_are_exact_and_acknowledged() {
    for failure in [false, true] {
        let state = Arc::new(State::default());
        let pair = pair(state.clone(), false, failure).await;
        let mut recv = begin(&pair).await;
        let reply = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut recv))
            .await
            .unwrap()
            .unwrap();
        let expected = if failure {
            peer_failure(&"d1".repeat(16), "permission_denied", false)
        } else {
            peer_accepted(&"d1".repeat(16))
        };
        assert_eq!(reply, expected);
        assert!(recv.read_to_end(1).await.unwrap().is_empty());
        until(|| state.dropped.load(Ordering::SeqCst) == 1).await;
        assert_eq!(state.active.load(Ordering::SeqCst), 0);
        assert!(state.polls.load(Ordering::SeqCst) > 0);
        assert_eq!(state.acknowledged.load(Ordering::SeqCst), 1);
        pair.close().await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guarded_peering_refuses_first_write_without_ordinary_fallback() {
    let state = Arc::new(State::default());
    state.refuse.store(true, Ordering::SeqCst);
    let pair = pair(state.clone(), false, false).await;
    reset(begin(&pair).await).await;
    until(|| state.dropped.load(Ordering::SeqCst) == 1).await;
    assert_eq!(state.polls.load(Ordering::SeqCst), 1);
    assert_eq!(state.acknowledged.load(Ordering::SeqCst), 0);
    pair.close().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guarded_peering_validates_correlation_before_any_publication_poll() {
    let state = Arc::new(State::default());
    let pair = pair(state.clone(), true, false).await;
    reset(begin(&pair).await).await;
    until(|| state.dropped.load(Ordering::SeqCst) == 1).await;
    assert_eq!(state.polls.load(Ordering::SeqCst), 0);
    assert_eq!(state.acknowledged.load(Ordering::SeqCst), 0);
    pair.close().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guarded_peering_pending_wake_rechecks_before_another_actual_write() {
    for revoke in [false, true] {
        let state = Arc::new(State::default());
        // Both limits are fixed BEFORE connection establishment. Even this
        // compact accepted frame exceeds sixteen bytes; don't assume that a
        // nonreading peer alone forces Pending.
        let pair = pairs_window(vec![state.clone()], false, false, Some(16)).await;
        let mut recv = begin(&pair).await;
        until(|| state.pending.load(Ordering::SeqCst) > 0).await;
        if revoke {
            let _gate = state.hold.lock().unwrap();
            state.refuse.store(true, Ordering::SeqCst);
        }
        let writes_at_revoke = state.io_polls.load(Ordering::SeqCst);
        if revoke {
            // Reading makes real flow-control credit available and wakes the
            // actual publisher. Its fresh check must refuse, never finish.
            reset(recv).await;
            assert_eq!(state.io_polls.load(Ordering::SeqCst), writes_at_revoke);
            assert_eq!(state.acknowledged.load(Ordering::SeqCst), 0);
        } else {
            let bytes = tokio::time::timeout(Duration::from_secs(5), recv.read_to_end(4096))
                .await
                .unwrap()
                .unwrap();
            let mut cursor = std::io::Cursor::new(bytes);
            assert_eq!(
                read_frame(&mut cursor).await.unwrap(),
                peer_accepted(&"d1".repeat(16))
            );
            assert_eq!(cursor.position() as usize, cursor.get_ref().len());
            until(|| state.acknowledged.load(Ordering::SeqCst) == 1).await;
        }
        until(|| state.dropped.load(Ordering::SeqCst) == 1).await;
        pair.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guarded_peering_pending_cancellation_does_not_need_another_write_wake() {
    let state = Arc::new(State::default());
    let pair = pairs_window(vec![state.clone()], false, false, Some(16)).await;
    let recv = begin(&pair).await;
    until(|| state.pending.load(Ordering::SeqCst) > 0).await;
    let writes = {
        let _gate = state.hold.lock().unwrap();
        state.cancel.store(true, Ordering::SeqCst);
        state.io_polls.load(Ordering::SeqCst)
    };
    state.cancelled.notify_waiters();
    // Do NOT read/return credit until registration is already retired.
    until(|| state.dropped.load(Ordering::SeqCst) == 1).await;
    assert_eq!(state.io_polls.load(Ordering::SeqCst), writes);
    assert_eq!(state.acknowledged.load(Ordering::SeqCst), 0);
    reset(recv).await;
    pair.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn identical_concurrent_routes_keep_separate_invocation_registrations() {
    let refused = Arc::new(State::default());
    refused.refuse.store(true, Ordering::SeqCst);
    let allowed = Arc::new(State::default());
    let pair = pairs(vec![refused.clone(), allowed.clone()], false, false).await;
    // Exactly identical request bytes and correlation, deliberately concurrent.
    // Which raw stream gets which registration is not part of the contract.
    let (mut a, mut b) = tokio::join!(begin(&pair), begin(&pair));
    let (a, b) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(a.read_to_end(4096), b.read_to_end(4096))
    })
    .await
    .unwrap();
    let mut successes = 0;
    let mut resets = 0;
    for reply in [a, b] {
        match reply {
            Ok(bytes) => {
                let mut cursor = std::io::Cursor::new(bytes);
                let decoded = read_frame(&mut cursor).await.unwrap();
                assert_eq!(decoded, peer_accepted(&"d1".repeat(16)));
                assert_eq!(cursor.position() as usize, cursor.get_ref().len());
                successes += 1;
            }
            Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) => {
                assert_eq!(code, 1u32.into());
                resets += 1;
            }
            other => panic!("unexpected peering result: {other:?}"),
        }
    }
    assert_eq!((successes, resets), (1, 1));
    until(|| {
        refused.dropped.load(Ordering::SeqCst) == 1 && allowed.dropped.load(Ordering::SeqCst) == 1
    })
    .await;
    assert_eq!(refused.acknowledged.load(Ordering::SeqCst), 0);
    assert_eq!(allowed.acknowledged.load(Ordering::SeqCst), 1);
    pair.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guarded_peering_cancelled_worker_keeps_registration_until_real_retirement() {
    let state = Arc::new(State::default());
    *state.hold.lock().unwrap() = true;
    let _release_on_panic = ReleaseOnDrop(state.clone());
    let pair = pair(state.clone(), false, false).await;
    let recv = begin(&pair).await;
    until(|| state.entered.load(Ordering::SeqCst)).await;
    state.cancel.store(true, Ordering::SeqCst);
    state.cancelled.notify_waiters();
    // Cancellation resolves while an actual publisher worker is held. Serving
    // cancellation cannot manufacture a drain receipt or release its owner.
    pair.serve_b.abort();
    until(|| pair.serve_b.is_finished()).await;
    assert_eq!(state.active.load(Ordering::SeqCst), 1);
    assert_eq!(state.dropped.load(Ordering::SeqCst), 0);
    assert_eq!(state.acknowledged.load(Ordering::SeqCst), 0);
    *state.hold.lock().unwrap() = false;
    state.release.notify_all();
    reset(recv).await;
    until(|| state.dropped.load(Ordering::SeqCst) == 1).await;
    assert_eq!(state.active.load(Ordering::SeqCst), 0);
    assert_eq!(state.acknowledged.load(Ordering::SeqCst), 0);
    pair.close().await;
}
