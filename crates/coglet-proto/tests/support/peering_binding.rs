// Live encrypted-connection custody; no runtime mapping is claimed here.
#[tokio::test]
async fn live_binding_refuses_unenrolled_wrong_connection_and_plain_disconnect() {
    let pair = PeerPair::new().await;
    let (a, b) = (pair.a_ep.id(), pair.b_ep.id());
    assert!(pair.session_a.binding().is_err());
    let ab = enroll_frame(&"e1".repeat(16), &pair.household, a, b, a, json!(["0.1"]));
    let ba = enroll_frame(&"e2".repeat(16), &pair.household, b, a, a, json!(["0.1"]));
    assert_eq!(
        pair.session_a.enroll(ab.clone()).await.unwrap()["method"],
        "peer.enrolled"
    );
    assert!(
        pair.session_a.binding().is_err(),
        "one direction grants no binding"
    );
    assert_eq!(
        pair.session_b.enroll(ba.clone()).await.unwrap()["method"],
        "peer.enrolled"
    );
    let old = pair.session_a.binding().unwrap();
    assert_eq!(old.local(), a);
    assert_eq!(old.peer(), b);
    assert!(old.is_current_for(&pair.session_a.clone()));
    assert!(!old.is_current_for(&pair.session_b));

    // Same actual cryptographic endpoint identities, a genuinely different
    // encrypted connection and fresh bilateral enrollment, while old is live.
    let listener = pair.b_ep.clone();
    let accepted = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
    let addr = iroh::EndpointAddr::new(b).with_ip_addr(pair.b_ep.bound_sockets()[0]);
    let raw = pair.a_ep.connect(addr, PEERING_ALPN).await.unwrap();
    let next_a = PeeringSession::new(raw.clone(), a).unwrap();
    let next_b = PeeringSession::new(accepted.await.unwrap(), b).unwrap();
    let serve_a = tokio::spawn(next_a.clone().serve(pair._handler_a.clone()));
    let serve_b = tokio::spawn(next_b.clone().serve(pair.handler_b.clone()));
    assert_eq!(next_a.enroll(ab).await.unwrap()["method"], "peer.enrolled");
    assert_eq!(next_b.enroll(ba).await.unwrap()["method"], "peer.enrolled");
    let next = next_a.binding().unwrap();
    assert!(old.is_current());
    assert!(!old.is_current_for(&next_a));
    assert!(!next.is_current_for(&pair.session_a));
    assert!(next.is_current_for(&next_a));

    // Ordinary transport close, NOT revoke(): enrollment bits alone used to
    // continue reporting mutual enrollment on retained session clones.
    pair.raw_a.close(0u32.into(), b"test transport retirement");
    assert!(!old.is_current());
    assert!(pair.session_a.binding().is_err());
    assert!(next.is_current(), "independent connection remains live");
    assert!(
        pair.session_a
            .route(route_frame(&"e3".repeat(16), &pair.household, a, b))
            .await
            .is_err()
    );
    serve_a.abort();
    let _ = serve_a.await;
    assert!(
        !next.is_current(),
        "aborted receive loop must retire custody"
    );
    next_a.revoke();
    assert!(!next.is_current());
    assert!(!old.is_current(), "reconnection never revives old custody");
    serve_b.abort();
    let _ = serve_b.await;
    pair.close().await;
}
#[tokio::test]
async fn live_binding_clones_are_fenced_by_remote_close_and_explicit_local_revoke() {
    for remote in [true, false] {
        let pair = PeerPair::new().await;
        let (a, b) = (pair.a_ep.id(), pair.b_ep.id());
        assert_eq!(
            pair.session_a
                .enroll(enroll_frame(
                    &"f1".repeat(16),
                    &pair.household,
                    a,
                    b,
                    a,
                    json!(["0.1"])
                ))
                .await
                .unwrap()["method"],
            "peer.enrolled"
        );
        assert_eq!(
            pair.session_b
                .enroll(enroll_frame(
                    &"f2".repeat(16),
                    &pair.household,
                    b,
                    a,
                    a,
                    json!(["0.1"])
                ))
                .await
                .unwrap()["method"],
            "peer.enrolled"
        );
        let binding = pair.session_a.binding().unwrap();
        let retained = binding.clone();
        assert!(binding.is_current());
        if remote {
            pair.session_b.revoke();
            tokio::time::timeout(Duration::from_secs(5), pair.raw_a.closed())
                .await
                .unwrap();
        } else {
            pair.session_a.revoke();
        }
        assert!(!binding.is_current());
        assert!(!retained.is_current());
        assert!(!retained.is_current_for(&pair.session_a));
        assert!(pair.session_a.binding().is_err());
        pair.close().await;
    }
}
