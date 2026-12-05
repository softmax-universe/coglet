//! Component custody/authority tests. Producer history is explicitly scripted;
//! these do not certify native probation or private-state rollback.
use super::*;
use crate::kernel::promotion::restore;

async fn stable_rig() -> Rig {
    let rig = Rig::new(true).await;
    let first = rig.ordinary(rig.health(1, INITIAL_MS, 0));
    assert!(matches!(
        rig.begin().await.unwrap(),
        SupervisionDecision::Observing
    ));
    first.await.unwrap();
    for i in 1..=11 {
        let now = INITIAL_MS + i * 90;
        rig.now.store(now, Ordering::SeqCst);
        let task = rig.ordinary(rig.health(i + 1, now, i));
        assert!(matches!(
            rig.check(&rig.kernel).await.unwrap(),
            SupervisionDecision::Observing
        ));
        task.await.unwrap();
    }
    rig.now.store(INITIAL_MS + 1000, Ordering::SeqCst);
    let task = rig.ordinary(rig.health(13, INITIAL_MS + 1000, 12));
    assert!(matches!(
        rig.check(&rig.kernel).await.unwrap(),
        SupervisionDecision::Stable
    ));
    task.await.unwrap();
    rig
}

#[tokio::test]
async fn retained_restore_signed_bytes_reopen_and_fresh_authority_not_ordinary_promotion() {
    let rig = stable_rig().await;
    let target = &rig.binding.target;
    let operation = "d1".repeat(16);
    let mut base = fixture_files();
    base.insert("broken.txt".into(), "ff".into());
    let base_tree = code_tree_hash(&base).unwrap();
    let mut db = rig.db();
    let files: Vec<u8> = db
        .query_row("SELECT files FROM promotion_lkg_snapshots", [], |r| {
            r.get(0)
        })
        .unwrap();
    let stable: Vec<u8> = db
        .query_row("SELECT applied FROM promotion_probation_pins", [], |r| {
            r.get(0)
        })
        .unwrap();
    let stable: Value = serde_json::from_slice(&stable).unwrap();
    let repo: String = db
        .query_row("SELECT repo FROM policy_registry", [], |r| r.get(0))
        .unwrap();
    let policy_revision: String = db
        .query_row("SELECT revision FROM policy_current", [], |r| r.get(0))
        .unwrap();
    let patch = wire::encode(&signed(
        target,
        json!({"revision":rig.binding.commit,"base":base_tree,
        "generation":101,"files":[{"path":"broken.txt"}]}),
    ))
    .unwrap();
    let i = json!({"target":target,"device":rig.device.to_string(),"router":rig.hub.to_string(),"caller":caller(),
        "failed_generation":"3","generation":"101","floor":"3","policy":policy_revision,"repo":repo,
        "candidate":rig.binding.commit,"base_tree":base_tree,"wasm":fixture_wasm_hash(),
        "signature_ref":"artifact:build","stable_applied":stable["result"],
        "authorization":"grant-v1","grant_generation":3,"delegation_generation":9});
    // Explicit test-only persistence cut, equivalent to a committed signing
    // outbox. No applied/stopped receipt is manufactured for the new operation.
    db.execute(
        "UPDATE promotion_state SET state='rollback_required',generation='3',live_commit=?1",
        [&base_tree],
    )
    .unwrap();
    db.execute(
        "INSERT INTO promotion_restore_v1 VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            operation,
            "d2".repeat(16),
            target,
            serde_json::to_vec(&i).unwrap(),
            dispatch_check::encode_base(&base).unwrap(),
            files
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO promotion_restore_signed_v1 VALUES(?1,?2)",
        params![operation, patch],
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    custody::claim_signing(&tx, target, &operation, 101).unwrap();
    tx.execute(
        "UPDATE promotion_signing_watermarks SET generation='101'",
        [],
    )
    .unwrap();
    tx.commit().unwrap();
    drop(db);
    let mut db = rig.db();
    let tx = db.transaction().unwrap();
    let e = dispatch_check::Eligibility {
        target,
        operation: &operation,
        device: rig.device,
        authority: &FixtureAuthority,
        hub: rig.hub,
        clock: &|| Some(10),
    };
    let command = restore::check(&e, &tx, false).unwrap();
    assert_eq!(command.bundle, patch);
    assert!(custody::attempt(&tx, &operation).unwrap().is_none());
    assert!(custody::terminal(&tx, &operation).unwrap().is_none());
    assert!(
        restore::check(&e, &tx, true).is_err(),
        "lookup cannot invent an original attempt"
    );
    let samples = std::cell::Cell::new(0u8);
    let regressing = || {
        let n = samples.get();
        samples.set(n + 1);
        Some(if n == 0 { 10 } else { 9 })
    };
    let regressing_eligibility = dispatch_check::Eligibility {
        target,
        operation: &operation,
        device: rig.device,
        authority: &FixtureAuthority,
        hub: rig.hub,
        clock: &regressing,
    };
    assert!(restore::check(&regressing_eligibility, &tx, false).is_err());
    tx.rollback().unwrap();
    // Crash cut after one attempted command: reopening may observe ONLY the
    // original operation. A late applied ack never causes a second patch send.
    let request = patch_request(target, &operation, &command);
    let tx = db.transaction().unwrap();
    custody::claim(&tx, &request, &command.sha256).unwrap();
    tx.commit().unwrap();
    drop(db);
    let mut db = rig.db();
    let tx = db.transaction().unwrap();
    assert!(restore::check(&e, &tx, true).is_ok());
    assert!(custody::terminal(&tx, &operation).unwrap().is_none());
    let late = json!({"type":"reply","correlation_id":"d3".repeat(16),
        "result":{"state":"applied","operation_id":operation,"step":5,"error":null}});
    custody::record(&tx, &request, &late).unwrap();
    tx.commit().unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(custody::terminal(&tx, &operation).unwrap(), Some(late));
    assert!(custody::claim(&tx, &request, &command.sha256).is_err());
    tx.rollback().unwrap();
    for sql in [
        "UPDATE promotion_restore_v1 SET target='other'",
        "DELETE FROM promotion_restore_v1",
        "INSERT OR REPLACE INTO promotion_restore_v1 SELECT * FROM promotion_restore_v1",
        "INSERT OR REPLACE INTO promotion_restore_v1 SELECT 'eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee',failed,target,intent,base,files FROM promotion_restore_v1",
        "UPDATE promotion_restore_signed_v1 SET bundle=x'00'",
    ] {
        assert!(db.execute(sql, []).is_err(), "{sql}");
    }
    // Completion must not manufacture a durable success when a writer silently
    // suppresses the required lifecycle write. Its receipt remains historical.
    db.execute_batch("CREATE TRIGGER suppress_restore_state BEFORE UPDATE ON promotion_state BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    let tx = db.transaction().unwrap();
    assert!(restore::complete(&tx, target, &operation).is_err());
    tx.rollback().unwrap();
    db.execute_batch("DROP TRIGGER suppress_restore_state;")
        .unwrap();
    db.execute_batch("CREATE TRIGGER suppress_restore_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    let tx = db.transaction().unwrap();
    assert!(restore::complete(&tx, target, &operation).is_err());
    tx.rollback().unwrap();
    db.execute_batch("DROP TRIGGER suppress_restore_audit;")
        .unwrap();
    let generation: String = db
        .query_row(
            "SELECT generation FROM promotion_state WHERE target=?1",
            [target],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(generation, "3");
    let markers: i64 = db
        .query_row(
            "SELECT count(*) FROM promotion_restore_completed_v1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(markers, 0);

    // A late original receipt cannot overwrite a superseding generation or
    // append a completion claim. Restore the fixture only to test the positive CAS.
    db.execute(
        "UPDATE promotion_state SET generation='102' WHERE target=?1",
        [target],
    )
    .unwrap();
    let before: i64 = db
        .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
        .unwrap();
    let tx = db.transaction().unwrap();
    restore::complete(&tx, target, &operation).unwrap();
    tx.commit().unwrap();
    let after: i64 = db
        .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
        .unwrap();
    assert_eq!(before, after);
    let generation: String = db
        .query_row(
            "SELECT generation FROM promotion_state WHERE target=?1",
            [target],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(generation, "102");
    db.execute(
        "UPDATE promotion_state SET generation='3' WHERE target=?1",
        [target],
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    restore::complete(&tx, target, &operation).unwrap();
    tx.commit().unwrap();
    let after: i64 = db
        .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
        .unwrap();
    assert_eq!(after, before + 1);
    drop(db);
    let mut db = rig.db();
    let tx = db.transaction().unwrap();
    restore::complete(&tx, target, &operation).unwrap();
    tx.commit().unwrap();
    let duplicate: i64 = db
        .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
        .unwrap();
    assert_eq!(duplicate, after);
    let state: (String, String) = db
        .query_row(
            "SELECT generation,state FROM promotion_state WHERE target=?1",
            [target],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(state, ("101".into(), "rollback_required".into()));

    // Current registration revocation refuses even exact historically retained
    // signed code. Cached receipt paths use this same eligibility check.
    db.execute("DELETE FROM registry", []).unwrap();
    let tx = db.transaction().unwrap();
    assert!(restore::check(&e, &tx, true).is_err());
}

#[test]
fn retained_restore_allocator_burns_gaps_and_audit_failure_is_atomic() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let _store = crate::Store::open(&path).unwrap();
    let mut db = Connection::open(&path).unwrap();
    db.execute(
        "INSERT INTO promotion_state VALUES('target','2',NULL,NULL,'rollback_required')",
        [],
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(
        crate::kernel::promotion::reservation::burn(&tx, "target", 50).unwrap(),
        51
    );
    tx.commit().unwrap();
    drop(db);
    let mut db = Connection::open(&path).unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(
        crate::kernel::promotion::reservation::burn(&tx, "target", 3).unwrap(),
        52
    );
    tx.commit().unwrap();
    db.execute_batch(
        "CREATE TRIGGER restore_audit_fail BEFORE INSERT ON audit BEGIN SELECT RAISE(IGNORE); END;",
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(
        crate::kernel::promotion::reservation::burn(&tx, "target", 3).unwrap(),
        53
    );
    assert!(audit(&tx, json!({"method":"operator.restore_reserve"})).is_err());
    tx.rollback().unwrap();
    let value: String = db
        .query_row(
            "SELECT generation FROM promotion_signing_watermarks",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(value, "52");

    db.execute_batch("DROP TRIGGER restore_audit_fail;
        CREATE TRIGGER suppress_restore_burn BEFORE UPDATE ON promotion_signing_watermarks BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    let tx = db.transaction().unwrap();
    assert!(crate::kernel::promotion::reservation::burn(&tx, "target", 3).is_err());
    tx.rollback().unwrap();
    db.execute_batch("DROP TRIGGER suppress_restore_burn;")
        .unwrap();
    for invalid in ["052", "18446744073709551615"] {
        db.execute(
            "UPDATE promotion_signing_watermarks SET generation=?1",
            [invalid],
        )
        .unwrap();
        let tx = db.transaction().unwrap();
        assert!(
            crate::kernel::promotion::reservation::burn(&tx, "target", 3).is_err(),
            "{invalid}"
        );
        tx.rollback().unwrap();
    }
}
