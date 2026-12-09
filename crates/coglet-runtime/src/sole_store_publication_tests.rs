//! Actual sole Store -> original encrypted receiver transport composition.
//! History comes from pinned mail.snapshot ingress + MockEngine, not native guest.
use super::*;
use coglet_hub::memory_boundary::{self as memory, receiver_publication as store_gate};

// Unit-test and normal-library crate identities differ. This fixture bridge
// copies only the borrowed request metadata, never an opaque permission token.
struct Bridge(store_gate::StoreReceiverPublicationAuthority);
impl crate::ReceiverPublicationAuthority for Bridge {
    fn with_current(
        &self,
        r: &crate::ReceiverPublicationRequest<'_>,
        apply: &mut crate::ReceiverPublicationApply<'_>,
    ) -> Result<()> {
        let original = store_gate::ReceiverPublicationRequest {
            hub: r.hub,
            device: r.device,
            target: r.target,
            scope: r.scope,
            request: r.request,
            method: r.method,
            original_method: r.original_method,
            grant_generation: r.grant_generation,
            delegation_generation: r.delegation_generation,
        };
        store_gate::ReceiverPublicationAuthority::with_current(&self.0, &original, apply)
    }
}

struct Joined {
    f: Fixture,
    store: Arc<Mutex<coglet_hub::Store>>,
    grant: memory::AccessGrant,
}
async fn joined(fin: bool, big: bool) -> Joined {
    joined_with(fin, big, true).await
}
async fn joined_with(fin: bool, big: bool, private: bool) -> Joined {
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
            let mut store = coglet_hub::Store::open(root.join("authority.db")).unwrap();
            let binding = memory::SourceBinding {
                source: "mail-owner".into(),
                target: target.into(),
                owner: target.into(),
                scope: "owner".into(),
                generation: 1,
            };
            let grant = memory::AccessGrant {
                source: binding.clone(),
                actor: actor.into(),
                purpose: memory::Purpose::Query,
                generation: 1,
                expires_unix_s: 900,
            };
            store.memory_bind_source(&binding).unwrap();
            store.memory_provision_grant(&grant, Some(10)).unwrap();
            let witness = memory::Witness {
                hub: c.hub,
                device: c.device,
                target: target.into(),
                scope: Scope {
                    actor: actor.into(),
                    ticket: None,
                },
                grant: Grant {
                    method: "manage.read".into(),
                    target: Some(target.into()),
                    generation: 7,
                    expires: 1000,
                },
                delegation_generation: 9,
            };
            store
                .memory_append_dependencies(
                    &witness,
                    &memory::Purpose::Query,
                    std::slice::from_ref(&binding),
                    Some(10),
                )
                .unwrap();
            let store = Arc::new(Mutex::new(store));
            let adapter = store_gate::StoreReceiverPublicationAuthority::new(
                store.clone(),
                [((source.into(), "mail.snapshot".into(), 1, 0), binding)],
                handler.inner.clock.clone(),
            )
            .unwrap();
            *retained.borrow_mut() = Some((store, grant));
            handler
                .with_receiver_publication_authority(Arc::new(Bridge(adapter)))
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
    let (store, grant) = retained.into_inner().unwrap();
    Joined { f, store, grant }
}
impl Joined {
    fn revoke(&self) {
        self.store
            .lock()
            .unwrap()
            .memory_revoke_grant(&self.grant, 2, Some(10))
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sole_store_non_speech_read_and_tail_complete_original_fin() {
    let j = joined(false, false).await;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sole_store_audience_revoke_during_actual_pending_resets_without_poll() {
    let j = joined(false, true).await;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sole_store_held_tail_cursor_cannot_publish_after_audience_revoke() {
    let j = joined(false, false).await;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sole_store_public_wal_tail_retains_audience_guard() {
    let j = joined_with(false, false, false).await;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sole_store_audience_revoke_during_observed_fin_wait() {
    let j = joined(true, false).await;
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
