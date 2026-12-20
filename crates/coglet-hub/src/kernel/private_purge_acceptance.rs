//! ADR-0038 joined LOCAL purge/fence acceptance, not wire qualification.
//! Both directions use the same real Kernel and durable DeviceHandlers. No
//! manufactured ACKs, new grants, leases, or inherited historical authority.
use super::*;

fn batch_receipts(db: &Connection) -> Vec<(String, String, String, String)> {
    db.prepare("SELECT peer,target,offset,next FROM batches ORDER BY peer,target,offset")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap()
}

fn source_watermark(db: &Connection, target: &str, source: &str) -> String {
    db.query_row(
        "SELECT seq FROM watermarks WHERE target=?1 AND source=?2",
        params![target, source],
        |r| r.get(0),
    )
    .unwrap()
}

fn registrations(db: &Connection) -> Vec<(String, String)> {
    db.prepare("SELECT target,config FROM registry ORDER BY target")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_owner_transfer_purges_and_fences() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let (a, b) = (cog(&fx.a), cog(&fx.b));
    let old = Host::new(&fx, &fx.dev_a, std::slice::from_ref(&a));
    let new = Host::new(&fx, &fx.dev_b, std::slice::from_ref(&b));
    provision(&fx, &old, &new).await;
    let raw = fx.raw();
    let registry = registrations(&raw);
    let mut store = fx.store();
    let mut event1 = fx.event("speech.start", 1);
    event1["correlation_id"] = json!(id(950));
    let batch1 = [event1.clone()];
    assert_eq!(store.admit_events("a-peer", &a, 0, &batch1).unwrap(), 1);
    let epoch1 = k.private_deliveries(&a, &fx.source, 1).await.unwrap();
    assert_eq!(epoch1.len(), 1);
    assert_eq!(epoch1[0].1, event1);
    assert!(holds_secret(&raw));
    let receipts1 = batch_receipts(&raw);
    assert_eq!(receipts1.len(), 1);
    let permit1 = old.export(&fx, &fx.a, "alice").unwrap();
    old.handler.recheck_private_export(&permit1).unwrap();

    let request = fx.req(951, &fx.a, 1, &fx.b, &["speech.start"]);
    let prep = k
        .prepare_private_transfer("admin", request.clone(), &fx.hub)
        .await
        .unwrap();
    assert_eq!(prep.terms().new_epoch, 2);
    for (target, epoch) in [(&a, 1), (&b, 2)] {
        assert!(
            k.private_deliveries(target, &fx.source, epoch)
                .await
                .is_err()
        );
        assert!(
            store
                .admit_events("fenced", target, 0, &[fx.event("speech.start", 2)])
                .is_err()
        );
    }
    assert!(
        k.ack_private_events(&a, &fx.source, 1, &epoch1[0].0)
            .await
            .is_err()
    );
    for host in [&old, &new] {
        host.handler.pin_private_transfer(&prep).await.unwrap();
    }
    let (handler, preparation, runtime_key) = (old.handler.clone(), prep.clone(), old.key.clone());
    let mut pending = tokio::spawn(async move {
        handler
            .prepare_private_transfer(&preparation, &runtime_key)
            .await
    });
    wait_fenced(&old, &fx, &fx.a).await;
    assert!(old.handler.recheck_private_export(&permit1).is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut pending)
            .await
            .is_err(),
        "genuine ACK must wait for captured publication custody"
    );
    let new_ack = new
        .handler
        .prepare_private_transfer(&prep, &new.key)
        .await
        .unwrap();
    assert!(
        k.commit_private_transfer("admin", &id(951), std::slice::from_ref(&new_ack), &fx.hub)
            .await
            .is_err()
    );
    drop(permit1);
    let old_ack = tokio::time::timeout(Duration::from_secs(3), pending)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    old_ack
        .verify(&prep, &old.key.public().to_string())
        .unwrap();
    new_ack
        .verify(&prep, &new.key.public().to_string())
        .unwrap();
    let acks = [old_ack, new_ack];
    let cert = k
        .commit_private_transfer("admin", &id(951), &acks, &fx.hub)
        .await
        .unwrap();
    assert_eq!(
        count(&raw, "SELECT count(*) FROM events"),
        0,
        "old queue purged"
    );
    assert!(
        !holds_secret(&raw),
        "queued AND retry-retained plaintext purged"
    );
    assert_eq!(batch_receipts(&raw), receipts1);
    assert_eq!(source_watermark(&raw, &a, &fx.source), "1");
    assert_eq!(source_watermark(&raw, &b, &fx.source), "1");
    assert_eq!(registrations(&raw), registry);
    assert_eq!(store.admit_events("a-peer", &a, 0, &batch1).unwrap(), 1);
    let mut conflicting = batch1.clone();
    conflicting[0]["payload"]["text"] = json!("conflicting retry");
    assert!(matches!(
        store.admit_events("a-peer", &a, 0, &conflicting),
        Err(Error::Conflict(_))
    ));
    conflicting = batch1.clone();
    conflicting[0]["correlation_id"] = json!(id(952));
    assert!(matches!(
        store.admit_events("a-peer", &a, 0, &conflicting),
        Err(Error::Conflict(_))
    ));
    assert_eq!(count(&raw, "SELECT count(*) FROM events"), 0);
    assert!(
        !holds_secret(&raw),
        "receipt lookup cannot resurrect revoked payload"
    );
    assert!(
        store.admit_events("b-peer", &b, 0, &batch1).is_err(),
        "source watermark carried"
    );
    for host in [&old, &new] {
        host.handler.commit_private_transfer(&cert).await.unwrap();
    }
    assert!(old.export(&fx, &fx.a, "alice").is_err());
    assert!(new.export(&fx, &fx.b, "alice").is_err());
    new.handler
        .bind_private_actor(&b, &fx.source, 2, "bob")
        .await
        .unwrap();
    let permit2 = new.export(&fx, &fx.b, "bob").unwrap();
    assert_eq!(permit2.epoch(), 2);
    new.handler.recheck_private_export(&permit2).unwrap();
    assert!(
        new.handler
            .authorize_private_export(&b, &fx.source, "speech.end", "bob")
            .is_err()
    );
    let mut event2 = fx.event("speech.start", 2);
    event2["correlation_id"] = json!(id(953));
    let batch2 = [event2.clone()];
    assert_eq!(store.admit_events("b-peer", &b, 0, &batch2).unwrap(), 1);
    let epoch2 = k.private_deliveries(&b, &fx.source, 2).await.unwrap();
    assert_eq!(epoch2.len(), 1);
    assert_eq!(epoch2[0].1, event2);
    let wrong_source = format!("surface:{}", key(40).public());
    for (target, source, epoch, token) in [
        (&b, &fx.source, 2, &epoch1[0].0),
        (&a, &fx.source, 2, &epoch2[0].0),
        (&b, &wrong_source, 2, &epoch2[0].0),
        (&b, &fx.source, 1, &epoch2[0].0),
    ] {
        assert!(
            k.ack_private_events(target, source, epoch, token)
                .await
                .is_err()
        );
        assert_eq!(
            k.private_deliveries(&b, &fx.source, 2).await.unwrap(),
            epoch2
        );
    }
    // Correlation is not a caller argument: the opaque token binds its captured
    // event digest. Fault-inject ONLY that stored field, then restore exact bytes.
    let retained: String = raw
        .query_row("SELECT event FROM events", [], |r| r.get(0))
        .unwrap();
    let mut changed: Value = serde_json::from_str(&retained).unwrap();
    changed["correlation_id"] = json!(id(954));
    raw.execute("UPDATE events SET event=?1", [changed.to_string()])
        .unwrap();
    assert!(
        k.ack_private_events(&b, &fx.source, 2, &epoch2[0].0)
            .await
            .is_err()
    );
    assert_eq!(count(&raw, "SELECT count(*) FROM events"), 1);
    raw.execute("UPDATE events SET event=?1", [&retained])
        .unwrap();
    assert_eq!(
        k.private_deliveries(&b, &fx.source, 2).await.unwrap(),
        epoch2
    );
    // Identical registration and terminal retries never reacquire A or repurge B.
    k.register(fx.reg_a()).await.unwrap();
    k.register(fx.reg_b()).await.unwrap();
    let mut changed_registration = fx.reg_b();
    changed_registration.events = fx.speech(&["speech.start"]);
    assert!(k.register(changed_registration).await.is_err());
    assert_eq!(registrations(&raw), registry);
    assert_eq!(
        k.private_policy(&fx.source).await.unwrap().unwrap().owner,
        b
    );
    assert_eq!(
        k.prepare_private_transfer("admin", request, &fx.hub)
            .await
            .unwrap()
            .encode(),
        prep.encode()
    );
    assert_eq!(
        k.commit_private_transfer("admin", &id(951), &acks, &fx.hub)
            .await
            .unwrap()
            .encode(),
        cert.encode()
    );
    assert_eq!(
        k.private_deliveries(&b, &fx.source, 2).await.unwrap(),
        epoch2
    );
    let receipts2 = batch_receipts(&raw);
    assert_eq!(receipts2.len(), 2);

    // Genuine reverse saga, including B's held publication and both real ACKs.
    let reverse = k
        .prepare_private_transfer(
            "admin",
            fx.req(955, &fx.b, 2, &fx.a, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    assert_eq!(
        (reverse.terms().old_epoch, reverse.terms().new_epoch),
        (2, 3)
    );
    for host in [&old, &new] {
        host.handler.pin_private_transfer(&reverse).await.unwrap();
    }
    let (handler, preparation, runtime_key) =
        (new.handler.clone(), reverse.clone(), new.key.clone());
    let mut pending = tokio::spawn(async move {
        handler
            .prepare_private_transfer(&preparation, &runtime_key)
            .await
    });
    wait_fenced(&new, &fx, &fx.b).await;
    assert!(new.handler.recheck_private_export(&permit2).is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut pending)
            .await
            .is_err()
    );
    let reverse_a = old
        .handler
        .prepare_private_transfer(&reverse, &old.key)
        .await
        .unwrap();
    drop(permit2);
    let reverse_b = tokio::time::timeout(Duration::from_secs(3), pending)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    reverse_a
        .verify(&reverse, &old.key.public().to_string())
        .unwrap();
    reverse_b
        .verify(&reverse, &new.key.public().to_string())
        .unwrap();
    let reverse_acks = [reverse_a, reverse_b];
    let reversed = k
        .commit_private_transfer("admin", &id(955), &reverse_acks, &fx.hub)
        .await
        .unwrap();
    for host in [&old, &new] {
        host.handler
            .commit_private_transfer(&reversed)
            .await
            .unwrap();
    }
    assert_eq!(count(&raw, "SELECT count(*) FROM events"), 0);
    assert!(!holds_secret(&raw));
    assert_eq!(batch_receipts(&raw), receipts2);
    assert_eq!(source_watermark(&raw, &a, &fx.source), "2");
    assert_eq!(source_watermark(&raw, &b, &fx.source), "2");
    assert_eq!(store.admit_events("a-peer", &a, 0, &batch1).unwrap(), 1);
    assert_eq!(store.admit_events("b-peer", &b, 0, &batch2).unwrap(), 1);
    assert!(!holds_secret(&raw));
    assert!(
        store.admit_events("a-peer", &a, 1, &batch2).is_err(),
        "reverse carries source watermark too"
    );
    assert!(
        old.export(&fx, &fx.a, "alice").is_err(),
        "A epoch-one actor cannot revive"
    );
    assert!(new.export(&fx, &fx.b, "bob").is_err());
    for (host, target, epoch, actor) in [(&old, &a, 1, "alice"), (&new, &b, 2, "bob")] {
        assert!(
            host.handler
                .bind_private_actor(target, &fx.source, epoch, actor)
                .await
                .is_err()
        );
        assert!(
            k.private_deliveries(target, &fx.source, epoch)
                .await
                .is_err()
        );
    }
    old.handler
        .bind_private_actor(&a, &fx.source, 3, "carol")
        .await
        .unwrap();
    let permit3 = old.export(&fx, &fx.a, "carol").unwrap();
    assert_eq!(permit3.epoch(), 3);
    old.handler.recheck_private_export(&permit3).unwrap();
    let mut event3 = fx.event("speech.start", 3);
    event3["correlation_id"] = json!(id(956));
    assert_eq!(
        store
            .admit_events("a-peer", &a, 1, std::slice::from_ref(&event3))
            .unwrap(),
        2
    );
    let current = k.private_deliveries(&a, &fx.source, 3).await.unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].1, event3);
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
    // Earlier signed artifacts are retained lookup results, not rollback power.
    for host in [&old, &new] {
        host.handler
            .prepare_private_transfer(&prep, &host.key)
            .await
            .unwrap();
        host.handler.commit_private_transfer(&cert).await.unwrap();
    }
    assert_eq!(old.state(&fx, &fx.a).await.epoch, 3);
    assert_eq!(new.state(&fx, &fx.b).await.epoch, 3);
    old.handler.recheck_private_export(&permit3).unwrap();
    assert_eq!(
        k.private_policy(&fx.source).await.unwrap().unwrap().epoch,
        3
    );
    assert_eq!(registrations(&raw), registry);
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
