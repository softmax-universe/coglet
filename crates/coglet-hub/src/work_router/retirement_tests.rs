//! SQL validator controls only. These fixtures do NOT mint native proof or
//! qualify the cross-crate retirement API, current authority or service restart.
use super::*;

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE work_router_items(role TEXT,request TEXT,state TEXT,body TEXT,attempted INTEGER,deadline TEXT);
        CREATE TABLE work_router_msgs(role TEXT,request TEXT,kind TEXT);
        INSERT INTO work_router_items VALUES('executor','original','assigned','retained-body',1,'378159776747');
        INSERT INTO work_router_items VALUES('executor','unrelated','claimed','other-body',0,'500000000000');").unwrap();
    initialize(&db).unwrap();
    db
}

#[test]
fn work_retirement_sql_relation_is_immutable_and_does_not_settle_original() {
    let db = fixture();
    // Synthetic SQL row exercises validators, not the supported operator path.
    db.execute("INSERT INTO work_router_retirements VALUES('executor','original','binding','operator','reason')", []).unwrap();
    assert!(contains(&db, WorkRole::Executor, "original").unwrap());
    assert!(!contains(&db, WorkRole::Origin, "original").unwrap());
    assert!(!contains(&db, WorkRole::Executor, "unrelated").unwrap());
    let original: (String, String, i64, String) = db
        .query_row(
            "SELECT state,body,attempted,deadline FROM work_router_items WHERE request='original'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        original,
        (
            "assigned".into(),
            "retained-body".into(),
            1,
            "378159776747".into()
        )
    );
    for sql in [
        "UPDATE work_router_retirements SET binding='foreign'",
        "DELETE FROM work_router_retirements",
        "INSERT INTO work_router_retirements VALUES('executor','original','binding','operator','reason')",
        "INSERT INTO work_router_retirements VALUES('origin','other','binding','operator','reason')",
        "UPDATE work_router_items SET state='terminal' WHERE request='original'",
        "UPDATE work_router_items SET deadline='999999999999' WHERE request='original'",
        "INSERT INTO work_router_msgs VALUES('executor','original','report')",
    ] {
        assert!(db.execute(sql, []).is_err(), "{sql}");
    }
    // No target-wide stop or global Store writer failure.
    db.execute(
        "UPDATE work_router_items SET state='assigned' WHERE request='unrelated'",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO work_router_msgs VALUES('executor','unrelated','report')",
        [],
    )
    .unwrap();
}

#[test]
fn work_retirement_sql_commit_failure_retains_original_and_no_disposition() {
    let mut db = fixture();
    {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        tx.execute("INSERT INTO work_router_retirements VALUES('executor','original','binding','operator','reason')", []).unwrap();
        assert!(contains(&tx, WorkRole::Executor, "original").unwrap());
        // Drop rolls back the writer, analogous to audit/commit refusal. This
        // test makes no claim about native WAL ordering; native tests cover that.
    }
    assert!(!contains(&db, WorkRole::Executor, "original").unwrap());
    assert_eq!(
        db.query_row(
            "SELECT state FROM work_router_items WHERE request='original'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "assigned"
    );
}
