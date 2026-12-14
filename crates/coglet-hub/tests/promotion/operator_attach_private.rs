//! ADR-0047 store-layer qualification; NOT authenticated service/daemon proof.
use coglet_hub::{
    Store,
    operator::{
        PeerIdentity, Request,
        private::{ObservationBasis, RESULT_BOUND, attach_purge_in},
    },
};
use serde_json::{Value, json};

fn peer() -> PeerIdentity {
    PeerIdentity {
        uid: 7,
        gid: None,
        pid: None,
    }
}
fn basis() -> ObservationBasis {
    ObservationBasis {
        actor: format!("coglet:{}", "33".repeat(32)),
        grant_generation: 2,
        delegation_generation: 3,
        policy_sha256: "44".repeat(32),
        monotonic_epoch: "55".repeat(16),
    }
}
fn req(id: &str, tail: bool) -> Request {
    let (device, target) = ("11".repeat(32), format!("coglet:{}", "22".repeat(32)));
    let (op, params) = if tail {
        (
            "manage.tail_log",
            json!({"device":device,"target":target,"tail":{"from_offset":10}}),
        )
    } else {
        (
            "manage.read",
            json!({"device":device,"target":target,"read":{"path":"/logs/a.jsonl","offset":0,"limit":65536}}),
        )
    };
    Request::parse(
        &serde_json::to_vec(&json!({"version":"local-2","operation_id":id,
        "op":op,"timeout_ms":100,"params":params}))
        .unwrap(),
    )
    .unwrap()
}
fn changed(r: &Request, field: &str, value: Value) -> Request {
    let mut v = r.value().clone();
    v[field] = value;
    Request::parse(&serde_json::to_vec(&v).unwrap()).unwrap()
}
fn admit(s: &mut Store, r: &Request) -> Value {
    s.attach_admit(peer(), r, &basis(), 1000, 4 * RESULT_BOUND)
        .unwrap()
}
fn tail_result() -> Value {
    json!({"hex":"6162","next_offset":12})
}
fn unavailable() -> Value {
    json!({"code":"unavailable","message":"unavailable","retryable":true,"details":{}})
}
fn count(db: &rusqlite::Connection, table: &str) -> i64 {
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[test]
fn operator_attach_private_result_atomicity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.sqlite");
    let r = req(&"ab".repeat(16), true);
    let mut store = Store::open(&path).unwrap();
    assert!(store.attach_commit(7, &r, tail_result()).is_err());
    admit(&mut store, &r);
    admit(&mut store, &r);
    assert_eq!(store.attach_reserved_bytes().unwrap(), RESULT_BOUND);
    for bad in [
        json!({"hex":"6162","next_offset":13}),
        json!({"hex":"6","next_offset":10}),
        json!({"hex":"6A","next_offset":11}),
        json!({"hex":"6162","next_offset":12,"x":1}),
        json!({"text":"x"}),
    ] {
        assert!(store.attach_commit(7, &r, bad).is_err());
    }
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER fail_finish BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='operator.finish' BEGIN SELECT RAISE(ABORT,'test fault'); END;").unwrap();
    assert!(store.attach_commit(7, &r, tail_result()).is_err());
    assert_eq!(store.attach_reserved_bytes().unwrap(), RESULT_BOUND);
    assert_eq!(
        store.attach_retrieve(7, &r).unwrap()["receipt"]["state"],
        "queued"
    );
    assert!(
        db.query_row("SELECT payload IS NULL FROM operator_private", [], |r| r
            .get::<_, bool>(
            0
        ))
        .unwrap()
    );
    db.execute_batch("DROP TRIGGER fail_finish").unwrap();
    let done = store.attach_commit(7, &r, tail_result()).unwrap();
    assert_eq!(done["receipt"]["state"], "applied");
    assert_eq!(done["result"], tail_result());
    assert!(
        store
            .attach_commit(7, &r, json!({"hex":"6364","next_offset":12}))
            .is_err()
    );
    drop(store);
    let mut store = Store::open(&path).unwrap();
    let resp: String = db
        .query_row("SELECT response FROM operator_operations", [], |r| r.get(0))
        .unwrap();
    let audit: String = db
        .query_row("SELECT group_concat(record) FROM audit", [], |r| r.get(0))
        .unwrap();
    assert!(!resp.contains("6162") && !audit.contains("6162"));
    let again = store.attach_retrieve(7, &r).unwrap();
    assert_eq!(again["result"], tail_result());
    assert_eq!(again["receipt"], done["receipt"]);
    assert_eq!(store.attach_purge(7, &"11".repeat(32), None).unwrap(), 1);
    assert_eq!(store.attach_reserved_bytes().unwrap(), 0);
    assert!(store.attach_retrieve(7, &r).is_err());
    assert!(store.attach_commit(7, &r, tail_result()).is_err());
    assert_eq!(admit(&mut store, &r)["receipt"], done["receipt"]);
    assert!(
        store.attach_retrieve(7, &r).is_err(),
        "same original basis cannot resurrect purged payload"
    );
}

