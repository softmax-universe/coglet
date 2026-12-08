use super::*;
#[test]
fn missing_legacy_correlations_are_not_backfilled_and_new_metadata_is_immutable() {
    let mut db = Connection::open_in_memory().unwrap();
    initialize(&db).unwrap();
    let tx = db.transaction().unwrap();
    let old = "1".repeat(32);
    let fresh = "2".repeat(32);
    let corr = "3".repeat(32);
    retain_executor(&tx, &old, None, false).unwrap();
    assert_eq!(retained(&tx, WorkRole::Executor, &old).unwrap(), None);
    retain_executor(&tx, &old, Some(&corr), true).unwrap();
    assert_eq!(retained(&tx, WorkRole::Executor, &old).unwrap(), None);
    retain_executor(&tx, &fresh, Some(&corr), false).unwrap();
    retain_executor(&tx, &fresh, Some(&corr), true).unwrap();
    assert!(retain_executor(&tx, &fresh, Some(&"4".repeat(32)), true).is_err());
    assert!(retain_executor(&tx, &fresh, None, true).is_err());
    assert!(
        tx.execute(
            "UPDATE work_request_correlations SET correlation=?1",
            [&old]
        )
        .is_err()
    );
    assert!(
        tx.execute("DELETE FROM work_request_correlations", [])
            .is_err()
    );
    assert!(
        tx.execute(
            "INSERT OR REPLACE INTO work_request_correlations VALUES('executor',?1,?2)",
            params![fresh, old]
        )
        .is_err()
    );
    assert_eq!(
        retained(&tx, WorkRole::Executor, &fresh)
            .unwrap()
            .as_deref(),
        Some(corr.as_str())
    );
    tx.commit().unwrap();
}
#[test]
fn accepted_message_state_requires_full_role_request_and_kind_owner() {
    let mut db = Connection::open_in_memory().unwrap();
    super::super::initialize(&db).unwrap();
    let tx = db.transaction().unwrap();
    let corr = "1".repeat(32);
    let id = "2".repeat(32);
    tx.execute(
        "INSERT INTO work_router_msgs VALUES(?1,'origin',?2,'request','accepted',1)",
        params![corr, id],
    )
    .unwrap();
    assert_eq!(
        msg_state(&tx, &corr, WorkRole::Origin, &id, MsgKind::Request)
            .unwrap()
            .as_deref(),
        Some("accepted")
    );
    for (role, request, kind) in [
        (WorkRole::Origin, id.clone(), MsgKind::Cancel),
        (WorkRole::Executor, id.clone(), MsgKind::Report),
        (WorkRole::Origin, "3".repeat(32), MsgKind::Request),
    ] {
        assert!(matches!(
            msg_state(&tx, &corr, role, &request, kind),
            Err(Error::Conflict(_))
        ));
    }
}
