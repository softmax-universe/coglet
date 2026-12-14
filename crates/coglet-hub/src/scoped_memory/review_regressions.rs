use super::*;

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn publication_and_restore_advance_clock_floor_across_reopen() {
    let mut f = Fixture::new();
    let mut r = f
        .install(vec![record("imported", "owner", "scope")])
        .unwrap();
    f.compute(&mut r, "01", query()).unwrap();
    f.now = 80;
    assert_eq!(f.publish(&r, "01").unwrap(), ["synthetic blue moon"]);
    f.reopen();
    f.now = 11;
    assert_eq!(f.publish(&r, "01"), Err(DENIED));
    assert!(f.restore().is_err());
    f.now = 81;
    assert_eq!(f.restore().unwrap().binding(), r.binding());
    f.reopen();
    f.now = 80;
    assert_eq!(f.publish(&r, "01"), Err(DENIED));
}

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn transaction_seam_acquires_writer_before_authority_reads() {
    let mut f = Fixture::new();
    let other = Store::open(f.path()).unwrap();
    crate::sqlite::busy_timeout(&other.db, Duration::ZERO).unwrap();
    let tx = f
        .store
        .db
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    f.eligibility.check(&tx, 10).unwrap();
    assert!(
        other
            .db
            .execute("UPDATE proto_delegations SET active=0", [])
            .is_err()
    );
    tx.rollback().unwrap();
    other
        .db
        .execute("UPDATE proto_delegations SET active=0", [])
        .unwrap();
    let tx = f
        .store
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(f.eligibility.check(&tx, 10).is_err());
}

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn transaction_seam_refuses_stale_deferred_snapshot_after_revoke() {
    let mut f = Fixture::new();
    let other = Store::open(f.path()).unwrap();
    let tx = f
        .store
        .db
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let active: bool = tx
        .query_row("SELECT active FROM proto_delegations LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(active);
    other
        .db
        .execute("UPDATE proto_delegations SET active=0", [])
        .unwrap();
    assert!(
        f.eligibility.check(&tx, 10).is_err(),
        "stale reader cannot upgrade to a current writer fence"
    );
}