#[test]
fn operator_attach_private_quota_and_failure_release() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.sqlite");
    let mut store = Store::open(&path).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let quota = RESULT_BOUND + RESULT_BOUND / 2;
    let (a, b) = (req(&"a1".repeat(16), true), req(&"b2".repeat(16), false));
    store
        .attach_admit(peer(), &a, &basis(), 1000, quota)
        .unwrap();
    assert!(
        store
            .attach_admit(peer(), &b, &basis(), 1000, quota)
            .is_err()
    );
    assert_eq!(
        count(&db, "operator_operations"),
        1,
        "quota rejection must not consume ID"
    );
    assert_eq!(count(&db, "operator_observations"), 1);
    assert_eq!(count(&db, "operator_private"), 1);
    let failed=store.attach_fail(7,&a,json!({"code":"unavailable","message":"PRIVATE-TEXT","retryable":true,"details":{"private":"SECRET"}})).unwrap();
    assert_eq!(failed["receipt"]["state"], "failed");
    assert!(failed["result"].is_null());
    assert_eq!(failed["error"], unavailable());
    assert_eq!(failed["receipt"]["error"], failed["error"]);
    assert!(!serde_json::to_string(&failed).unwrap().contains("PRIVATE"));
    assert_eq!(store.attach_reserved_bytes().unwrap(), 0);
    store
        .attach_admit(peer(), &b, &basis(), 1000, quota)
        .unwrap();
    assert_eq!(
        store
            .attach_admit(peer(), &a, &basis(), 9999, quota)
            .unwrap(),
        failed
    );
    assert!(store.attach_commit(7, &a, tail_result()).is_err());
    assert_eq!(
        store.attach_reserved_bytes().unwrap(),
        RESULT_BOUND,
        "failed retry cannot reserve again"
    );
}

#[test]
fn operator_attach_atomic_admission_faults_do_not_consume_ids() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.sqlite");
    let mut store = Store::open(&path).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let r = req(&"a2".repeat(16), true);
    for table in ["audit", "operator_observations", "operator_private"] {
        db.execute_batch(&format!("CREATE TRIGGER fail_admit BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'test fault'); END;")).unwrap();
        assert!(
            store
                .attach_admit(peer(), &r, &basis(), 1000, 4 * RESULT_BOUND)
                .is_err()
        );
        for t in [
            "operator_operations",
            "operator_observations",
            "operator_private",
            "audit",
        ] {
            assert_eq!(count(&db, t), 0, "rolled back {t} after {table} fault");
        }
        db.execute_batch("DROP TRIGGER fail_admit").unwrap();
    }
    assert!(
        store
            .attach_admit(peer(), &r, &basis(), u64::MAX, 4 * RESULT_BOUND)
            .is_err()
    );
    assert_eq!(count(&db, "operator_operations"), 0);
    admit(&mut store, &r);
    assert_eq!(count(&db, "operator_operations"), 1);
}

