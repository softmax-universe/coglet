//! Encrypted Session with a production DeviceHandler and explicit fixture
//! promotion authorities. This proves preinstall staging, not native-engine activation.
#![cfg(target_os = "linux")]
#[path = "../promotion_dispatch/fixture.rs"]
mod fixture;
#[path = "../support/lifecycle.rs"]
mod lifecycle;

use coglet_hub::{
    Error, Result,
    kernel::promotion::{BoundaryIntent, GateBinding, PromotionBoundary},
};
use coglet_proto::wire;
use fixture::{EXPIRES, Rig};
use iroh::SecretKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex, atomic::Ordering, mpsc},
    time::Duration,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn promotion_admission_never_calls_signer() {
    let rig = Rig::new(true).await;
    assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn encrypted_patch_returns_exact_receiver_applied_receipt_for_original_scope() {
    let rig = Rig::new(true).await;
    let (peer, session) = rig.connect().await;
    let reply = rig.dispatch(session.clone()).await.unwrap();
    assert_eq!(reply["result"]["state"], "applied", "{reply}");
    assert_eq!(reply["result"]["operation_id"], rig.operation);
    assert_eq!(reply["correlation_id"], rig.operation);
    assert_eq!(
        rig.receiver.replies.lock().unwrap().as_slice(),
        std::slice::from_ref(&reply)
    );
    let db = rig.db();
    let bytes: Vec<u8> = db
        .query_row("SELECT bundle FROM promotion_outbox", [], |r| r.get(0))
        .unwrap();
    let (original, hash): (Vec<u8>, String) = db
        .query_row(
            "SELECT request,sha256 FROM promotion_dispatch_attempts",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(hash, hex::encode(Sha256::digest(&bytes)));
    assert_eq!(
        wire::decode(&original).unwrap(),
        json!({
            "method":"manage.patch","target":rig.target,"correlation_id":rig.operation,
            "context":rig.context,"params":{"size":bytes.len(),"sha256":hash},"timeout_ms":5000
        })
    );
    assert_eq!(
        rig.receiver.requests.lock().unwrap().as_slice(),
        &[wire::decode(&original).unwrap()]
    );
    assert_eq!(rig.receipts(), 1);
    let (state, live): (String, Option<String>) = db
        .query_row("SELECT state,live_commit FROM promotion_state", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((state.as_str(), live), ("activating", None));
    for sql in [
        "UPDATE promotion_dispatch_attempts SET sha256=sha256",
        "DELETE FROM promotion_dispatch_attempts",
        "INSERT OR REPLACE INTO promotion_dispatch_attempts SELECT * FROM promotion_dispatch_attempts",
        "INSERT OR REPLACE INTO promotion_dispatch_receipts SELECT * FROM promotion_dispatch_receipts",
    ] {
        assert!(db.execute(sql, []).is_err(), "{sql}");
    }
    assert_eq!(rig.dispatch(session.clone()).await.unwrap(), reply);
    assert_eq!(rig.receiver.requests.lock().unwrap().len(), 1);
    db.execute(
        "UPDATE proto_grants SET expires='1' WHERE method='hub.receipt'",
        [],
    )
    .unwrap();
    assert!(rig.dispatch(session).await.is_err());
    assert_eq!(rig.receiver.requests.lock().unwrap().len(), 1);
    peer.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_lost_reply_reopens_and_observes_only_original_id() {
    let rig = Rig::new(true).await;
    let (peer, session) = rig.connect().await;
    rig.receiver.hold_patch_reply.store(true, Ordering::SeqCst);
    let k = rig.k.clone();
    let target = rig.target.clone();
    let operation = rig.operation.clone();
    let authority = rig.authority.clone();
    let signer = rig.signer.clone();
    let task = tokio::spawn(async move {
        k.dispatch_promotion(&target, &operation, session, authority, signer)
            .await
    });
    tokio::time::timeout(
        Duration::from_secs(3),
        rig.receiver.patch_applied.notified(),
    )
    .await
    .unwrap();
    assert_eq!(rig.attempts(), 1);
    assert_eq!(rig.receipts(), 0);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    peer.close().await;
    let reopened = rig.reopen();
    let (peer, session) = rig.connect().await;
    let recover = || {
        reopened.dispatch_promotion(
            &rig.target,
            &rig.operation,
            session.clone(),
            rig.authority.clone(),
            rig.signer.clone(),
        )
    };
    let applied = recover().await.unwrap();
    assert_eq!(applied["result"]["state"], "applied");
    assert_eq!(applied["result"]["operation_id"], rig.operation);
    assert_eq!(
        &rig.receiver.replies.lock().unwrap()[1..],
        std::slice::from_ref(&applied)
    );
    assert_eq!(rig.receipts(), 1);
    assert_ne!(applied["correlation_id"], rig.operation);
    assert_eq!(recover().await.unwrap(), applied);
    assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 1);
    {
        let requests = rig.receiver.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        for request in &requests[1..] {
            assert_eq!(request["method"], "hub.receipt");
            assert_eq!(request["params"]["operation_id"], rig.operation);
            assert_eq!(request["context"], rig.context);
            assert_eq!(request["target"], rig.target);
        }
    }
    peer.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn post_sign_storage_or_attempt_audit_fault_never_publishes_or_retries_signature() {
    for (table, action) in [
        ("promotion_outbox", "ABORT,'fixture'"),
        ("promotion_outbox_bases", "ABORT,'fixture'"),
        ("promotion_outbox_commitments", "ABORT,'fixture'"),
        ("promotion_dispatch_attempts", "ABORT,'fixture'"),
        ("audit", "ABORT,'fixture'"),
        ("promotion_outbox_bases", "IGNORE"),
        ("promotion_dispatch_attempts", "IGNORE"),
    ] {
        let rig = Rig::new(false).await;
        let (peer, session) = rig.connect().await;
        let db = rig.db();
        let predicate = if table == "audit" {
            "WHEN json_extract(NEW.record,'$.outcome')='attempted'"
        } else {
            ""
        };
        db.execute_batch(&format!(
            "CREATE TRIGGER break_attempt BEFORE INSERT ON {table} {predicate} BEGIN SELECT RAISE({action}); END;"
        )).unwrap();
        let result = rig.dispatch(session.clone()).await;
        if action == "IGNORE" {
            assert!(
                matches!(result, Err(Error::Unavailable)),
                "{table}: {result:?}"
            );
        } else {
            assert!(
                matches!(result, Err(Error::Storage(_))),
                "{table}: {result:?}"
            );
        }
        assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 1);
        assert!(rig.receiver.requests.lock().unwrap().is_empty());
        assert_eq!(rig.attempts(), 0);
        for table in [
            "promotion_outbox",
            "promotion_outbox_bases",
            "promotion_outbox_commitments",
        ] {
            assert_eq!(
                db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
        db.execute_batch("DROP TRIGGER break_attempt").unwrap();
        assert!(matches!(
            rig.reopen()
                .dispatch_promotion(
                    &rig.target,
                    &rig.operation,
                    session,
                    rig.authority.clone(),
                    rig.signer.clone(),
                )
                .await,
            Err(Error::Unavailable)
        ));
        assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 1);
        assert!(rig.receiver.requests.lock().unwrap().is_empty());
        peer.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signing_claim_audit_fault_prevents_signing_and_can_retry() {
    let rig = Rig::new(false).await;
    let (peer, session) = rig.connect().await;
    let db = rig.db();
    db.execute_batch(
        "CREATE TRIGGER break_claim BEFORE INSERT ON audit
        WHEN json_extract(NEW.record,'$.method')='promotion.dispatch.signing'
        BEGIN SELECT RAISE(ABORT,'fixture'); END;",
    )
    .unwrap();
    assert!(matches!(
        rig.dispatch(session.clone()).await,
        Err(Error::Storage(_))
    ));
    assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 0);
    assert!(rig.receiver.requests.lock().unwrap().is_empty());
    db.execute_batch(
        "DROP TRIGGER break_claim;
         CREATE TRIGGER ignore_claim BEFORE INSERT ON promotion_dispatch_signing_v1
         BEGIN SELECT RAISE(IGNORE); END;",
    )
    .unwrap();
    assert!(matches!(
        rig.dispatch(session.clone()).await,
        Err(Error::Unavailable)
    ));
    assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 0);
    db.execute_batch("DROP TRIGGER ignore_claim").unwrap();
    assert_eq!(
        rig.dispatch(session).await.unwrap()["result"]["state"],
        "applied"
    );
    assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 1);
    peer.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receipt_audit_failure_and_invalid_reply_recover_by_original_receipt() {
    let rig = Rig::new(false).await;
    let (peer, session) = rig.connect().await;
    let db = rig.db();
    db.execute_batch(
        "CREATE TRIGGER break_receipt BEFORE INSERT ON audit
        WHEN json_extract(NEW.record,'$.method')='promotion.dispatch.receipt'
        BEGIN SELECT RAISE(ABORT,'fixture'); END;",
    )
    .unwrap();
    assert!(matches!(
        rig.dispatch(session.clone()).await,
        Err(Error::Storage(_))
    ));
    assert_eq!(rig.attempts(), 1);
    assert_eq!(rig.receipts(), 0);
    db.execute_batch("DROP TRIGGER break_receipt").unwrap();
    rig.receiver.wrong_id_once.store(true, Ordering::SeqCst);
    assert!(matches!(
        rig.dispatch(session.clone()).await,
        Err(Error::Invalid)
    ));
    assert_eq!(rig.receipts(), 0);
    let reply = rig.dispatch(session).await.unwrap();
    assert_eq!(reply["result"]["operation_id"], rig.operation);
    assert_eq!(reply["result"]["state"], "applied");
    assert_eq!(rig.receipts(), 1);
    let requests = rig.receiver.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0]["method"], "manage.patch");
    for request in &requests {
        assert_eq!(request["context"], rig.context);
        assert!(request["context"].get("ticket").is_none());
    }
    assert_eq!(requests[1]["params"]["operation_id"], rig.operation);
    assert_eq!(requests[2]["params"]["operation_id"], rig.operation);
    peer.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ignored_receipt_insert_refuses_success_and_recovers_original_operation() {
    let rig = Rig::new(true).await;
    let (peer, session) = rig.connect().await;
    let db = rig.db();
    db.execute_batch(
        "CREATE TRIGGER ignore_receipt BEFORE INSERT ON promotion_dispatch_receipts
         BEGIN SELECT RAISE(IGNORE); END;",
    )
    .unwrap();
    let result = rig.dispatch(session.clone()).await;
    assert!(
        matches!(result, Err(Error::Unavailable)),
        "ignored receipt returned success: {result:?}"
    );
    assert_eq!(rig.attempts(), 1);
    assert_eq!(rig.receipts(), 0);
    assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(db.query_row("SELECT count(*) FROM audit WHERE json_extract(record,'$.method')='promotion.dispatch.receipt'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    db.execute_batch("DROP TRIGGER ignore_receipt").unwrap();
    let reply = rig.dispatch(session).await.unwrap();
    assert_eq!(reply["result"]["operation_id"], rig.operation);
    assert_eq!(reply["result"]["state"], "applied");
    assert_eq!(rig.receipts(), 1);
    assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 1);
    let requests = rig.receiver.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["method"], "manage.patch");
    assert_eq!(requests[1]["method"], "hub.receipt");
    assert_eq!(requests[1]["params"]["operation_id"], rig.operation);
    assert_eq!(requests[1]["context"], rig.context);
    peer.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_peer_expiry_and_ended_proposer_are_refused_before_signer() {
    let rig = Rig::new(true).await;
    let (wrong_peer, wrong_session) = rig.connect_as(SecretKey::generate()).await;
    assert!(rig.dispatch(wrong_session).await.is_err());
    wrong_peer.close().await;
    let (peer, session) = rig.connect().await;
    rig.clock.store(EXPIRES, Ordering::SeqCst);
    assert!(rig.dispatch(session.clone()).await.is_err());
    rig.clock.store(1, Ordering::SeqCst);
    rig.k
        .end_ticket(&format!("coglet:{}", "1".repeat(64)), &"12".repeat(16))
        .await
        .unwrap();
    assert!(rig.dispatch(session).await.is_err());
    assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 0);
    assert_eq!(rig.attempts(), 0);
    assert!(rig.receiver.requests.lock().unwrap().is_empty());
    peer.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enrolled_session_with_wrong_local_role_never_enters_signer() {
    let rig = Rig::new(true).await;
    let (device, session) = rig.connect_with_wrong_role().await;
    assert!(matches!(rig.dispatch(session).await, Err(Error::Denied)));
    assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 0);
    assert_eq!(rig.attempts(), 0);
    device.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expiry_and_revocation_fence_genuinely_pending_patch_reply() {
    for revoke in [false, true] {
        let rig = Rig::new(true).await;
        let (peer, session) = rig.connect().await;
        rig.receiver.hold_patch_reply.store(true, Ordering::SeqCst);
        let k = rig.k.clone();
        let target = rig.target.clone();
        let operation = rig.operation.clone();
        let authority = rig.authority.clone();
        let signer = rig.signer.clone();
        let wire_peer = session.peer();
        let competing = session.clone();
        let task = tokio::spawn(async move {
            k.dispatch_promotion(&target, &operation, session, authority, signer)
                .await
        });
        tokio::time::timeout(
            Duration::from_secs(3),
            rig.receiver.patch_applied.notified(),
        )
        .await
        .unwrap();
        assert!(matches!(rig.dispatch(competing).await, Err(Error::Full)));
        if revoke {
            rig.k.revoke_peer(wire_peer).await.unwrap();
        } else {
            rig.clock.store(EXPIRES, Ordering::SeqCst);
        }
        assert!(
            tokio::time::timeout(Duration::from_secs(1), task)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        assert_eq!(rig.receipts(), 0);
        assert_eq!(rig.attempts(), 1);
        assert_eq!(rig.receiver.requests.lock().unwrap().len(), 1);
        rig.receiver.release.notify_one();
        peer.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receipt_requires_current_grant_and_original_actor_and_ticket() {
    let rig = Rig::new(true).await;
    let (peer, session) = rig.connect().await;
    let db = rig.db();
    db.execute_batch(
        "CREATE TRIGGER break_receipt BEFORE INSERT ON promotion_dispatch_receipts
        BEGIN SELECT RAISE(ABORT,'fixture'); END;",
    )
    .unwrap();
    assert!(rig.dispatch(session.clone()).await.is_err());
    db.execute_batch("DROP TRIGGER break_receipt").unwrap();
    for context in [
        json!({"actor":format!("coglet:{}", "3".repeat(64)),"ticket":rig.context["ticket"]}),
        json!({"actor":rig.context["actor"],"ticket":"56".repeat(16)}),
    ] {
        let reply = session
            .request(json!({
                "method":"hub.receipt","target":rig.target,"correlation_id":"76".repeat(16),
                "timeout_ms":5000,"context":context,"params":{"operation_id":rig.operation}
            }))
            .await
            .unwrap();
        assert_eq!(reply["type"], "error", "{reply}");
    }
    db.execute(
        "UPDATE proto_grants SET expires='1' WHERE method='hub.receipt'",
        [],
    )
    .unwrap();
    assert!(rig.dispatch(session.clone()).await.is_err());
    assert_eq!(rig.receiver.requests.lock().unwrap().len(), 3);
    assert_eq!(rig.receipts(), 0);
    db.execute(
        "UPDATE proto_grants SET expires='1000' WHERE method='hub.receipt'",
        [],
    )
    .unwrap();
    rig.k
        .end_ticket(
            rig.context["actor"].as_str().unwrap(),
            rig.context["ticket"].as_str().unwrap(),
        )
        .await
        .unwrap();
    assert!(rig.dispatch(session).await.is_err());
    assert_eq!(rig.receiver.requests.lock().unwrap().len(), 3);
    peer.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_driver_capacity_refuses_before_attempt_and_cancellation_leaves_no_wire() {
    use std::{
        future::{Future, poll_fn},
        task::Poll,
    };

    let rig = Rig::new(true).await;
    let (peer, session) = rig.connect().await;
    let db = rig.db();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    // The first caller is an admitted operation: cancelling it must prevent
    // signing and wire effects. The other IDs only occupy capacity, before any
    // Store eligibility lookup; the external writer holds all drivers there.
    // Distinct IDs avoid conflating capacity with the active-operation fence
    // covered separately by the pending-patch-reply test above.
    let operations: Vec<_> = std::iter::once(rig.operation.clone())
        .chain((1..8).map(|id| format!("{id:032x}")))
        .collect();
    let mut drivers: Vec<_> = operations
        .iter()
        .map(|operation| {
            Box::pin(rig.k.dispatch_promotion(
                &rig.target,
                operation,
                session.clone(),
                rig.authority.clone(),
                rig.signer.clone(),
            ))
        })
        .collect();
    for driver in &mut drivers {
        poll_fn(|cx| {
            assert!(driver.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
    }
    // A ninth distinct ID must be refused synchronously by capacity, not by
    // the duplicate fence or the Store after the writer lock is released.
    let overflow_operation = "ff".repeat(16);
    let mut overflow = Box::pin(rig.k.dispatch_promotion(
        &rig.target,
        &overflow_operation,
        session.clone(),
        rig.authority.clone(),
        rig.signer.clone(),
    ));
    poll_fn(|cx| {
        assert!(matches!(
            overflow.as_mut().poll(cx),
            Poll::Ready(Err(Error::Full))
        ));
        Poll::Ready(())
    })
    .await;
    drop(overflow);
    drop(drivers);
    db.execute_batch("ROLLBACK").unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match rig.dispatch(session.clone()).await {
                Err(Error::Full) => tokio::time::sleep(Duration::from_millis(10)).await,
                result => break result.unwrap(),
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(reply["result"]["state"], "applied");
    assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(rig.attempts(), 1);
    assert_eq!(rig.receiver.requests.lock().unwrap().len(), 1);
    peer.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_credit_wait_resets_encrypted_stream_and_not_found_remains_unknown() {
    use coglet_proto::transport::{ALPN, Role, Session};
    use std::sync::Arc;

    let rig = Rig::new(true).await;
    let device = rig.bind_device().await;
    let (connection, incoming) = tokio::join!(device.connect(rig.router.addr(), ALPN), async {
        rig.router.accept().await.unwrap().await.unwrap()
    },);
    let connection = connection.unwrap();
    let session = Session::new(incoming, rig.router.id(), Role::Hub).unwrap();
    let serving = session.clone();
    let k = rig.k.clone();
    tokio::spawn(async move {
        let _ = serving.serve(Arc::new(k)).await;
    });
    let (mut send, mut recv) = connection.open_bi().await.unwrap();
    wire::write_frame(
        &mut send,
        &json!({
            "method":"hub.enroll","correlation_id":"77".repeat(16),"target":null,"timeout_ms":5000,
            "params":{"offer":{"versions":["2.0"]},"invite":null}
        }),
    )
    .await
    .unwrap();
    send.finish().unwrap();
    let enrollment = wire::read_frame(&mut recv).await.unwrap();
    assert_eq!(enrollment["type"], "reply", "{enrollment}");
    assert_eq!(recv.read(&mut [0]).await.unwrap(), None);

    let test = async {
        let (reply, mut upload) = connection.accept_bi().await.unwrap();
        let patch = wire::read_frame(&mut upload).await.unwrap();
        assert_eq!(patch["method"], "manage.patch");
        assert_eq!(patch["correlation_id"], rig.operation);
        // This peer deliberately grants no credit. Verify the actual STOP_SENDING
        // on the reply stream when sender-side authorization expires.
        rig.clock.store(EXPIRES, Ordering::SeqCst);
        assert_eq!(reply.stopped().await.unwrap().unwrap().into_inner(), 1);
    };
    let ((), result) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(test, rig.dispatch(session.clone()))
    })
    .await
    .unwrap();
    assert!(result.is_err());
    assert_eq!(rig.attempts(), 1);
    rig.clock.store(1, Ordering::SeqCst);
    let observation = async {
        let (reply, mut upload) = connection.accept_bi().await.unwrap();
        let request = wire::read_frame(&mut upload).await.unwrap();
        assert_eq!(upload.read(&mut [0]).await.unwrap(), None);
        assert_eq!(request["method"], "hub.receipt");
        assert_eq!(request["params"]["operation_id"], rig.operation);
        assert_eq!(request["context"], rig.context);
        rig.db()
            .execute(
                "UPDATE proto_grants SET expires='1' WHERE method='hub.receipt'",
                [],
            )
            .unwrap();
        assert_eq!(reply.stopped().await.unwrap().unwrap().into_inner(), 1);
    };
    let ((), result) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(observation, rig.dispatch(session))
    })
    .await
    .unwrap();
    assert!(result.is_err());
    assert_eq!(rig.receipts(), 0);
    rig.db()
        .execute(
            "UPDATE proto_grants SET expires='1000' WHERE method='hub.receipt'",
            [],
        )
        .unwrap();
    device.close().await;

    let (peer, session) = rig.connect().await;
    assert!(matches!(
        rig.dispatch(session).await,
        Err(Error::Unavailable)
    ));
    let requests = rig.receiver.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["method"], "hub.receipt");
    assert_eq!(requests[0]["params"]["operation_id"], rig.operation);
    assert_eq!(
        rig.receiver.replies.lock().unwrap()[0]["error"]["code"],
        "not_found"
    );
    assert_eq!(rig.receipts(), 0);
    peer.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receiver_queued_receipt_refines_to_terminal_without_resending_patch() {
    let rig = Rig::new(true).await;
    let (peer, session) = rig.connect().await;
    let device_db = rig.device_db();
    device_db
        .execute_batch(
            "CREATE TRIGGER hold_completion BEFORE UPDATE OF receipt ON proto_patch_operations
         BEGIN SELECT RAISE(ABORT,'fixture holds receiver completion'); END;",
        )
        .unwrap();
    assert!(matches!(
        rig.dispatch(session.clone()).await,
        Err(Error::Unavailable)
    ));
    assert_eq!(rig.receipts(), 0);
    let queued = rig.dispatch(session.clone()).await.unwrap();
    assert_eq!(queued["result"]["state"], "queued");
    assert_eq!(queued["result"]["operation_id"], rig.operation);
    assert_ne!(queued["correlation_id"], rig.operation);
    assert_eq!(rig.receipts(), 1);
    let duplicate_queued = rig.dispatch(session.clone()).await.unwrap();
    assert_eq!(duplicate_queued["result"]["state"], "queued");
    assert_eq!(duplicate_queued["result"]["operation_id"], rig.operation);
    assert_eq!(rig.receipts(), 1);
    device_db
        .execute_batch("DROP TRIGGER hold_completion")
        .unwrap();
    // Wait for DeviceHandler's production recovery driver to complete the same
    // receiver operation. These reads observe only the fixture's scheduling.
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let state: String = device_db
                .query_row(
                    "SELECT json_extract(receipt,'$.state') FROM proto_patch_operations
                 WHERE operation_id=?1",
                    [&rig.operation],
                    |r| r.get(0),
                )
                .unwrap();
            if state == "applied" {
                break;
            }
            assert_eq!(state, "queued");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let applied = rig.dispatch(session.clone()).await.unwrap();
    assert_eq!(applied["result"]["state"], "applied");
    assert_eq!(applied["result"]["operation_id"], rig.operation);
    assert_eq!(rig.dispatch(session).await.unwrap(), applied);
    assert_eq!(rig.receipts(), 2);
    assert_eq!(
        &rig.receiver.replies.lock().unwrap()[1..],
        &[queued, duplicate_queued, applied]
    );
    let methods: Vec<_> = rig
        .receiver
        .requests
        .lock()
        .unwrap()
        .iter()
        .map(|request| request["method"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        methods,
        ["manage.patch", "hub.receipt", "hub.receipt", "hub.receipt"]
    );
    peer.close().await;
}

struct PausedSigner {
    signer: Arc<fixture::Signer>,
    entered: tokio::sync::Notify,
    release: Mutex<mpsc::Receiver<()>>,
}

impl PromotionBoundary for PausedSigner {
    fn prepare(&self, binding: &GateBinding, generation: u64) -> Result<BoundaryIntent> {
        let signed = self.signer.prepare(binding, generation)?;
        self.entered.notify_one();
        self.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(4))
            .unwrap();
        Ok(signed)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn independent_kernel_refuses_in_flight_signing_and_caller_drop_fences_upload() {
    let rig = Rig::new(true).await;
    let (peer, session) = rig.connect().await;
    let (release, wait) = mpsc::channel();
    let signer = Arc::new(PausedSigner {
        signer: rig.signer.clone(),
        entered: tokio::sync::Notify::new(),
        release: Mutex::new(wait),
    });
    let k = rig.k.clone();
    let target = rig.target.clone();
    let operation = rig.operation.clone();
    let authority = rig.authority.clone();
    let paused = signer.clone();
    let first = session.clone();
    let dispatch = tokio::spawn(async move {
        k.dispatch_promotion(&target, &operation, first, authority, paused)
            .await
    });
    tokio::time::timeout(Duration::from_secs(3), signer.entered.notified())
        .await
        .unwrap();

    // Reopen and write from another connection while the signer is paused.
    // This would deadlock or return SQLite busy if signing held the writer.
    let other = rig.reopen();
    let retry = || {
        other.dispatch_promotion(
            &rig.target,
            &rig.operation,
            session.clone(),
            rig.authority.clone(),
            rig.signer.clone(),
        )
    };
    assert!(matches!(retry().await, Err(Error::Unavailable)));
    dispatch.abort();
    assert!(dispatch.await.unwrap_err().is_cancelled());
    release.send(()).unwrap();
    assert!(matches!(retry().await, Err(Error::Unavailable)));
    assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(rig.attempts(), 0);
    assert!(rig.receiver.requests.lock().unwrap().is_empty());
    peer.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_outbox_is_preserved_and_only_preexisting_attempt_can_observe_receipt() {
    let rig = Rig::new(true).await;
    let (peer, session) = rig.connect().await;
    let reply = rig.dispatch(session.clone()).await.unwrap();
    let db = rig.db();
    let (metadata, bundle, base): (Vec<u8>, Vec<u8>, Vec<u8>) = db.query_row(
        "SELECT intent,bundle,files FROM promotion_outbox JOIN promotion_outbox_bases USING(operation_id)",
        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).unwrap();
    let mut legacy: Value = wire::decode(&metadata).unwrap();
    legacy.as_object_mut().unwrap().remove("domain");
    let bytes = wire::encode(&legacy).unwrap();

    // Fixture-only conversion to the exact pre-slice Store layout.
    db.execute_batch(
        "DROP TRIGGER promotion_outbox_no_update;
         DROP TRIGGER promotion_outbox_commitments_no_update;
         DROP TRIGGER promotion_unsigned_intent_no_delete;
         DROP TRIGGER promotion_dispatch_signing_no_delete;
         DELETE FROM promotion_unsigned_intents_v1;
         DELETE FROM promotion_dispatch_signing_v1;",
    )
    .unwrap();
    db.execute("UPDATE promotion_outbox SET intent=?1", [&bytes])
        .unwrap();
    db.execute(
        "UPDATE promotion_outbox_commitments SET intent_sha256=?1",
        [&Sha256::digest(&bytes)[..]],
    )
    .unwrap();
    let other = rig.reopen();
    let retry = || {
        other.dispatch_promotion(
            &rig.target,
            &rig.operation,
            session.clone(),
            rig.authority.clone(),
            rig.signer.clone(),
        )
    };
    assert_eq!(retry().await.unwrap(), reply);
    db.execute_batch(
        "DROP TRIGGER promotion_dispatch_attempt_no_delete;
         DROP TRIGGER promotion_dispatch_receipt_no_delete;
         DELETE FROM promotion_dispatch_receipts;
         DELETE FROM promotion_dispatch_attempts;",
    )
    .unwrap();
    assert!(matches!(retry().await, Err(Error::Unavailable)));
    let retained = db.query_row(
        "SELECT intent,bundle,files FROM promotion_outbox JOIN promotion_outbox_bases USING(operation_id)",
        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).unwrap();
    assert_eq!(retained, (bytes, bundle, base));
    assert_eq!(rig.signer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(rig.receiver.requests.lock().unwrap().len(), 1);
    peer.close().await;
}
