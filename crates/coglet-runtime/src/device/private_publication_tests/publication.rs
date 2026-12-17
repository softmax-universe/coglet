#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authorized_read_publishes_through_the_fence_and_releases_registration() {
    let f = bound_fixture().await;
    let reply = f
        .hub_session
        .request(read(&f.coglet, &f.path, &f.owner, 1))
        .await
        .unwrap();
    assert!(
        reply["result"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("speech.start")),
        "{reply}"
    );
    f.wait_idle().await;

    // A reply HELD at the fence and released unchanged is delivered intact.
    f.gate.hold.store(true, Ordering::SeqCst);
    let held = client_read(&f, 2, &f.owner);
    f.wait_entered(1).await;
    assert!(!held.is_finished(), "no byte may be written while held");
    f.gate.release();
    let reply = finished(held).await.unwrap();
    assert!(
        reply["result"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("speech.start")),
        "{reply}"
    );
    f.wait_idle().await;
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn held_reply_with_old_revision_is_refused_after_revoke_and_rebind() {
    // Cancellation is ignored: only the per-poll durable revision check can stop it.
    let f = fixture(false).await;
    for actor in [&f.owner, &f.revoked] {
        f.handler
            .bind_private_actor(&f.coglet, &f.source, 1, actor)
            .await
            .unwrap();
    }
    f.gate.hold.store(true, Ordering::SeqCst);
    let held = client_read(&f, 3, &f.revoked);
    f.wait_entered(1).await;

    // Revoke durably (the unbind then waits for the held registration), then
    // rebind the same actor at the same epoch.
    let admin = f.handler.clone();
    let (coglet, source, revoked) = (f.coglet.clone(), f.source.clone(), f.revoked.clone());
    let unbinding =
        tokio::spawn(async move { admin.unbind_private_actor(&coglet, &source, &revoked).await });
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while f
        .handler
        .authorize_private_export(&f.coglet, &f.source, "speech.position", &f.revoked)
        .is_ok()
    {
        assert!(
            std::time::Instant::now() < until,
            "revocation never durable"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.revoked)
        .await
        .unwrap();
    assert!(
        f.handler
            .authorize_private_export(&f.coglet, &f.source, "speech.position", &f.revoked)
            .is_ok(),
        "the actor is bound again at the same epoch"
    );
    f.gate.release();
    // The captured pre-revocation reply is NOT resurrected: the stream is reset
    // and no frame (let alone private text) reaches the peer.
    assert!(finished(held).await.is_err());
    unbinding.await.unwrap().unwrap();
    f.wait_idle().await;

    // The rebound actor reads fresh data through a new publication.
    f.gate.hold.store(false, Ordering::SeqCst);
    let fresh = f
        .hub_session
        .request(read(&f.coglet, &f.path, &f.revoked, 4))
        .await
        .unwrap();
    assert!(
        fresh["result"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("speech.start")),
        "{fresh}"
    );
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blocked_private_read_write_releases_fences_and_resets_before_unbind() {
    let f = bound_fixture().await;
    // Both endpoints advertised 1024-byte windows BEFORE connection. Do not
    // consume reply bytes: a real larger read reply exhausts QUIC flow credit.
    let (mut send, mut recv) = f.connection.open_bi().await.unwrap();
    coglet_proto::wire::write_frame(&mut send, &read(&f.coglet, &f.path, &f.owner, 80))
        .await
        .unwrap();
    send.finish().unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.gate.pending.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("must observe actual poll_write Pending, not only held admission");
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
    // These durable local operations require the runtime lock; completion while
    // the peer is not reading establishes Pending released the publication lock.
    f.handler
        .unbind_private_actor(&f.coglet, &f.source, &f.owner)
        .await
        .unwrap();
    assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    let result = tokio::time::timeout(Duration::from_secs(3), recv.read_to_end(16384))
        .await
        .unwrap();
    assert!(
        matches!(result, Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) if code == 1u32.into()),
        "expected actual code-1 reset, got {result:?}"
    );
    let after = f
        .hub_session
        .request(read(&f.coglet, &f.path, &f.owner, 81))
        .await
        .unwrap();
    assert_eq!(after["error"]["code"], "permission_denied");
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn identical_read_invocations_cannot_exchange_revision_captures() {
    let f = bound_fixture().await;
    let request = read(&f.coglet, &f.path, &f.owner, 70);
    let context = || RequestContext {
        peer: f.hub.id(),
        local: f.device.id(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        invocation: Arc::new(()),
    };
    let a = context();
    let reply_a = f.handler.handle(a.clone(), request.clone()).await;
    assert_eq!(reply_a["type"], "reply", "{reply_a}");
    f.handler
        .unbind_private_actor(&f.coglet, &f.source, &f.owner)
        .await
        .unwrap();
    f.bind().await;
    let b = context();
    let reply_b = f.handler.handle(b.clone(), request.clone()).await;
    assert_eq!(reply_a, reply_b);
    let old = f.handler.publication(&a, &request, &reply_a).unwrap();
    let fresh = f.handler.publication(&b, &request, &reply_b).unwrap();
    let mut disclosed = false;
    assert!(
        old.with_poll(&mut || {
            disclosed = true;
            Ok(())
        })
        .is_err()
    );
    assert!(!disclosed, "old invocation must not take later capture");
    assert!(
        fresh
            .with_poll(&mut || {
                disclosed = true;
                Ok(())
            })
            .is_ok()
    );
    assert!(disclosed, "fresh invocation remains independently usable");
    drop((old, fresh));
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn publication_authority_serializes_through_the_actual_poll_callback() {
    let f = bound_fixture().await;
    let request = read(&f.coglet, &f.path, &f.owner, 71);
    let context = RequestContext {
        peer: f.hub.id(),
        local: f.device.id(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        invocation: Arc::new(()),
    };
    let reply = f.handler.handle(context.clone(), request.clone()).await;
    let publication = f.handler.publication(&context, &request, &reply).unwrap();
    let gate = Arc::new(Gate::default());
    let g = gate.clone();
    let p = publication.clone();
    let polling = tokio::task::spawn_blocking(move || {
        p.with_poll(&mut || {
            g.entered.store(1, Ordering::SeqCst);
            let released = g.released.lock().unwrap();
            let (released, _) =
                g.cv.wait_timeout_while(released, Duration::from_secs(5), |r| !*r)
                    .unwrap();
            assert!(*released);
            Ok(())
        })
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        while gate.entered.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // Authority's actual mutex is still held inside the callback, not merely
    // the unrelated per-target ownership fence. Revoke cannot pass this poll.
    let independent = rusqlite::Connection::open(f._root.path().join("authority.db")).unwrap();
    coglet_common::sqlite::busy_timeout(&independent, Duration::ZERO).unwrap();
    assert!(
        independent.execute_batch("BEGIN IMMEDIATE").is_err(),
        "publication callback must retain cross-connection writer fence"
    );
    let authority = f.handler.inner.authority.clone();
    let (hub, target) = (f.hub.id(), f.coglet.clone());
    let revoking = tokio::task::spawn_blocking(move || authority.revoke_delegation(hub, &target));
    gate.release();
    polling.await.unwrap().unwrap();
    revoking.await.unwrap().unwrap();
    let mut disclosed = false;
    assert!(
        publication
            .with_poll(&mut || {
                disclosed = true;
                Ok(())
            })
            .is_err()
    );
    assert!(!disclosed);
    drop(publication);
    f.finish().await;
}
