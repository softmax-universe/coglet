//! Incremental authenticated receiver proof, not the seven ADR-0038 aggregate
//! tests. Uses the same real Session/Authority/WAL and publication fixture.
use super::*;
#[path = "private_retained_receipt_tests.rs"]
mod retained;

pub(super) fn metadata_request(f: &Fixture, method: &str, id: u64) -> Value {
    let params = if method == "hub.receipt" {
        json!({"operation_id":step_request(&f.coglet, &f.owner)["correlation_id"]})
    } else {
        json!({})
    };
    json!({"method":method,"target":f.coglet,"correlation_id":format!("{id:032x}"),
        "params":params,"context":{"actor":f.owner},"timeout_ms":10000})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_status_prepare_drains_before_ack() {
    prepare_resets_kind_before_ack("hub.status").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_receipt_prepare_drains_before_ack() {
    prepare_resets_kind_before_ack("hub.receipt").await;
}

async fn bound_fixture() -> Fixture {
    let f = fixture_operation(false, false, true).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    f
}

async fn raw_request(f: &Fixture, request: &Value) -> iroh::endpoint::RecvStream {
    let (mut send, recv) = f.connection.open_bi().await.unwrap();
    coglet_proto::wire::write_frame(&mut send, request)
        .await
        .unwrap();
    send.finish().unwrap();
    recv
}

pub(super) async fn reset_without_bytes(recv: &mut iroh::endpoint::RecvStream) {
    let mut byte = [0u8; 1];
    let outcome = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut byte))
        .await
        .unwrap();
    assert!(
        matches!(outcome, Err(iroh::endpoint::ReadError::Reset(code)) if code.into_inner() == 1),
        "must reset before disclosing any byte: {outcome:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_read_error_held_across_revoke_is_uniform_non_disclosing() {
    let f = bound_fixture().await;
    f.gate.hold_errors.store(true, Ordering::SeqCst);
    let request = read(&f.coglet, crate::heard::PATH, &f.owner, 501);
    let session = f.hub_session.clone();
    let held = tokio::spawn(async move { session.request(request).await });
    f.wait_entered(1).await;
    // No private result was captured: the error must be safe without an export
    // lease, including after unbind has completed and after a same-epoch rebind.
    assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    f.handler
        .unbind_private_actor(&f.coglet, &f.source, &f.owner)
        .await
        .unwrap();
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    f.gate.release();
    let error = finished(held).await.unwrap();
    assert_eq!(
        error["error"],
        json!({"code":"permission_denied","message":"permission_denied","retryable":false})
    );
    assert!(error.get("result").is_none());
    f.gate.hold_errors.store(false, Ordering::SeqCst);
    for (actor, path) in [(&f.owner, "@step/999999"), (&f.revoked, crate::heard::PATH)] {
        let missing = f
            .hub_session
            .request(read(&f.coglet, path, actor, 502))
            .await
            .unwrap();
        assert_eq!(missing["error"], error["error"]);
        assert!(missing.get("result").is_none());
    }
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_metadata_held_revoke_rebind_resets_without_bytes() {
    for method in ["hub.status", "hub.receipt"] {
        let f = bound_fixture().await;
        let request = metadata_request(&f, method, 510);
        let positive = f.hub_session.request(request.clone()).await.unwrap();
        assert!(positive.get("result").is_some(), "{positive}");
        f.wait_idle().await;
        f.gate.hold.store(true, Ordering::SeqCst);
        let mut recv = raw_request(&f, &request).await;
        f.wait_entered(1).await;
        let handler = f.handler.clone();
        let (target, source, actor) = (f.coglet.clone(), f.source.clone(), f.owner.clone());
        let unbinding =
            tokio::spawn(
                async move { handler.unbind_private_actor(&target, &source, &actor).await },
            );
        tokio::time::timeout(Duration::from_secs(5), async {
            while f
                .handler
                .authorize_private_export(&f.coglet, &f.source, "speech.position", &f.owner)
                .is_ok()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        f.handler
            .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
            .await
            .unwrap();
        f.gate.release();
        reset_without_bytes(&mut recv).await;
        unbinding.await.unwrap().unwrap();
        f.wait_idle().await;
        f.gate.hold.store(false, Ordering::SeqCst);
        assert_eq!(
            f.hub_session.request(request).await.unwrap(),
            positive,
            "fresh rebind must preserve exact retained result, never rerun"
        );
        f.finish().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_metadata_publication_requires_exact_current_method_intersection() {
    for (method, revoked, allowed) in [
        ("hub.status", "hub.status", false),
        ("hub.receipt", "hub.receipt", false),
        ("hub.receipt", "manage.step", false),
        ("hub.receipt", "manage.read", true),
        ("hub.status", "manage.read", true),
    ] {
        let f = bound_fixture().await;
        let request = metadata_request(&f, method, 520);
        let positive = f.hub_session.request(request.clone()).await.unwrap();
        assert!(positive.get("result").is_some(), "{positive}");
        f.wait_idle().await;
        f.gate.hold.store(true, Ordering::SeqCst);
        let mut recv = raw_request(&f, &request).await;
        f.wait_entered(1).await;
        let mut db = rusqlite::Connection::open(authority_path(&f)).unwrap();
        coglet_common::sqlite::busy_timeout(&db, Duration::from_secs(5)).unwrap();
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        Authority::revoke_grant_in(&tx, f.hub.id(), revoked, Some(&f.coglet), 8).unwrap();
        tx.commit().unwrap();
        f.gate.release();
        if allowed {
            let received = tokio::time::timeout(
                Duration::from_secs(5),
                coglet_proto::wire::read_frame(&mut recv),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(
                received, positive,
                "unrelated grant revoke must not substitute authority"
            );
        } else {
            reset_without_bytes(&mut recv).await;
        }
        f.wait_idle().await;
        f.finish().await;
    }
}
