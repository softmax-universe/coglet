//! Actual sole Store -> original encrypted receiver transport composition.
//! History comes from pinned mail.snapshot ingress + MockEngine, not native guest.
use super::*;
pub type PublicationFactory = dyn Fn(
    &std::path::Path,
    iroh::EndpointId,
    iroh::EndpointId,
    &str,
    &str,
    &str,
    Arc<dyn Fn() -> Option<u64> + Send + Sync>,
) -> (
    Arc<dyn crate::ReceiverPublicationAuthority>,
    Box<dyn Fn() + Send + Sync>,
);

struct Joined {
    f: Fixture,
    revoke: Box<dyn Fn() + Send + Sync>,
}
async fn joined(factory: &PublicationFactory, fin: bool, big: bool) -> Joined {
    joined_with(factory, fin, big, true).await
}
async fn joined_with(factory: &PublicationFactory, fin: bool, big: bool, private: bool) -> Joined {
    let retained = std::cell::RefCell::new(None);
    let f = fixture_tail_composed(
        true,
        fin,
        false,
        private,
        big,
        true,
        |handler, root, target, source, actor| {
            let c = &handler.inner.config;
            let (authority, revoke) = factory(
                root,
                c.hub,
                c.device,
                target,
                source,
                actor,
                handler.inner.clock.clone(),
            );
            *retained.borrow_mut() = Some(revoke);
            handler
                .with_receiver_publication_authority(authority)
                .unwrap()
        },
    )
    .await;
    if private {
        f.handler
            .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
            .await
            .unwrap();
    } else {
        let setup = f.handler.original_setup(&f.coglet).unwrap().unwrap();
        f.handler.open_service(&f.coglet, &setup).unwrap();
    }
    let revoke = retained.into_inner().unwrap();
    Joined { f, revoke }
}
impl Joined {
    fn revoke(&self) {
        (self.revoke)();
    }
}

pub async fn sole_store_non_speech_read_and_tail_complete_original_fin(
    factory: &PublicationFactory,
) {
    let j = joined(factory, false, false).await;
    let f = &j.f;
    let reply = f
        .hub_session
        .request(read(&f.coglet, &f.path, &f.owner, 801))
        .await
        .unwrap();
    assert!(
        reply["result"]["text"]
            .as_str()
            .unwrap()
            .contains("mail.snapshot"),
        "{reply}"
    );
    f.wait_idle().await;
    let result = f
        .hub_session
        .tail_log(tail::tail_request(f, 802, &f.owner, 0))
        .await
        .unwrap();
    assert!(!result.chunks.is_empty());
    assert!(result.terminal["result"]["next_offset"].as_u64().unwrap() > 0);
    f.wait_idle().await;
    // Both original streams completed normal terminal/FIN acknowledgement.
    assert_eq!(f.handler.test_private_acknowledged(&f.coglet), 2);
    j.f.finish().await;
}

pub async fn sole_store_audience_revoke_during_actual_pending_resets_without_poll(
    factory: &PublicationFactory,
) {
    let j = joined(factory, false, true).await;
    let f = &j.f;
    let (_send, mut recv) = hold_reply(f, Hold::Write, 803, false).await;
    assert!(f.gate.pending.load(Ordering::SeqCst) > 0);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
    let polled = f.gate.polled.load(Ordering::SeqCst);
    j.revoke();
    f.wait_idle().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_code1_reset(&mut recv).await;
    assert_eq!(f.gate.polled.load(Ordering::SeqCst), polled);
    j.f.finish().await;
}

pub async fn sole_store_held_tail_cursor_cannot_publish_after_audience_revoke(
    factory: &PublicationFactory,
) {
    let j = joined(factory, false, false).await;
    let f = &j.f;
    let high = f
        .handler
        .share_service(&f.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .log_highwater();
    f.gate.hold_tail_return.store(true, Ordering::SeqCst);
    let (_send, mut recv) =
        tail::raw_tail(f, &tail::tail_request(f, 804, &f.owner, high), Some(65536)).await;
    f.wait_entered(1).await;
    assert_eq!(f.handler.private_publication_polls(&f.coglet), (0, 0));
    j.revoke();
    f.gate.release();
    f.wait_idle().await;
    metadata::reset_without_bytes(&mut recv).await;
    assert_eq!(f.handler.test_private_acknowledged(&f.coglet), 0);
    j.f.finish().await;
}

pub async fn sole_store_public_wal_tail_retains_audience_guard(factory: &PublicationFactory) {
    let j = joined_with(factory, false, false, false).await;
    let f = &j.f;
    f.gate.hold_tail_return.store(true, Ordering::SeqCst);
    let high = f
        .handler
        .share_service(&f.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .log_highwater();
    let (_send, mut recv) =
        tail::raw_tail(f, &tail::tail_request(f, 805, &f.owner, high), Some(65536)).await;
    f.wait_entered(1).await;
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
    j.revoke();
    f.gate.release();
    f.wait_idle().await;
    metadata::reset_without_bytes(&mut recv).await;
    j.f.finish().await;
}

pub async fn sole_store_audience_revoke_during_observed_fin_wait(factory: &PublicationFactory) {
    let j = joined(factory, true, false).await;
    let f = &j.f;
    let proxy = iroh::TransportAddr::Ip(f.proxy.unwrap());
    let assert_path = || {
        for c in [&f.connection, &f.device_connection] {
            let paths = c.paths();
            let selected: Vec<_> = paths.iter().filter(|p| p.is_selected()).collect();
            assert_eq!(selected.len(), 1);
            assert_eq!(selected[0].remote_addr(), &proxy);
        }
    };
    assert_path();
    f.gate.hold_tail_return.store(true, Ordering::SeqCst);
    let high = f
        .handler
        .share_service(&f.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .log_highwater();
    let (_send, mut recv) =
        tail::raw_tail(f, &tail::tail_request(f, 806, &f.owner, high), Some(65536)).await;
    f.wait_entered(1).await;
    let drops = f.gate.reverse_drops.load(Ordering::SeqCst);
    f.gate.cut.store(true, Ordering::SeqCst);
    f.gate.release();
    let terminal = tokio::time::timeout(
        Duration::from_secs(1),
        coglet_proto::wire::read_frame(&mut recv),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(terminal["result"]["next_offset"], high);
    assert_eq!(recv.read(&mut [0]).await.unwrap(), None);
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
    let polls = f.handler.private_publication_polls(&f.coglet);
    assert!(polls.0 > 0);
    j.revoke();
    f.wait_idle().await;
    assert_path();
    assert!(f.gate.reverse_drops.load(Ordering::SeqCst) > drops);
    assert_eq!(f.handler.private_publication_polls(&f.coglet), polls);
    assert_eq!(f.handler.test_private_acknowledged(&f.coglet), 0);
    j.f.finish().await;
}
