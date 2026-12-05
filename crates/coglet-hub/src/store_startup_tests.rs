use super::*;

fn schema(db: &Connection) -> Vec<(String, String)> {
    db.prepare("SELECT name,sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap()
}

#[test]
fn open_keeps_full_wal_and_idempotent_schema_and_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kernel.db");
    let store = Store::open(&path).unwrap();
    assert_eq!(
        store
            .db
            .query_row("PRAGMA synchronous", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        store
            .db
            .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    store
        .db
        .execute("INSERT INTO audit(record) VALUES(?1)", ["\"retained\""])
        .unwrap();
    let before = schema(&store.db);
    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(schema(&reopened.db), before);
    assert_eq!(reopened.audit().unwrap(), vec![json!("retained")]);
}

#[test]
fn early_and_late_schema_failure_roll_back_all_new_objects() {
    for obstruction in ["operator_sequence", "work_memory_consumed_v1"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kernel.db");
        let db = Connection::open(&path).unwrap();
        // An existing incompatible object deterministically fails either the
        // early seed INSERT or a late BEFORE trigger (views cannot have one).
        db.execute_batch(&format!("CREATE VIEW {obstruction} AS SELECT 1 AS singleton, '0' AS value; CREATE TABLE retained(value TEXT); INSERT INTO retained VALUES('original');")).unwrap();
        let before = schema(&db);
        assert!(matches!(Store::open(&path), Err(Error::Storage(_))));
        assert_eq!(
            schema(&db),
            before,
            "partial schema escaped after {obstruction}"
        );
        assert_eq!(
            db.query_row("SELECT value FROM retained", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "original"
        );
        db.execute_batch(&format!("DROP VIEW {obstruction}"))
            .unwrap();
        Store::open(&path).unwrap();
    }
}

#[cfg(not(feature = "private-ownership-foundation"))]
#[test]
fn ownership_downgrade_refuses_without_schema_mutation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kernel.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE private_policy(source TEXT)")
        .unwrap();
    let before = schema(&db);
    assert!(matches!(Store::open(path), Err(Error::UnsupportedVersion)));
    assert_eq!(schema(&db), before);
}

#[cfg(feature = "private-ownership-foundation")]
#[test]
fn private_classification_failure_rolls_back_whole_schema_and_alter() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kernel.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE events(id INTEGER PRIMARY KEY, target TEXT NOT NULL, event TEXT NOT NULL); INSERT INTO events VALUES(1,'target','{\"kind\":\"speech.transcript\",\"source\":\"source\"}'); CREATE TRIGGER fail_classification BEFORE UPDATE ON events BEGIN SELECT RAISE(ABORT,'injected classification failure'); END;").unwrap();
    let before = schema(&db);
    assert!(matches!(Store::open(&path), Err(Error::Storage(_))));
    assert_eq!(schema(&db), before);
    db.execute_batch("DROP TRIGGER fail_classification")
        .unwrap();
    Store::open(&path).unwrap();
    let epoch: String = db
        .query_row("SELECT private_epoch FROM events WHERE id=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(epoch, "0");
}
