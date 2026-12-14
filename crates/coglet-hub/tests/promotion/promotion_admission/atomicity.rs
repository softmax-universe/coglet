#[tokio::test]
async fn proposal_faults_leave_no_partial_receipt_or_transition_after_restart() {
    for table in ["promotion_proposals", "promotion_receipts", "audit"] {
        let dir = tempfile::tempdir().unwrap();
        let (k, hub, target) = setup(dir.path()).await;
        let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
        let before = k.audit().await.unwrap();
        db.execute_batch(&format!("CREATE TRIGGER injected BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'injected'); END;")).unwrap();
        let input = wire::encode(&propose(&target, "1")).unwrap();
        assert!(
            k.promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority),)
                .await
                .is_err()
        );
        drop(k);
        let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
        for retained in [
            "promotion_proposals",
            "promotion_receipts",
            "promotion_state",
            "promotion_outbox",
        ] {
            assert_eq!(
                db.query_row(&format!("SELECT count(*) FROM {retained}"), [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0,
                "fault={table}, retained={retained}"
            );
        }
        assert_eq!(k.audit().await.unwrap(), before);
        db.execute_batch("DROP TRIGGER injected").unwrap();
        let receipt = k
            .promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority))
            .await
            .unwrap();
        let stored: (Vec<u8>, Vec<u8>) = db
            .query_row("SELECT input,response FROM promotion_receipts", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(stored, (input.clone(), receipt.clone()));
        assert_eq!(
            k.promotion_request(caller(), input, Arc::new(FixtureAuthority),)
                .await
                .unwrap(),
            receipt
        );
    }
}
#[tokio::test]
async fn independent_sqlite_connections_serialize_competing_and_identical_proposals() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let other = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    let input = wire::encode(&propose(&target, "1")).unwrap();
    let (a, b) = tokio::join!(
        k.promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority),),
        other.promotion_request(caller(), input, Arc::new(FixtureAuthority),)
    );
    assert_eq!(a.unwrap(), b.unwrap());
    let mut c = caller();
    c.actor = format!("coglet:{}", "2".repeat(64));
    assert_eq!(
        request(&other, c, &propose(&target, "1")).await["error"]["code"],
        "conflict"
    );
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_receipts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_proposals", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    let mut c = caller();
    c.ticket = Some(TicketLink {
        ticket_id: "e".repeat(32),
        revision: 1,
        evidence_ref: "artifact:other".into(),
    });
    assert_eq!(
        request(&k, c, &propose(&target, "1")).await["error"]["code"],
        "conflict"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_receipts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
}
