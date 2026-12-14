#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prepare_resets_held_private_stream_before_ack() {
    prepare_resets_path_before_ack(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prepare_resets_held_derived_file_stream_before_ack() {
    prepare_resets_path_before_ack(true).await;
}

async fn prepare_resets_path_before_ack(derived: bool) {
    prepare_resets_kind_before_ack(if derived { "derived" } else { "read" }).await;
}

async fn prepare_resets_kind_before_ack(kind: &str) {
    let mut f = fixture_operation(true, false, kind == "hub.receipt").await;
    if kind == "derived" {
        f.path = "/data/derived-private".into();
    }
    f.bind().await;
    f.gate.hold.store(true, Ordering::SeqCst);
    let request = if kind.starts_with("hub.") {
        metadata::metadata_request(&f, kind, 5)
    } else {
        read(&f.coglet, &f.path, &f.owner, 5)
    };
    let session = f.hub_session.clone();
    let old_request = request.clone();
    let held = tokio::spawn(async move { session.request(old_request).await });
    f.wait_entered(1).await;
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);

    let terms = Terms {
        router: f.hub.id().to_string(),
        source: f.source.clone(),
        transfer_id: "ab".repeat(16),
        old_coglet: f.coglet.clone(),
        new_coglet: format!("coglet:{}", SecretKey::from_bytes(&[11; 32]).public()),
        old_runtime: f.device.id().to_string(),
        new_runtime: SecretKey::from_bytes(&[12; 32]).public().to_string(),
        old_delegation_generation: 9,
        new_delegation_generation: 4,
        old_epoch: 1,
        new_epoch: 2,
        event_kinds: vec!["speech.position".into()],
    };
    let preparation = Preparation::sign(terms, &f.hub_key).unwrap();
    f.handler.pin_private_transfer(&preparation).await.unwrap();
    let admin = f.handler.clone();
    let prep = preparation.clone();
    let key = f.device_key.clone();
    let preparing = tokio::spawn(async move { admin.prepare_private_transfer(&prep, &key).await });
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if f.handler
                .private_status(&f.coglet, &f.source)
                .await
                .unwrap()
                .unwrap()
                .state
                == PrivateState::Fenced
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        !preparing.is_finished(),
        "ack must await blocking stream custody"
    );
    f.gate.release();
    preparing.await.unwrap().unwrap();
    // Ack exists only after the late worker checked the durable fence, reset
    // the owned stream and dropped its registration.
    assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    assert!(
        finished(held).await.is_err(),
        "the held stream must be reset, never published"
    );
    let after = f.hub_session.request(request).await.unwrap();
    assert_eq!(after["error"]["code"], "permission_denied", "{after}");
    assert!(after.get("result").is_none(), "{after}");
    f.finish().await;
}