#[test]
fn operator_attach_original_pins_deadline_and_lookup_are_immutable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.sqlite");
    let mut store = Store::open(&path).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let r = req(&"a3".repeat(16), true);
    assert!(store.attach_retrieve(7, &r).is_err());
    assert!(store.attach_admission(7, &r).is_err());
    assert_eq!(
        count(&db, "operator_operations"),
        0,
        "lookup must never create ID"
    );
    let queued = admit(&mut store, &r);
    let original = store.attach_admission(7, &r).unwrap();
    assert_eq!(
        (
            original.first_timeout_ms,
            original.admitted_ms,
            original.deadline_ms
        ),
        (100, 1000, 1100)
    );
    assert_eq!(original.child_id.len(), 32);
    assert_eq!(
        original.remaining_ms(&basis().monotonic_epoch, 1050),
        Some(50)
    );
    assert_eq!(
        original.remaining_ms(&basis().monotonic_epoch, 1100),
        Some(0)
    );
    assert_eq!(original.remaining_ms(&basis().monotonic_epoch, 1101), None);
    assert_eq!(original.remaining_ms(&basis().monotonic_epoch, 999), None);
    assert_eq!(original.remaining_ms(&"ff".repeat(16), 1050), None);
    let retry = changed(&r, "timeout_ms", json!(300000));
    assert_eq!(
        store
            .attach_admit(peer(), &retry, &basis(), 9999, 0)
            .unwrap(),
        queued,
        "exact retry needs no extra quota"
    );
    assert_eq!(store.attach_admission(7, &retry).unwrap(), original);
    for i in 0..5 {
        let mut b = basis();
        match i {
            0 => b.actor = format!("coglet:{}", "66".repeat(32)),
            1 => b.grant_generation += 1,
            2 => b.delegation_generation += 1,
            3 => b.policy_sha256 = "77".repeat(32),
            _ => b.monotonic_epoch = "88".repeat(16),
        }
        assert!(
            store
                .attach_admit(peer(), &r, &b, 1000, 4 * RESULT_BOUND)
                .is_err()
        );
    }
    let wrong = req(&"a3".repeat(16), false);
    assert!(store.attach_retrieve(7, &wrong).is_err());
    assert!(store.attach_commit(7, &wrong, json!({})).is_err());
    assert!(
        store
            .attach_admit(peer(), &wrong, &basis(), 1000, 4 * RESULT_BOUND)
            .is_err()
    );
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.attach_admission(7, &retry).unwrap(), original);
    let failed = store.attach_fail(7, &r, unavailable()).unwrap();
    assert_eq!(failed["error"], unavailable());
    assert_eq!(
        store
            .attach_admit(peer(), &retry, &basis(), 9999, 0)
            .unwrap(),
        failed
    );
    assert_eq!(count(&db, "operator_operations"), 1);
    // Legacy partial records are not silently given fresh deadlines or scope.
    let legacy = req(&"a4".repeat(16), true);
    store.operator_admit(peer(), &legacy).unwrap();
    assert!(
        store
            .attach_admit(peer(), &legacy, &basis(), 1000, 4 * RESULT_BOUND)
            .is_err()
    );
    assert_eq!(count(&db, "operator_observations"), 1);
}

#[test]
fn operator_attach_worst_case_json_read_and_request_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("store.sqlite")).unwrap();
    let r = req(&"a5".repeat(16), false);
    admit(&mut store, &r);
    let mut result = json!({"step":0,"snapshot_hash":"00".repeat(32),"text":"\u{0000}".repeat(65536),"next_offset":65536,"eof":true});
    let serialized = serde_json::to_vec(&result).unwrap().len() as u64;
    assert!(
        serialized > 2 * 65536 + 1024,
        "regression must exceed predecessor reservation"
    );
    assert!(serialized <= RESULT_BOUND);
    store.attach_commit(7, &r, result.clone()).unwrap();
    assert_eq!(store.attach_retrieve(7, &r).unwrap()["result"], result);
    assert_eq!(store.attach_reserved_bytes().unwrap(), serialized);
    let mut small = req(&"a6".repeat(16), false).value().clone();
    small["params"]["read"]["limit"] = json!(1);
    let small = Request::parse(&serde_json::to_vec(&small).unwrap()).unwrap();
    admit(&mut store, &small);
    result["text"] = json!("ab");
    result["next_offset"] = json!(2);
    assert!(
        store.attach_commit(7, &small, result).is_err(),
        "downstream cannot exceed requested limit"
    );
}

#[test]
fn operator_attach_purge_shares_authority_transaction_and_rolls_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.sqlite");
    let mut store = Store::open(&path).unwrap();
    let mut db = rusqlite::Connection::open(&path).unwrap();
    let r = req(&"a7".repeat(16), true);
    admit(&mut store, &r);
    let applied = store.attach_commit(7, &r, tail_result()).unwrap();
    db.execute_batch(
        "CREATE TABLE test_authority(generation INTEGER); INSERT INTO test_authority VALUES(1);",
    )
    .unwrap();
    {
        let tx = db.transaction().unwrap();
        tx.execute("UPDATE test_authority SET generation=2", [])
            .unwrap();
        attach_purge_in(&tx, 7, &"11".repeat(32), None).unwrap(); /* simulate precommit death: rollback */
    }
    assert_eq!(store.attach_retrieve(7, &r).unwrap(), applied);
    assert_eq!(
        db.query_row("SELECT generation FROM test_authority", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    {
        let tx = db.transaction().unwrap();
        tx.execute("UPDATE test_authority SET generation=2", [])
            .unwrap();
        attach_purge_in(&tx, 7, &"11".repeat(32), None).unwrap();
        tx.commit().unwrap();
    }
    assert!(store.attach_retrieve(7, &r).is_err());
    assert_eq!(store.attach_reserved_bytes().unwrap(), 0);
    assert_eq!(
        store.operator_admit(peer(), &r).unwrap()["receipt"],
        applied["receipt"]
    );
    assert_eq!(count(&db, "operator_observations"), 1);
}
