// Synthetic callback scheduling over real encrypted peering; actual native
// RuntimeService sampling is separately exercised in runtime clock tests.
async fn clock_enroll_pair(pair: &PeerPair, ab: Value, ba: Value) {
    let (a,b)=(pair.a_ep.id(),pair.b_ep.id());
    for (session,corr,versions) in [(&pair.session_a,"a1",ab),(&pair.session_b,"a2",ba)] {
        assert_eq!(session.enroll(enroll_frame(&corr.repeat(16),&pair.household,session.local(),session.peer(),a,versions)).await.unwrap()["method"],"peer.enrolled");
    }
    assert_eq!(pair.session_a.peer(),b);
}
#[tokio::test]
async fn clock_metadata_requires_explicit_bilateral_version_and_exact_sender() {
    for enabled in [false,true] {
        let pair=PeerPair::new_clock(enabled).await;
        // Explicit default handlers never select 0.2 even when offered. A
        // mixed-direction connection remains a legal router but NOT a clock.
        clock_enroll_pair(&pair,json!(["0.2","0.1"]),json!(["0.1"])).await;
        assert!(pair.session_a.is_mutually_enrolled());
        assert!(!pair.session_a.clock_negotiated());
        assert!(pair.session_a.sample_runtime_clock(&"b1".repeat(16),&format!("coglet:{}","c".repeat(64))).await.is_err());
        let raw=json!({"method":"peer.clock","correlation_id":"b2".repeat(16),"sender":format!("hub:{}",pair.a_ep.id()),"receiver":format!("hub:{}",pair.b_ep.id()),"coglet":format!("coglet:{}","c".repeat(64))});
        assert_eq!(pair.raw_send_a(raw).await["error"]["code"],"unsupported_version");
        assert_eq!(pair.handler_b.clock_calls.load(Ordering::SeqCst),0);
        pair.close().await;
    }
    let pair=PeerPair::new_clock(true).await;
    clock_enroll_pair(&pair,json!(["0.2"]),json!(["0.2"])).await;
    let forged=json!({"method":"peer.clock","correlation_id":"b3".repeat(16),"sender":format!("hub:{}","0".repeat(64)),"receiver":format!("hub:{}",pair.b_ep.id()),"coglet":format!("coglet:{}","c".repeat(64))});
    assert_eq!(pair.raw_send_a(forged).await["error"]["code"],"unauthenticated");
    assert_eq!(pair.handler_b.clock_calls.load(Ordering::SeqCst),0);
    pair.close().await;
}

#[tokio::test]
async fn clock_callback_retirement_and_cancelled_stream_never_publish_old_sample() {
    for retirement in ["revoke","disconnect","serve-abort","caller-abort"] {
        let pair=PeerPair::new_clock(true).await;
        clock_enroll_pair(&pair,json!(["0.2"]),json!(["0.2"])).await;
        let session=pair.session_a.clone();
        let call=tokio::spawn(async move { session.sample_runtime_clock(&"c1".repeat(16),&format!("coglet:{}","c".repeat(64))).await });
        tokio::time::timeout(Duration::from_secs(5),pair.handler_b.clock_entered.notified()).await.unwrap();
        match retirement {
            "revoke" => pair.session_b.revoke(),
            "disconnect" => pair.raw_a.close(0u32.into(),b"fixture ordinary close"),
            "serve-abort" => pair.serve_b.abort(),
            "caller-abort" => call.abort(),
            _ => unreachable!(),
        }
        pair.handler_b.clock_release.add_permits(1);
        let result=tokio::time::timeout(Duration::from_secs(5),call).await.unwrap();
        assert!(result.is_err() || result.unwrap().is_err(),"{retirement}");
        if retirement=="caller-abort" {
            // A genuine later request on its own stream cannot consume the
            // abandoned reply. Different coglet and correlation are intentional.
            let session=pair.session_a.clone();
            let next=tokio::spawn(async move { session.sample_runtime_clock(&"c2".repeat(16),&format!("coglet:{}","d".repeat(64))).await });
            tokio::time::timeout(Duration::from_secs(5),pair.handler_b.clock_entered.notified()).await.unwrap();
            pair.handler_b.clock_release.add_permits(1);
            let observed=tokio::time::timeout(Duration::from_secs(5),next).await.unwrap().unwrap().unwrap();
            assert_eq!(observed.sample().coglet,format!("coglet:{}","d".repeat(64)));
            assert!(observed.is_current_for(&pair.session_a));
        }
        pair.close().await;
    }
}

#[tokio::test]
async fn concurrent_enrollment_correlation_is_serialized_before_authorization() {
    for conflict in [false,true] {
        let pair=PeerPair::new_clock(true).await;
        let (a,b)=(pair.a_ep.id(),pair.b_ep.id());
        pair.handler_b.block_enroll.store(true,Ordering::SeqCst);
        let frame=enroll_frame(&"d1".repeat(16),&pair.household,a,b,a,json!(["0.2","0.1"]));
        let session=pair.session_a.clone(); let first=frame.clone();
        let call=tokio::spawn(async move {session.enroll(first).await});
        tokio::time::timeout(Duration::from_secs(5),pair.handler_b.enroll_entered.notified()).await.unwrap();
        let mut second=frame;
        if conflict { second["offer"]["versions"]=json!(["0.2"]); }
        let (mut send,mut recv)=pair.raw_a.open_bi().await.unwrap();
        write_frame(&mut send,&second).await.unwrap();send.finish().unwrap();
        // Force the second stream into its reply wait while original callback
        // is held. No production sleeps or weakened protocol bounds.
        let reply=read_frame(&mut recv);tokio::pin!(reply);
        assert!(tokio::time::timeout(Duration::from_millis(10),reply.as_mut()).await.is_err());
        pair.handler_b.block_enroll.store(false,Ordering::SeqCst);
        pair.handler_b.enroll_release.add_permits(2);
        let original=tokio::time::timeout(Duration::from_secs(5),call).await.unwrap().unwrap().unwrap();
        let later=tokio::time::timeout(Duration::from_secs(5),reply).await.unwrap().unwrap();
        if conflict {assert_eq!(later["error"]["code"],"conflict");} else {assert_eq!(later,original);}
        assert_eq!(pair.handler_b.enroll_calls.load(Ordering::SeqCst),1);
        assert_eq!(original["selection"]["version"],"0.2");
        pair.close().await;
    }
}
