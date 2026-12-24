const REPLY_CANARY: &str = "SYNTHETIC-REPLY-SECRET-726db3";
const TAIL_CANARY: &str = "SYNTHETIC-TAIL-SECRET-1b2d77";

#[derive(Clone, Copy, Debug)]
enum CanaryChange {
    Peer,
    Grant,
    Scope,
    Unbind,
    Epoch,
}

async fn revoke_canary(f: &Fixture, change: CanaryChange, method: &str) {
    match change {
        CanaryChange::Peer => Authority::open(authority_path(f))
            .unwrap()
            .revoke_peer(f.hub.id())
            .unwrap(),
        CanaryChange::Grant => {
            let mut db = rusqlite::Connection::open(authority_path(f)).unwrap();
            coglet_common::sqlite::busy_timeout(&db, Duration::from_secs(5)).unwrap();
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .unwrap();
            Authority::revoke_grant_in(&tx, f.hub.id(), method, Some(&f.coglet), 8).unwrap();
            tx.commit().unwrap();
        }
        CanaryChange::Scope => Authority::open(authority_path(f))
            .unwrap()
            .end_ticket(&Scope {
                actor: f.owner.clone(),
                ticket: Some(TICKET.into()),
            })
            .unwrap(),
        CanaryChange::Unbind => f
            .handler
            .unbind_private_actor(&f.coglet, &f.source, &f.owner)
            .await
            .unwrap(),
        CanaryChange::Epoch => {
            let terms = Terms {
                router: f.hub.id().to_string(),
                source: f.source.clone(),
                transfer_id: "ac".repeat(16),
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
        }
    }
}

// No transport has accepted bytes yet. The real ReplyPublication must refuse
// its next write callback, even without polling its cancellation future.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_publication_reply_canary_cannot_cross_revoked_poll() {
    for change in [CanaryChange::Peer, CanaryChange::Grant, CanaryChange::Scope] {
        let f = bound_fixture().await;
        let mut request = read(&f.coglet, "/data/leak-canary", &f.owner, 901);
        request["context"]["ticket"] = json!(TICKET);
        let context = RequestContext {
            peer: f.hub.id(),
            local: f.device.id(),
            deadline: tokio::time::Instant::now() + Duration::from_secs(10),
            invocation: Arc::new(()),
        };
        let reply = f.handler.handle(context.clone(), request.clone()).await;
        assert_eq!(reply["result"]["text"], REPLY_CANARY);
        let publication = f.handler.publication(&context, &request, &reply).unwrap();
        let mut delivered = String::new();
        publication
            .with_poll(&mut || {
                delivered.push_str(reply["result"]["text"].as_str().unwrap());
                Ok(())
            })
            .unwrap();
        assert_eq!(delivered, REPLY_CANARY, "authorized positive control");
        delivered.clear();
        revoke_canary(&f, change, "manage.read").await;
        assert!(
            publication
                .with_poll(&mut || {
                    delivered.push_str(reply["result"]["text"].as_str().unwrap());
                    Ok(())
                })
                .is_err(),
            "{change:?}"
        );
        assert!(
            delivered.is_empty(),
            "{change:?}: canary reached write callback"
        );
        drop(publication);
        f.wait_idle().await;
        f.finish().await;
    }
}

// ManageStream::guard_tail registers the actual transport while credit is zero.
// Plant the canary in committed WAL log bytes, prove it can be read by an owner,
// then revoke before allowing ANY bytes on a second stream. External Authority
// changes are periodic detection, not an instantaneous external drain guarantee.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_publication_tail_canary_resets_without_bytes_after_revocation() {
    for change in [
        CanaryChange::Peer,
        CanaryChange::Grant,
        CanaryChange::Scope,
        CanaryChange::Unbind,
        CanaryChange::Epoch,
    ] {
        let f = fixture_tail_history(true, false, false, true, false).await;
        f.bind().await;
        let positive = f
            .hub_session
            .tail_log(tail::tail_request(&f, 902, &f.owner, 0))
            .await
            .unwrap();
        let bytes = positive.chunks.concat();
        // The durable tail is canonical JSONL with hex-encoded payloads, not
        // raw file contents. Check the actual canary entry after decoding it.
        let entries: Vec<Value> = std::str::from_utf8(&bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert!(entries.iter().any(|entry| {
            entry["path"] == "/logs/leak-canary"
                && hex::decode(entry["hex"].as_str().unwrap()).unwrap() == TAIL_CANARY.as_bytes()
        }));
        assert!(positive.terminal.get("result").is_some());
        f.wait_idle().await;
        let mut request = tail::tail_request(&f, 903, &f.owner, 0);
        request["timeout_ms"] = json!(10000);
        request["context"]["ticket"] = json!(TICKET);
        let (_send, mut recv) = tail::raw_tail(&f, &request, None).await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while f.handler.active_private_publications(&f.coglet) != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let polls = f.handler.private_publication_polls(&f.coglet);
        revoke_canary(&f, change, "manage.tail_log").await;
        // A reset before even one byte is stronger than scanning decoded frames:
        // neither a canary chunk, cursor, nor a partial frame can escape.
        metadata::reset_without_bytes(&mut recv).await;
        f.wait_idle().await;
        assert_eq!(
            f.handler.private_publication_polls(&f.coglet),
            polls,
            "{change:?}: cancellation must not need another transport write"
        );
        f.finish().await;
    }
}
