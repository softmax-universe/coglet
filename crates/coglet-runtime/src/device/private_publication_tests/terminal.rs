#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn terminal_step_publication_and_owner_status_receipt_scope_controls() {
    let f = fixture_operation(true, false, true).await;
    f.bind().await;
    let request = step_request(&f.coglet, &f.owner);
    f.handler
        .share_service(&f.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .test_private_completion_controls(&f.owner, request["correlation_id"].as_str().unwrap());
    let positive = f.hub_session.request(request.clone()).await.unwrap();
    assert_eq!(
        positive["result"]["receipt"]["state"], "applied",
        "{positive}"
    );
    assert!(positive["result"]["step"].is_u64(), "{positive}");
    f.wait_idle().await;
    let status = json!({"method":"hub.status","target":f.coglet,"correlation_id":"aa".repeat(16),"params":{},"context":{"actor":f.owner},"timeout_ms":10000});
    let receipt = json!({"method":"hub.receipt","target":f.coglet,"correlation_id":"ac".repeat(16),"params":{"operation_id":request["correlation_id"]},"context":{"actor":f.owner},"timeout_ms":10000});
    let owner_status = f.hub_session.request(status.clone()).await.unwrap();
    assert_eq!(
        owner_status["result"]["step"], positive["result"]["step"],
        "{owner_status}"
    );
    assert_eq!(
        owner_status["result"]["error"],
        Value::Null,
        "{owner_status}"
    );
    let owner_receipt = f.hub_session.request(receipt.clone()).await.unwrap();
    assert_eq!(
        owner_receipt["result"], positive["result"]["receipt"],
        "{owner_receipt}"
    );
    f.wait_idle().await;
    let mut foreign_status = status;
    foreign_status["context"]["actor"] = json!(f.revoked);
    let mut foreign_receipt = receipt.clone();
    foreign_receipt["context"]["actor"] = json!(f.revoked);
    let mut wrong_ticket_receipt = receipt;
    wrong_ticket_receipt["context"]["ticket"] = json!(TICKET);
    let mut foreign = request.clone();
    foreign["context"]["actor"] = json!(f.revoked);
    let mut ticket = request.clone();
    ticket["context"]["ticket"] = json!(TICKET);
    for req in [
        foreign,
        ticket,
        foreign_status,
        foreign_receipt,
        wrong_ticket_receipt,
        json!({"method":"hub.receipt","target":f.coglet,"correlation_id":"ad".repeat(16),"params":{"operation_id":"ff".repeat(16)},"context":{"actor":f.owner},"timeout_ms":10000}),
    ] {
        let denied = f.hub_session.request(req).await.unwrap();
        assert_eq!(denied["error"]["code"], "permission_denied", "{denied}");
        assert!(denied.get("result").is_none(), "{denied}");
    }
    let retry = f.hub_session.request(request).await.unwrap();
    assert_eq!(
        positive, retry,
        "denial must not rewrite or rerun the operation"
    );
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn terminal_step_held_reply_does_not_survive_revoke_rebind() {
    let f = fixture_operation(false, false, true).await;
    f.bind().await;
    f.gate.hold.store(true, Ordering::SeqCst);
    let session = f.hub_session.clone();
    let request = step_request(&f.coglet, &f.owner);
    let held = tokio::spawn(async move { session.request(request).await });
    f.wait_entered(1).await;
    let admin = f.handler.clone();
    let (coglet, source, actor) = (f.coglet.clone(), f.source.clone(), f.owner.clone());
    let unbinding =
        tokio::spawn(async move { admin.unbind_private_actor(&coglet, &source, &actor).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while f
            .handler
            .authorize_private_export(&f.coglet, &f.source, "speech.position", &f.owner)
            .is_ok()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    f.bind().await;
    f.gate.release();
    assert!(finished(held).await.is_err(), "old reply was resurrected");
    unbinding.await.unwrap().unwrap();
    f.wait_idle().await;
    f.gate.hold.store(false, Ordering::SeqCst);
    let retry = f
        .hub_session
        .request(step_request(&f.coglet, &f.owner))
        .await
        .unwrap();
    assert_eq!(retry["result"]["receipt"]["state"], "applied", "{retry}");
    f.finish().await;
}

// Terminal step replies are compact, so hold FIN acknowledgement rather than
// pretending their bytes fill the read fixture's 1024-byte receive window.
async fn terminal_step_fin_method_check(revoke_step: bool) {
    let f = fixture_operation(true, true, true).await;
    f.bind().await;
    let request = step_request(&f.coglet, &f.owner);
    let context = RequestContext {
        peer: f.hub.id(),
        local: f.device.id(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        invocation: Arc::new(()),
    };
    let expected = f.handler.handle(context, request.clone()).await;
    assert!(expected.get("result").is_some(), "{expected}");
    let (_send, mut recv) = hold_request(&f, Hold::Fin, request.clone()).await;
    let polls = f.gate.polled.load(Ordering::SeqCst);
    let mut db = rusqlite::Connection::open(authority_path(&f)).unwrap();
    coglet_common::sqlite::busy_timeout(&db, Duration::from_secs(5)).unwrap();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    Authority::revoke_grant_in(
        &tx,
        f.hub.id(),
        if revoke_step {
            "manage.step"
        } else {
            "manage.read"
        },
        Some(&f.coglet),
        8,
    )
    .unwrap();
    tx.commit().unwrap();
    if revoke_step {
        tokio::time::timeout(Duration::from_secs(5), f.wait_idle())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_code1_reset(&mut recv).await;
    } else {
        // Unrelated read grant cannot replace the step grant in revalidation.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
        let bytes = recv.read_to_end(16384).await.unwrap();
        let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert_eq!(bytes.len(), size + 4);
        let reply = coglet_proto::wire::decode(&bytes[4..]).unwrap();
        assert_eq!(reply, expected, "whole authorized original-ID result");
        f.gate.cut.store(false, Ordering::SeqCst);
        f.wait_idle().await;
    }
    assert_eq!(
        f.gate.polled.load(Ordering::SeqCst),
        polls,
        "idle method check must not rely on a later write poll"
    );
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn terminal_step_fin_revoked_step_grant_resets_without_write_poll() {
    terminal_step_fin_method_check(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn terminal_step_fin_unrelated_read_revoke_does_not_cancel_owner_result() {
    terminal_step_fin_method_check(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blocked_write_authorized_survives_revalidation() {
    authorized_survives(Hold::Write).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fin_await_authorized_survives_revalidation() {
    authorized_survives(Hold::Fin).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn derived_file_read_owner_positive_and_held_revision_negative() {
    let mut f = fixture(false).await;
    f.path = "/data/derived-private".into();
    f.bind().await;
    for (n, path, expected) in [
        (1, "/data/derived-private", "private-derived"),
        (2, "/logs/derived-private", "private-log"),
    ] {
        let reply = f
            .hub_session
            .request(read(&f.coglet, path, &f.owner, n))
            .await
            .unwrap();
        assert_eq!(reply["result"]["text"], expected, "{reply}");
        f.wait_idle().await;
        let foreign = f
            .hub_session
            .request(read(&f.coglet, path, &f.revoked, n + 10))
            .await
            .unwrap();
        let missing = f
            .hub_session
            .request(read(&f.coglet, "/data/missing", &f.revoked, n + 20))
            .await
            .unwrap();
        assert_eq!(foreign["error"], missing["error"]);
        assert_eq!(foreign["error"]["code"], "permission_denied", "{foreign}");
        assert!(foreign.get("result").is_none());
    }
    f.gate.hold.store(true, Ordering::SeqCst);
    let held = client_read(&f, 31, &f.owner);
    f.wait_entered(1).await;
    assert!(!held.is_finished());
    let admin = f.handler.clone();
    let (target, source, actor) = (f.coglet.clone(), f.source.clone(), f.owner.clone());
    let unbind =
        tokio::spawn(async move { admin.unbind_private_actor(&target, &source, &actor).await });
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while f
        .handler
        .authorize_private_export(&f.coglet, &f.source, "speech.position", &f.owner)
        .is_ok()
    {
        assert!(std::time::Instant::now() < until, "revocation not durable");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    f.bind().await;
    f.gate.release();
    assert!(
        finished(held).await.is_err(),
        "stale captured bytes must be reset, not rebound"
    );
    unbind.await.unwrap().unwrap();
    f.wait_idle().await;
    f.gate.hold.store(false, Ordering::SeqCst);
    let fresh = f
        .hub_session
        .request(read(&f.coglet, &f.path, &f.owner, 32))
        .await
        .unwrap();
    assert_eq!(fresh["result"]["text"], "private-derived");
    f.wait_idle().await;
    f.finish().await;
}
