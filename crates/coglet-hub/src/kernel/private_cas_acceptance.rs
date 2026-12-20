//! ADR-0038 local CAS/transaction acceptance. The administrative API is LOCAL;
//! no new network method, fabricated participant ACK or wire qualification.
use super::*;
use std::cell::RefCell;
use std::sync::mpsc::{self, Receiver, Sender};

type BusyGate = (Sender<()>, Receiver<()>);
thread_local! {
    static BUSY_GATE: RefCell<Option<BusyGate>> = const { RefCell::new(None) };
}
fn writer_contended(attempt: i32) -> bool {
    BUSY_GATE.with(|gate| {
        if let Some((entered, release)) = gate.borrow_mut().take() {
            entered.send(()).unwrap();
            release.recv_timeout(Duration::from_secs(10)).is_ok()
        } else {
            // Bounded SQLite retry after the witnessed initial contention.
            std::thread::sleep(Duration::from_millis(1));
            attempt < 5000
        }
    })
}
fn snapshot(db: &Connection) -> Vec<Vec<Vec<rusqlite::types::Value>>> {
    [
        "private_policy",
        "private_transfer",
        "events",
        "batches",
        "watermarks",
        "audit",
    ]
    .iter()
    .map(|table| {
        let mut q = db
            .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
            .unwrap();
        let columns = q.column_count();
        q.query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap()
    })
    .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_owner_transfer_cas_and_audit_atomic() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let (a, b) = (cog(&fx.a), cog(&fx.b));
    let old = Host::new(&fx, &fx.dev_a, std::slice::from_ref(&a));
    let new = Host::new(&fx, &fx.dev_b, std::slice::from_ref(&b));
    provision(&fx, &old, &new).await;
    let raw = fx.raw();
    fx.store()
        .admit_events("p", &a, 0, &[fx.event("speech.start", 1)])
        .unwrap();
    let original = snapshot(&raw);
    // Stale CAS, malformed intent and pending registration cannot fence or purge.
    for request in [
        fx.req(880, &fx.a, 9, &fx.b, &["speech.start"]),
        fx.req(880, &fx.b, 1, &fx.a, &["speech.start"]),
        fx.req(880, &fx.a, 1, &fx.b, &[]),
        fx.req(880, &fx.a, 1, &fx.b, &["speech.start", "speech.end"]),
    ] {
        assert!(
            k.prepare_private_transfer("admin", request, &fx.hub)
                .await
                .is_err()
        );
        assert_eq!(snapshot(&raw), original);
    }
    let pending = fx.reg_b();
    raw.execute(
        "INSERT INTO provisioning VALUES(?1,?2)",
        params![b, serde_json::to_string(&pending).unwrap()],
    )
    .unwrap();
    assert!(
        k.prepare_private_transfer(
            "admin",
            fx.req(880, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub
        )
        .await
        .is_err()
    );
    assert_eq!(snapshot(&raw), original);
    raw.execute("DELETE FROM provisioning", []).unwrap();
    // Journal INSERT failure must roll back preceding private-result retirement.
    for action in ["ABORT,'journal unavailable'", "IGNORE"] {
        raw.execute_batch(&format!("CREATE TRIGGER fail_phase BEFORE INSERT ON private_transfer BEGIN SELECT RAISE({action}); END;")).unwrap();
        assert!(
            k.prepare_private_transfer(
                "admin",
                fx.req(880, &fx.a, 1, &fx.b, &["speech.start"]),
                &fx.hub
            )
            .await
            .is_err()
        );
        assert_eq!(snapshot(&raw), original);
        raw.execute_batch("DROP TRIGGER fail_phase").unwrap();
    }
    // Both independent connections MUST reach SQLite writer contention before
    // the held writer is released: this is not sequential two-Store CAS.
    let stores = [fx.store(), fx.store()];
    raw.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut workers = Vec::new();
    let mut gates = Vec::new();
    for (store, n) in stores.into_iter().zip([881, 882]) {
        let request = fx.req(n, &fx.a, 1, &fx.b, &["speech.start"]);
        let hub = fx.hub.public().to_string();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        gates.push((entered_rx, release_tx));
        workers.push(std::thread::spawn(move || {
            let mut store = store;
            BUSY_GATE.with(|gate| *gate.borrow_mut() = Some((entered_tx, release_rx)));
            store.db.busy_handler(Some(writer_contended)).unwrap();
            let result = store.private_prepare(&hub, "admin", &request);
            (request, result)
        }));
    }
    for (entered, _) in &gates {
        entered.recv_timeout(Duration::from_secs(10)).unwrap();
    }
    raw.execute_batch("ROLLBACK").unwrap();
    for (_, release) in gates {
        release.send(()).unwrap();
    }
    let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|(_, r)| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|(_, r)| matches!(r, Err(Error::Conflict(_))))
            .count(),
        1
    );
    let (winner, terms) = results.into_iter().find(|(_, r)| r.is_ok()).unwrap();
    let terms = terms.unwrap();
    assert_eq!(count(&raw, "SELECT count(*) FROM private_transfer"), 1);
    assert_eq!(terms.new_epoch, 2);
    let prep = k
        .prepare_private_transfer("admin", winner.clone(), &fx.hub)
        .await
        .unwrap();
    assert_eq!(prep.terms(), terms);
    // ID reuse and registry writers cannot alter the retained preparation.
    let mut conflicting = winner.clone();
    conflicting.event_kinds = vec!["speech.end".into()];
    let prepared = snapshot(&raw);
    assert!(
        k.prepare_private_transfer("admin", conflicting, &fx.hub)
            .await
            .is_err()
    );
    assert!(
        k.prepare_private_transfer("other-admin", winner.clone(), &fx.hub)
            .await
            .is_err()
    );
    let mut changed = fx.reg_b();
    changed.grant_generation += 1;
    assert!(k.register(changed).await.is_err());
    assert_eq!(snapshot(&raw), prepared);
    // These ACKs come from the SAME real durable receiver libraries, after drain.
    old.handler.pin_private_transfer(&prep).await.unwrap();
    new.handler.pin_private_transfer(&prep).await.unwrap();
    let acks = [
        old.handler
            .prepare_private_transfer(&prep, &old.key)
            .await
            .unwrap(),
        new.handler
            .prepare_private_transfer(&prep, &new.key)
            .await
            .unwrap(),
    ];
    // Pinned generation is revalidated even if a privileged local registry edit
    // races the saga. Restore the exact original bytes, never re-provision ACKs.
    let config: String = raw
        .query_row("SELECT config FROM registry WHERE target=?1", [&b], |r| {
            r.get(0)
        })
        .unwrap();
    let mut changed: Value = serde_json::from_str(&config).unwrap();
    changed["delegation"]["statement"]["generation"] = json!(2);
    raw.execute(
        "UPDATE registry SET config=?1 WHERE target=?2",
        params![changed.to_string(), b],
    )
    .unwrap();
    assert!(
        k.commit_private_transfer("admin", &winner.transfer_id, &acks, &fx.hub)
            .await
            .is_err()
    );
    assert_eq!(snapshot(&raw), prepared);
    raw.execute(
        "UPDATE registry SET config=?1 WHERE target=?2",
        params![config, b],
    )
    .unwrap();
    // Independent terminal-receipt, audit, payload, batch and watermark failures:
    // every mutation before the failed write must roll back atomically.
    for trigger in [
        "CREATE TRIGGER fail_phase BEFORE UPDATE ON private_transfer WHEN NEW.state='committed' BEGIN SELECT RAISE(ABORT,'receipt unavailable'); END;",
        "CREATE TRIGGER fail_phase BEFORE UPDATE ON private_transfer WHEN NEW.state='committed' BEGIN SELECT RAISE(IGNORE); END;",
        "CREATE TRIGGER fail_phase BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.phase')='committed' BEGIN SELECT RAISE(ABORT,'audit unavailable'); END;",
        "CREATE TRIGGER fail_phase BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.phase')='committed' BEGIN SELECT RAISE(IGNORE); END;",
        "CREATE TRIGGER fail_phase BEFORE DELETE ON events BEGIN SELECT RAISE(IGNORE); END;",
        "CREATE TRIGGER fail_phase BEFORE UPDATE ON batches BEGIN SELECT RAISE(IGNORE); END;",
        "CREATE TRIGGER fail_phase BEFORE INSERT ON watermarks BEGIN SELECT RAISE(IGNORE); END;",
    ] {
        raw.execute_batch(trigger).unwrap();
        assert!(
            k.commit_private_transfer("admin", &winner.transfer_id, &acks, &fx.hub)
                .await
                .is_err(),
            "{trigger}"
        );
        assert_eq!(snapshot(&raw), prepared, "{trigger}");
        for (host, target) in [(&old, &fx.a), (&new, &fx.b)] {
            assert_eq!(host.state(&fx, target).await.state, PrivateState::Fenced);
            assert!(host.export(&fx, target, "alice").is_err());
        }
        assert!(k.private_deliveries(&a, &fx.source, 1).await.is_err());
        assert!(k.private_deliveries(&b, &fx.source, 2).await.is_err());
        raw.execute_batch("DROP TRIGGER fail_phase").unwrap();
    }
    let cert = k
        .commit_private_transfer("admin", &winner.transfer_id, &acks, &fx.hub)
        .await
        .unwrap();
    assert!(!holds_secret(&raw));
    assert_eq!(count(&raw, "SELECT count(*) FROM events"), 0);
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM private_transfer WHERE state='committed' AND ack_digests IS NOT NULL"
        ),
        1
    );
    let committed = snapshot(&raw);
    assert_eq!(
        k.commit_private_transfer("admin", &winner.transfer_id, &acks, &fx.hub)
            .await
            .unwrap()
            .encode(),
        cert.encode()
    );
    assert_eq!(snapshot(&raw), committed);
    for host in [&old, &new] {
        host.handler.commit_private_transfer(&cert).await.unwrap();
    }
    new.handler
        .bind_private_actor(&b, &fx.source, 2, "bob")
        .await
        .unwrap();
    assert!(old.export(&fx, &fx.a, "alice").is_err());
    new.handler
        .recheck_private_export(&new.export(&fx, &fx.b, "bob").unwrap())
        .unwrap();
    assert!(
        fx.store()
            .admit_events("new", &b, 0, &[fx.event("speech.start", 1)])
            .is_err()
    );
    fx.store()
        .admit_events("new", &b, 0, &[fx.event("speech.start", 2)])
        .unwrap();
    assert_eq!(
        k.private_deliveries(&b, &fx.source, 2).await.unwrap().len(),
        1
    );
    // Overflow never allocates or fences, on a separate independently opened root.
    let overflow = Fx::new();
    let overflow_kernel = overflow.ready().await;
    overflow
        .raw()
        .execute("UPDATE private_policy SET epoch='18446744073709551615'", [])
        .unwrap();
    let before = snapshot(&overflow.raw());
    assert!(matches!(
        overflow_kernel
            .prepare_private_transfer(
                "admin",
                overflow.req(883, &overflow.a, u64::MAX, &overflow.b, &["speech.start"]),
                &overflow.hub
            )
            .await,
        Err(Error::Full)
    ));
    assert_eq!(snapshot(&overflow.raw()), before);
}
