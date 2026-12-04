//! Real receiver return-to-Session boundary, not a synthetic publication policy.
use super::*;

async fn held_tail_return_unbind(error: bool) {
    let f = bound(false).await;
    let high = f
        .handler
        .share_service(&f.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .log_highwater();
    f.gate.hold_tail_return.store(true, Ordering::SeqCst);
    let request = tail_request(&f, 750, &f.owner, if error { u64::MAX } else { high });
    let (_send, mut recv) = raw_tail(&f, &request, Some(65536)).await;
    f.wait_entered(1).await;
    assert_eq!(f.gate.tail_returned_error.load(Ordering::SeqCst), error);
    assert_eq!(f.handler.private_publication_polls(&f.coglet), (0, 0));
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
    let (handler, target, source, owner) = (
        f.handler.clone(),
        f.coglet.clone(),
        f.source.clone(),
        f.owner.clone(),
    );
    let unbind =
        tokio::spawn(async move { handler.unbind_private_actor(&target, &source, &owner).await });
    // Observe actual durable revocation, not an elapsed sleep. The real receiver
    // has returned a cursor or error, but the held invocation retains custody.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let status = f
                .handler
                .private_status(&f.coglet, &f.source)
                .await
                .unwrap()
                .unwrap();
            if !status.actors.contains(&f.owner) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        !unbind.is_finished(),
        "drain acknowledged held terminal custody"
    );
    f.gate.release();
    tokio::time::timeout(Duration::from_secs(5), unbind)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    metadata::reset_without_bytes(&mut recv).await;
    // Rebind never resurrects this old invocation; a fresh one works.
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    f.gate.hold_tail_return.store(false, Ordering::SeqCst);
    let fresh = f
        .hub_session
        .tail_log(tail_request(&f, 751, &f.owner, 0))
        .await
        .unwrap();
    assert!(!fresh.chunks.is_empty());
    assert_eq!(fresh.terminal["result"]["next_offset"], high);
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_tail_real_receiver_held_cursor_unbind_drains_without_bytes() {
    held_tail_return_unbind(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_tail_real_receiver_held_error_unbind_drains_without_bytes() {
    held_tail_return_unbind(true).await;
}

/// Observe the real terminal frame AND FIN at the peer while dropping its ACKs.
/// This proves the sender is waiting for terminal delivery, not merely idle or
/// awaiting another write. Received bytes cannot be recalled; the assertion is
/// resettable sender custody and synchronous drain, never retrospective secrecy.
async fn tail_fin_custody(error: bool, revoke: bool) {
    let f = fixture_tail_history(true, true, false, true, false).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let high = f
        .handler
        .share_service(&f.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .log_highwater();
    f.gate.hold_tail_return.store(true, Ordering::SeqCst);
    let request = tail_request(&f, 760, &f.owner, if error { u64::MAX } else { high });
    let (_send, mut recv) = raw_tail(&f, &request, Some(65536)).await;
    f.wait_entered(1).await;
    assert_eq!(f.gate.tail_returned_error.load(Ordering::SeqCst), error);
    // No ACK can travel from the peer to the sender once the held terminal is
    // released. The forwarder still delivers sender->peer frames and resets.
    f.gate.cut.store(true, Ordering::SeqCst);
    f.gate.release();
    let terminal = tokio::time::timeout(Duration::from_secs(1), wire::read_frame(&mut recv))
        .await
        .unwrap()
        .unwrap();
    if error {
        assert_eq!(terminal["error"]["code"], "invalid_argument");
    } else {
        assert_eq!(terminal["result"]["next_offset"], high);
    }
    let end = tokio::time::timeout(Duration::from_secs(1), recv.read(&mut [0]))
        .await
        .unwrap()
        .unwrap();
    assert!(end.is_none(), "must observe actual terminal FIN");
    assert_eq!(
        f.handler.active_private_publications(&f.coglet),
        1,
        "unacknowledged FIN lost custody"
    );
    let polls = f.handler.private_publication_polls(&f.coglet);
    assert!(polls.0 > 0);
    assert_eq!(polls.1, 0, "large windows must not block writes");
    if revoke {
        f.handler
            .unbind_private_actor(&f.coglet, &f.source, &f.owner)
            .await
            .unwrap();
        assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    } else {
        // Authorized control: restore ACKs before the SAME terminal grace ends.
        f.gate.cut.store(false, Ordering::SeqCst);
        f.wait_idle().await;
    }
    assert_eq!(
        f.handler.test_private_acknowledged(&f.coglet),
        usize::from(!revoke),
        "authorized control must ACK/disarm; timeout/reset is never completion"
    );
    assert_eq!(
        f.handler.private_publication_polls(&f.coglet),
        polls,
        "no resumed write may explain drain"
    );
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_tail_real_receiver_fin_cursor_custody_and_unbind() {
    tail_fin_custody(false, true).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_tail_real_receiver_fin_error_custody_and_unbind() {
    tail_fin_custody(true, true).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_tail_real_receiver_fin_authorized_cursor_completes() {
    tail_fin_custody(false, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_tail_real_receiver_fin_authorized_error_completes() {
    tail_fin_custody(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_tail_real_receiver_detached_worker_retains_reset_and_drain_custody() {
    let f = bound(false).await;
    let gate = f.gate.clone();
    f.handler.test_tail_poll_hook(
        &f.coglet,
        Some(Arc::new(move || {
            gate.entered.fetch_add(1, Ordering::SeqCst);
            let released = gate.released.lock().unwrap();
            let (released, _) = gate
                .cv
                .wait_timeout_while(released, Duration::from_secs(20), |r| !*r)
                .unwrap();
            assert!(*released, "detached worker scheduling barrier timed out");
        })),
    );
    // An immediately returned real range error reaches the actual transport
    // worker without a synthetic policy; the request has ample deadline left.
    let mut request = tail_request(&f, 770, &f.owner, u64::MAX);
    request["timeout_ms"] = json!(10000);
    let (_send, mut recv) = raw_tail(&f, &request, Some(65536)).await;
    f.wait_entered(1).await;
    assert_eq!(f.handler.private_publication_polls(&f.coglet), (0, 0));
    let (handler, target, source, owner) = (
        f.handler.clone(),
        f.coglet.clone(),
        f.source.clone(),
        f.owner.clone(),
    );
    let unbind =
        tokio::spawn(async move { handler.unbind_private_actor(&target, &source, &owner).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let status = f
                .handler
                .private_status(&f.coglet, &f.source)
                .await
                .unwrap()
                .unwrap();
            if !status.actors.contains(&f.owner) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // Force the actual receiver Session to abort its responders. spawn_blocking
    // cannot be cancelled: its stream must remain reset-armed until retirement.
    for task in &f.tasks {
        task.abort();
    }
    for task in &f.tasks {
        tokio::time::timeout(Duration::from_secs(1), async {
            while !task.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
    assert!(
        !unbind.is_finished(),
        "detached worker was mistaken for a drain"
    );
    f.gate.release();
    tokio::time::timeout(Duration::from_secs(5), unbind)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    assert_eq!(f.handler.private_publication_polls(&f.coglet), (0, 0));
    metadata::reset_without_bytes(&mut recv).await;
    f.finish().await;
}
