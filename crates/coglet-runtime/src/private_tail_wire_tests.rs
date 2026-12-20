//! Incremental real encrypted-iroh tail proof over seeded committed MockEngine
//! history. NOT fresh wire-to-guest/native/daemon restart or ADR aggregate proof.
use super::*;
use coglet_proto::wire;

#[path = "private_tail_terminal_tests.rs"]
mod terminal;

pub(super) fn tail_request(f: &Fixture, id: u64, actor: &str, from: u64) -> Value {
    json!({"method":"manage.tail_log","target":f.coglet,"correlation_id":format!("{id:032x}"),
        "params":{"from_offset":from},"context":{"actor":actor},"timeout_ms":400})
}
async fn bound(big: bool) -> Fixture {
    let f = fixture_tail_history(true, false, false, true, big).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    f
}
pub(super) async fn raw_tail(
    f: &Fixture,
    request: &Value,
    credit: Option<u64>,
) -> (iroh::endpoint::SendStream, iroh::endpoint::RecvStream) {
    let (mut send, recv) = f.connection.open_bi().await.unwrap();
    wire::write_frame(&mut send, request).await.unwrap();
    if let Some(bytes) = credit {
        wire::write_frame(
            &mut send,
            &json!({"type":"credit","correlation_id":request["correlation_id"],"bytes":bytes}),
        )
        .await
        .unwrap();
    }
    (send, recv)
}
async fn wait_active(f: &Fixture) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.handler.active_private_publications(&f.coglet) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_tail_owner_bytes_cursor_and_uniform_foreign_denials() {
    let f = bound(false).await;
    let expected = f
        .handler
        .share_service(&f.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .read_log(0, 65536)
        .unwrap();
    let request = tail_request(&f, 701, &f.owner, 0);
    let result = f.hub_session.tail_log(request.clone()).await.unwrap();
    assert_eq!(result.chunks.concat(), expected);
    assert_eq!(
        result.terminal,
        json!({"type":"reply","correlation_id":request["correlation_id"],"result":{"next_offset":expected.len()}})
    );
    f.wait_idle().await;
    let cursor = f
        .hub_session
        .tail_log(tail_request(&f, 704, &f.owner, expected.len() as u64))
        .await
        .unwrap();
    assert!(cursor.chunks.is_empty());
    assert_eq!(cursor.terminal["result"]["next_offset"], expected.len());
    let mut ticketed = tail_request(&f, 705, &f.owner, 0);
    ticketed["context"]["ticket"] = json!(TICKET);
    let authorized = f.hub_session.tail_log(ticketed.clone()).await.unwrap();
    assert_eq!(authorized.chunks.concat(), expected);
    ticketed["context"]["ticket"] = json!("ef".repeat(16));
    let wrong_ticket = f.hub_session.tail_log(ticketed).await.unwrap();
    assert!(wrong_ticket.chunks.is_empty());
    assert_eq!(wrong_ticket.terminal["error"]["code"], "permission_denied");
    for (actor, from) in [(&f.revoked, 0), (&f.revoked, u64::MAX)] {
        let result = f
            .hub_session
            .tail_log(tail_request(&f, 702, actor, from))
            .await
            .unwrap();
        assert!(result.chunks.is_empty());
        assert_eq!(
            result.terminal["error"],
            json!({"code":"permission_denied","message":"permission_denied","retryable":false})
        );
    }
    f.handler
        .unbind_private_actor(&f.coglet, &f.source, &f.owner)
        .await
        .unwrap();
    let refused = f
        .hub_session
        .tail_log(tail_request(&f, 703, &f.owner, 0))
        .await
        .unwrap();
    assert!(refused.chunks.is_empty());
    assert_eq!(refused.terminal["error"]["code"], "permission_denied");
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_tail_idle_no_credit_unbind_resets_before_return() {
    let f = bound(false).await;
    let mut request = tail_request(&f, 710, &f.owner, 0);
    request["timeout_ms"] = json!(10000);
    let (_send, mut recv) = raw_tail(&f, &request, None).await;
    wait_active(&f).await;
    assert_eq!(
        f.handler.private_publication_polls(&f.coglet),
        (0, 0),
        "idle tail has no write poll"
    );
    f.handler
        .unbind_private_actor(&f.coglet, &f.source, &f.owner)
        .await
        .unwrap();
    assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    metadata::reset_without_bytes(&mut recv).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let fresh = f
        .hub_session
        .tail_log(tail_request(&f, 711, &f.owner, 0))
        .await
        .unwrap();
    assert!(!fresh.chunks.is_empty());
    assert!(fresh.terminal.get("result").is_some());
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_tail_blocked_poll_unbind_drains_and_resets() {
    let f = bound(true).await;
    let mut request = tail_request(&f, 720, &f.owner, 0);
    request["timeout_ms"] = json!(10000);
    let (_send, mut recv) = raw_tail(&f, &request, Some(65536)).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.handler.private_publication_polls(&f.coglet).1 == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("actual flow-control Pending must be observed");
    f.handler
        .unbind_private_actor(&f.coglet, &f.source, &f.owner)
        .await
        .unwrap();
    assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    let result = tokio::time::timeout(Duration::from_secs(3), recv.read_to_end(200000))
        .await
        .unwrap();
    assert!(
        matches!(result,Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) if code == 1u32.into()),
        "{result:?}"
    );
    f.finish().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_tail_idle_independent_authority_revoke_has_no_write_poll() {
    let f = bound(false).await;
    let mut request = tail_request(&f, 730, &f.owner, 0);
    request["timeout_ms"] = json!(10000);
    let (_send, mut recv) = raw_tail(&f, &request, None).await;
    wait_active(&f).await;
    let before = f.handler.private_publication_polls(&f.coglet);
    let mut db = rusqlite::Connection::open(f._root.path().join("authority.db")).unwrap();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    Authority::revoke_grant_in(&tx, f.hub.id(), "manage.tail_log", Some(&f.coglet), 8).unwrap();
    tx.commit().unwrap();
    metadata::reset_without_bytes(&mut recv).await;
    f.wait_idle().await;
    assert_eq!(
        f.handler.private_publication_polls(&f.coglet),
        before,
        "periodic check, not a resumed write, detected revoke"
    );
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_tail_prepare_resets_blocked_stream_before_ack() {
    let f = bound(true).await;
    let mut request = tail_request(&f, 740, &f.owner, 0);
    request["timeout_ms"] = json!(10000);
    let (_send, mut recv) = raw_tail(&f, &request, Some(65536)).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.handler.private_publication_polls(&f.coglet).1 == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("must actually block a transport poll");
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
    f.handler
        .prepare_private_transfer(&preparation, &f.device_key)
        .await
        .unwrap();
    assert_eq!(
        f.handler.active_private_publications(&f.coglet),
        0,
        "signed ack requires actual reset/drain"
    );
    let result = tokio::time::timeout(Duration::from_secs(3), recv.read_to_end(200000))
        .await
        .unwrap();
    assert!(
        matches!(result,Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) if code == 1u32.into()),
        "{result:?}"
    );
    let refused = f
        .hub_session
        .tail_log(tail_request(&f, 741, &f.owner, 0))
        .await
        .unwrap();
    assert!(refused.chunks.is_empty());
    assert_eq!(refused.terminal["error"]["code"], "permission_denied");
    f.finish().await;
}
