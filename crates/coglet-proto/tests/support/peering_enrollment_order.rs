// Force the first-request cross-stream schedule over actual encrypted QUIC.
// The test peer delays B's outbound enrollment reply, while A has already
// enrolled into B. Raw A streams model requests arriving before B reads that
// reply; no fake enrollment bits or production timing overrides are used.
fn early_request(pair: &PeerPair, method: &str) -> Value {
    let mut frame = if method == "peer.route" {
        route_frame(
            &"e1".repeat(16),
            &pair.household,
            pair.a_ep.id(),
            pair.b_ep.id(),
        )
    } else {
        json!({"method":method,"correlation_id":"e1".repeat(16),
            "sender":format!("hub:{}",pair.a_ep.id()),
            "receiver":format!("hub:{}",pair.b_ep.id()),
            "coglet":format!("coglet:{}","c".repeat(64))})
    };
    if method == "peer.work_clock" {
        frame["request"] = json!("e2".repeat(16));
        frame["binding_sha256"] = json!("d".repeat(64));
    }
    frame
}
async fn hold_outbound_enrollment(
    pair: &PeerPair,
    versions: Value,
) -> tokio::task::JoinHandle<Result<Value, coglet_proto::transport::TransportError>> {
    let (a, b) = (pair.a_ep.id(), pair.b_ep.id());
    let first = pair
        .session_a
        .enroll(enroll_frame(
            &"e3".repeat(16),
            &pair.household,
            a,
            b,
            a,
            versions.clone(),
        ))
        .await
        .unwrap();
    assert_eq!(first["method"], "peer.enrolled");
    assert!(!pair.session_b.is_mutually_enrolled());
    pair._handler_a.block_enroll.store(true, Ordering::SeqCst);
    let request = enroll_frame(&"e4".repeat(16), &pair.household, b, a, a, versions);
    let session = pair.session_b.clone();
    let call = tokio::spawn(async move { session.enroll(request).await });
    tokio::time::timeout(
        Duration::from_secs(5),
        pair._handler_a.enroll_entered.notified(),
    )
    .await
    .unwrap();
    call
}
#[tokio::test]
async fn first_route_and_clock_streams_wait_for_inflight_outbound_enrollment() {
    for method in ["peer.route", "peer.clock", "peer.work_clock"] {
        let pair = PeerPair::new_clock(true).await;
        let enroll = hold_outbound_enrollment(&pair, json!(["0.3"])).await;
        let (mut send, mut recv) = pair.raw_a.open_bi().await.unwrap();
        write_frame(&mut send, &early_request(&pair, method))
            .await
            .unwrap();
        send.finish().unwrap();
        let reply = read_frame(&mut recv);
        tokio::pin!(reply);
        // Before the fix the actual responder returns unsupported_version /
        // unauthenticated here, without ever reaching the callback.
        assert!(
            tokio::time::timeout(Duration::from_millis(50), reply.as_mut())
                .await
                .is_err(),
            "{method}: first request refused before enrollment completed"
        );
        assert_eq!(pair.handler_b.route_calls.load(Ordering::SeqCst), 0);
        assert_eq!(pair.handler_b.clock_calls.load(Ordering::SeqCst), 0);
        pair._handler_a.enroll_release.add_permits(1);
        assert_eq!(
            enroll.await.unwrap().unwrap()["selection"]["version"],
            "0.3"
        );
        pair.handler_b.clock_release.add_permits(1);
        let observed = tokio::time::timeout(Duration::from_secs(5), reply)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(observed["correlation_id"], "e1".repeat(16));
        assert_eq!(
            observed["method"],
            match method {
                "peer.route" => "peer.accepted",
                "peer.clock" => "peer.clock_sample",
                _ => "peer.work_clock_sample",
            }
        );
        assert_eq!(
            pair.handler_b.route_calls.load(Ordering::SeqCst),
            usize::from(method == "peer.route")
        );
        assert_eq!(
            pair.handler_b.clock_calls.load(Ordering::SeqCst),
            usize::from(method != "peer.route")
        );
        pair.close().await;
    }
}
#[tokio::test]
async fn first_stream_wait_is_bounded_and_never_creates_enrollment_or_upgrades_version() {
    for mode in ["absent", "idle", "cancelled", "timeout", "legacy", "revoke"] {
        let pair = PeerPair::new_clock(true).await;
        let mut enroll = if mode == "absent" || mode == "idle" {
            if mode == "idle" {
                assert_eq!(
                    pair.session_a
                        .enroll(enroll_frame(
                            &"e3".repeat(16),
                            &pair.household,
                            pair.a_ep.id(),
                            pair.b_ep.id(),
                            pair.a_ep.id(),
                            json!(["0.3"])
                        ))
                        .await
                        .unwrap()["method"],
                    "peer.enrolled"
                );
            }
            None
        } else {
            Some(
                hold_outbound_enrollment(
                    &pair,
                    if mode == "legacy" {
                        json!(["0.1"])
                    } else {
                        json!(["0.3"])
                    },
                )
                .await,
            )
        };
        let (mut send, mut recv) = pair.raw_a.open_bi().await.unwrap();
        write_frame(&mut send, &early_request(&pair, "peer.work_clock"))
            .await
            .unwrap();
        send.finish().unwrap();
        let reply = read_frame(&mut recv);
        tokio::pin!(reply);
        if mode != "absent" && mode != "idle" {
            assert!(
                tokio::time::timeout(Duration::from_millis(50), reply.as_mut())
                    .await
                    .is_err(),
                "{mode}"
            );
        }
        match mode {
            "cancelled" => {
                let task = enroll.take().unwrap();
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            }
            "legacy" => {
                pair._handler_a.enroll_release.add_permits(1);
                assert_eq!(
                    enroll.take().unwrap().await.unwrap().unwrap()["selection"]["version"],
                    "0.1"
                );
            }
            "revoke" => {
                pair.session_b.revoke();
                pair._handler_a.enroll_release.add_permits(1);
            }
            _ => {}
        }
        let observed = tokio::time::timeout(Duration::from_secs(4), reply)
            .await
            .unwrap();
        if mode == "revoke" {
            assert!(observed.is_err());
        } else {
            assert_eq!(
                observed.unwrap()["error"]["code"],
                "unsupported_version",
                "{mode}"
            );
        }
        assert_eq!(
            pair.handler_b.clock_calls.load(Ordering::SeqCst),
            0,
            "{mode}"
        );
        assert_eq!(
            pair.handler_b.route_calls.load(Ordering::SeqCst),
            0,
            "{mode}"
        );
        assert!(!pair.session_b.work_clock_negotiated());
        if let Some(task) = enroll {
            task.abort();
            let _ = task.await;
        }
        pair.close().await;
    }
}
#[tokio::test]
async fn simultaneous_bilateral_enrollment_does_not_wait_on_inbound_serialization() {
    let pair = PeerPair::new_clock(true).await;
    let (a, b) = (pair.a_ep.id(), pair.b_ep.id());
    let ab = enroll_frame(&"f1".repeat(16), &pair.household, a, b, a, json!(["0.3"]));
    let ba = enroll_frame(&"f2".repeat(16), &pair.household, b, a, a, json!(["0.3"]));
    let (ab, ba) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(pair.session_a.enroll(ab), pair.session_b.enroll(ba))
    })
    .await
    .unwrap();
    assert_eq!(ab.unwrap()["selection"]["version"], "0.3");
    assert_eq!(ba.unwrap()["selection"]["version"], "0.3");
    assert!(pair.session_a.work_clock_negotiated());
    assert!(pair.session_b.work_clock_negotiated());
    pair.close().await;
}
