use super::*;
#[test]
fn source_clock_fence_initial_sample_error_and_interruption_are_retained() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut store = Store::open(&path).unwrap();
    let epoch = AuthorityEpoch::open(&mut store, "initial-clock").unwrap();
    store.db.execute_batch("CREATE TABLE factory_source_fences_v1(owner TEXT,ticket TEXT,pending INTEGER NOT NULL,PRIMARY KEY(owner,ticket));").unwrap();
    // Sampling failure and loss after a successful sample both leave a durable
    // initial marker; neither may establish a different mapping after reopen.
    assert!(initial_observation(&store.db, "owner", "error", || Err(Error::Denied)).is_err());
    assert!(
        initial_observation(&store.db, "owner", "interrupted", || Ok(
            json!({"unix_ms":123})
        ))
        .is_ok()
    );
    drop(store);
    let store = Store::open(&path).unwrap();
    for ticket in ["error", "interrupted"] {
        let called = std::cell::Cell::new(false);
        assert!(
            initial_observation(&store.db, "owner", ticket, || {
                called.set(true);
                Ok(json!({"unix_ms":1}))
            })
            .is_err()
        );
        assert!(
            !called.get(),
            "a retry must refuse before sampling corrected time"
        );
    }
    assert_eq!(epoch.current().unwrap(), 1);
}

#[test]
fn source_clock_fence_exchange_serializes_revocation_and_rechecks_under_writer() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut store = Store::open(&path).unwrap();
    let epoch = AuthorityEpoch::open(&mut store, "exchange-clock").unwrap();
    store.db.execute_batch("CREATE TABLE factory_source_fences_v1(owner TEXT,ticket TEXT,pending INTEGER NOT NULL,PRIMARY KEY(owner,ticket));").unwrap();
    let (boot, micros) = coglet_runtime::supervisor_clock_sample().unwrap();
    let record = json!({"boot":boot,"continuous_ms":micros/1000,"unix_ms":wall_ms().unwrap()});
    let cut = wall_ms().unwrap() + 60_000;
    observe(&record, &epoch, 1, "owner", "original", cut).unwrap();
    let fence = exchange_fence(&record, &epoch, 1, "owner", "original", cut).unwrap();
    // A separately reopened writer cannot commit revocation across the live
    // transport scope; BEGIN IMMEDIATE is the actual revoke_in writer path.
    let mut revoker = rusqlite::Connection::open(&path).unwrap();
    crate::sqlite::busy_timeout(&revoker, std::time::Duration::ZERO).unwrap();
    assert!(
        revoker
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .is_err()
    );
    drop(fence);
    let tx = revoker
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert_eq!(epoch.revoke_in(&tx).unwrap(), 2);
    tx.commit().unwrap();
    assert!(
        exchange_fence(&record, &epoch, 1, "owner", "original", cut).is_err(),
        "a revocation between observation and transport entry must prevent send"
    );
    // Expiry inside the transport fence is durable even after correction.
    let mut expired = record.clone();
    expired["unix_ms"] = json!(cut);
    assert!(exchange_fence(&expired, &epoch, 2, "owner", "original", cut).is_err());
    assert!(observe(&record, &epoch, 2, "owner", "original", cut).is_err());
}
#[test]
fn source_clock_fence_survives_reopen_and_correction() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut store = Store::open(&path).unwrap();
    let epoch = AuthorityEpoch::open(&mut store, "synthetic-source-clock").unwrap();
    store.db.execute_batch("CREATE TABLE factory_source_fences_v1(owner TEXT,ticket TEXT,pending INTEGER NOT NULL,PRIMARY KEY(owner,ticket));").unwrap();
    let generation = epoch.current().unwrap();
    let (boot, micros) = coglet_runtime::supervisor_clock_sample().unwrap();
    let cut = wall_ms().unwrap() + 60_000;
    let normal = json!({"boot":boot,"continuous_ms":micros/1000,"unix_ms":wall_ms().unwrap()});
    assert!(observe(&normal, &epoch, generation, "owner", "original", cut).is_ok());
    // Synthetic mapping models a forward wall jump, then correction. It is not
    // a production wall-clock mutation or authenticated WAL corruption claim.
    let mut jumped = normal.clone();
    jumped["unix_ms"] = json!(cut + 1);
    assert!(observe(&jumped, &epoch, generation, "owner", "original", cut).is_err());
    assert!(observe(&normal, &epoch, generation, "owner", "original", cut).is_err());
    drop(epoch);
    drop(store);
    let mut store = Store::open(&path).unwrap();
    let epoch = AuthorityEpoch::open(&mut store, "synthetic-source-clock").unwrap();
    assert!(observe(&normal, &epoch, generation, "owner", "original", cut).is_err());
    assert!(observe(&normal, &epoch, generation, "owner", "sibling", cut).is_ok());
    let mut wrong_boot = normal.clone();
    wrong_boot["boot"] = json!("foreign-boot");
    assert!(observe(&wrong_boot, &epoch, generation, "owner", "reboot", cut).is_err());
    assert!(observe(&normal, &epoch, generation, "owner", "reboot", cut).is_err());
    store.db.execute_batch("CREATE TRIGGER deny_clear BEFORE UPDATE ON factory_source_fences_v1 WHEN NEW.ticket='failed-clear' AND NEW.pending=0 BEGIN SELECT RAISE(ABORT,'synthetic storage fault'); END;").unwrap();
    assert!(observe(&normal, &epoch, generation, "owner", "failed-clear", cut).is_err());
    store.db.execute_batch("DROP TRIGGER deny_clear;").unwrap();
    assert!(
        observe(&normal, &epoch, generation, "owner", "failed-clear", cut).is_err(),
        "failed observation retirement must remain fenced"
    );
}
