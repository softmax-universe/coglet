//! Exact local capture/token conservation; not wire export qualification.
use super::*;

#[tokio::test]
async fn ownership_ack_token_binds_store_target_source_epoch_and_original_correlation() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let a = cog(&fx.a);
    let mut event = fx.event("speech.start", 1);
    event["correlation_id"] = json!(id(410));
    fx.store()
        .admit_events("p", &a, 0, &[event.clone()])
        .unwrap();
    let captured = k.private_deliveries(&a, &fx.source, 1).await.unwrap();
    let token = &captured[0].0;
    let other = Fx::new();
    let other_kernel = other.ready().await;
    other
        .store()
        .admit_events("p", &a, 0, &[event.clone()])
        .unwrap();
    // Identical source/owner/epoch, row ID AND event bytes in another Store do
    // not give the original token authority there.
    assert!(
        other_kernel
            .ack_private_events(&a, &fx.source, 1, token)
            .await
            .is_err()
    );
    assert_eq!(
        other_kernel
            .private_deliveries(&a, &fx.source, 1)
            .await
            .unwrap()
            .len(),
        1
    );
    for (target, source, epoch) in [
        (cog(&fx.b), fx.source.clone(), 1),
        (a.clone(), format!("surface:{}", key(40).public()), 1),
        (a.clone(), fx.source.clone(), 2),
    ] {
        assert!(
            k.ack_private_events(&target, &source, epoch, token)
                .await
                .is_err()
        );
        assert_eq!(
            k.private_deliveries(&a, &fx.source, 1).await.unwrap(),
            captured
        );
    }
    // The token binds the ORIGINAL event, including its correlation, not just
    // its numeric row ID. A wrong-correlation row cannot be consumed with it.
    let raw = fx.raw();
    let retained: String = raw
        .query_row("SELECT event FROM events", [], |r| r.get(0))
        .unwrap();
    let mut changed: Value = serde_json::from_str(&retained).unwrap();
    changed["correlation_id"] = json!(id(411));
    raw.execute("UPDATE events SET event=?1", [changed.to_string()])
        .unwrap();
    assert!(
        k.ack_private_events(&a, &fx.source, 1, token)
            .await
            .is_err()
    );
    assert_eq!(count(&raw, "SELECT count(*) FROM events"), 1);
    raw.execute("UPDATE events SET event=?1", [&retained])
        .unwrap();
    drop(k);
    let reopened = fx.open();
    assert_eq!(
        reopened
            .private_deliveries(&a, &fx.source, 1)
            .await
            .unwrap(),
        captured
    );
    reopened
        .ack_private_events(&a, &fx.source, 1, token)
        .await
        .unwrap();
    assert!(
        reopened
            .private_deliveries(&a, &fx.source, 1)
            .await
            .unwrap()
            .is_empty()
    );
    // The independent Store was untouched, including by the authorized control.
    assert_eq!(
        other_kernel
            .private_deliveries(&a, &fx.source, 1)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn ownership_ack_token_delete_and_audit_failures_preserve_delivery() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let a = cog(&fx.a);
    fx.store()
        .admit_events("p", &a, 0, &[fx.event("speech.start", 1)])
        .unwrap();
    let captured = k.private_deliveries(&a, &fx.source, 1).await.unwrap();
    let raw = fx.raw();
    let before = count(&raw, "SELECT count(*) FROM audit");
    for trigger in [
        "CREATE TRIGGER fail_ack BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='kernel.private_events.ack' BEGIN SELECT RAISE(ABORT,'audit unavailable'); END;",
        "CREATE TRIGGER fail_ack BEFORE DELETE ON events BEGIN SELECT RAISE(IGNORE); END;",
    ] {
        raw.execute_batch(trigger).unwrap();
        assert!(
            k.ack_private_events(&a, &fx.source, 1, &captured[0].0)
                .await
                .is_err()
        );
        assert_eq!(
            k.private_deliveries(&a, &fx.source, 1).await.unwrap(),
            captured
        );
        assert_eq!(count(&raw, "SELECT count(*) FROM audit"), before);
        raw.execute_batch("DROP TRIGGER fail_ack").unwrap();
    }
    k.ack_private_events(&a, &fx.source, 1, &captured[0].0)
        .await
        .unwrap();
    k.ack_private_events(&a, &fx.source, 1, &captured[0].0)
        .await
        .unwrap();
    assert_eq!(count(&raw, "SELECT count(*) FROM audit"), before + 1);
    assert!(
        k.private_deliveries(&a, &fx.source, 1)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn ownership_ack_token_reverse_transfer_cannot_rebind_old_capture() {
    // Token component proof: these key-signed ACK fixtures are NOT runtime drain
    // evidence. The acceptance saga separately uses genuine DeviceHandler ACKs.
    let fx = Fx::new();
    let k = fx.ready().await;
    let (a, b) = (cog(&fx.a), cog(&fx.b));
    fx.store()
        .admit_events("a", &a, 0, &[fx.event("speech.start", 1)])
        .unwrap();
    let epoch1 = k.private_deliveries(&a, &fx.source, 1).await.unwrap();
    let prep = k
        .prepare_private_transfer(
            "admin",
            fx.req(420, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    k.commit_private_transfer("admin", &id(420), &fx.acks(&prep), &fx.hub)
        .await
        .unwrap();
    fx.store()
        .admit_events("b", &b, 0, &[fx.event("speech.start", 2)])
        .unwrap();
    let epoch2 = k.private_deliveries(&b, &fx.source, 2).await.unwrap();
    let back = k
        .prepare_private_transfer(
            "admin",
            fx.req(421, &fx.b, 2, &fx.a, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    k.commit_private_transfer("admin", &id(421), &fx.acks(&back), &fx.hub)
        .await
        .unwrap();
    fx.store()
        .admit_events("a", &a, 1, &[fx.event("speech.start", 3)])
        .unwrap();
    let current = k.private_deliveries(&a, &fx.source, 3).await.unwrap();
    assert_eq!(current.len(), 1);
    for token in [&epoch1[0].0, &epoch2[0].0] {
        assert!(
            k.ack_private_events(&a, &fx.source, 3, token)
                .await
                .is_err()
        );
        assert_eq!(
            k.private_deliveries(&a, &fx.source, 3).await.unwrap(),
            current
        );
    }
    k.ack_private_events(&a, &fx.source, 3, &current[0].0)
        .await
        .unwrap();
    assert!(
        k.private_deliveries(&a, &fx.source, 3)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn ownership_delivery_identity_is_immutable_and_reopens_without_rekey() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let raw = fx.raw();
    let original: Vec<u8> = raw
        .query_row("SELECT nonce FROM private_delivery_identity", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(original.len(), 32);
    for query in [
        "UPDATE private_delivery_identity SET nonce=randomblob(32)",
        "DELETE FROM private_delivery_identity",
        "INSERT OR REPLACE INTO private_delivery_identity VALUES(1,randomblob(32))",
    ] {
        assert!(raw.execute(query, []).is_err());
    }
    drop(k);
    let reopened = fx.store();
    let now: Vec<u8> = reopened
        .db
        .query_row("SELECT nonce FROM private_delivery_identity", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(now, original);
}
