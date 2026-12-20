//! SQL validator controls only. These fixtures do NOT mint native proof or
//! qualify the cross-crate retirement API, current authority or service restart.
use super::*;

#[test]
fn work_retirement_exact_original_locator_compatibility_is_closed() {
    // Public synthetic original binding; no key, invitation or private payload.
    let original: Value =
        serde_json::from_str(include_str!("retirement_original_fixture.json")).unwrap();
    let body: Value = serde_json::from_str(original["item"]["body"].as_str().unwrap()).unwrap();
    let link: WorkLink = serde_json::from_value(original["link"].clone()).unwrap();
    let locator = original["item"]["link"].as_str().unwrap();
    assert_ne!(link.id().unwrap(), locator);
    assert!(original_locator_matches(locator, &body, &link).unwrap());
    // The ordinary derived-ID path is unchanged, including for unrelated rows.
    assert!(original_locator_matches(&link.id().unwrap(), &body, &link).unwrap());
    assert!(!original_locator_matches(&"0".repeat(64), &body, &link).unwrap());
    for field in [
        "request", "call", "turn", "epoch", "deadline", "text", "owner", "executor", "kind",
    ] {
        let mut changed = body.clone();
        changed[field] = if changed[field].is_number() {
            json!(17)
        } else {
            json!("other")
        };
        assert!(
            !original_locator_matches(locator, &changed, &link).unwrap(),
            "{field}"
        );
    }
    let mut changed = link.clone();
    changed.recv_actor = "0".repeat(64);
    assert!(!original_locator_matches(locator, &body, &changed).unwrap());
    assert!(original_locator_matches(&changed.id().unwrap(), &body, &changed).unwrap());
    for sending in [true, false] {
        changed = link.clone();
        if sending {
            changed.send_ticket = Some("other".into());
        } else {
            changed.recv_ticket = Some("other".into());
        }
        assert!(!original_locator_matches(locator, &body, &changed).unwrap());
    }
    changed = link.clone();
    changed.send_actor = "0".repeat(64);
    assert!(!original_locator_matches(locator, &body, &changed).unwrap());
    changed = link.clone();
    changed.witness.generation += 1;
    assert!(!original_locator_matches(locator, &body, &changed).unwrap());
    changed = link.clone();
    changed.clock_offset += 1;
    assert!(!original_locator_matches(locator, &body, &changed).unwrap());
}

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
