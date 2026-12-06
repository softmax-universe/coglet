use super::*;

#[tokio::test]
async fn post_admission_readiness_storage_failure_returns_original_queued_observation() {
    let f = Fixture::new().await;
    // Disposable storage-fault fixture: permit admission/deny writes, but make
    // the later readiness SELECT fail. No publication/transport owner is forged
    // or retired. Production is never allowed to repair outstanding custody this
    // way. Removing the table is only safe here because it is empty beforehand.
    let db = f.db();
    let active: i64 = db
        .query_row("SELECT count(*) FROM proto_publications", [], |r| r.get(0))
        .unwrap();
    assert_eq!(active, 0);
    let names = {
        let mut q = db.prepare("SELECT name FROM sqlite_master WHERE type='trigger' AND tbl_name IN ('proto_peers','proto_grants','proto_scopes','proto_ended_tickets','proto_delegations')").unwrap();
        q.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    for name in names {
        db.execute_batch(&format!("DROP TRIGGER \"{name}\""))
            .unwrap();
    }
    db.execute_batch("DROP TABLE proto_publications").unwrap();
    let revoke = f.request(9, true);
    let observed = f.call(&revoke).await;
    let retained: String = db
        .query_row(
            "SELECT response FROM operator_operations WHERE id=?1",
            [revoke["operation_id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    let retained: Value = serde_json::from_str(&retained).unwrap();
    assert_eq!(retained["receipt"]["state"], "queued");
    let pending: i64 = db
        .query_row(
            "SELECT count(*) FROM proto_publication_drains WHERE completed=0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        pending, 1,
        "denial was committed with admission before readiness failed"
    );
    assert_eq!(
        observed, retained,
        "a post-admission storage failure must not report pre-admission rejection"
    );
    let repaired = Authority::open(f.dir.path().join("kernel.db")).unwrap();
    assert!(
        repaired
            .register_publication(&"aa".repeat(32), &"bb".repeat(32), |_| Ok(()))
            .is_err()
    );
    assert_eq!(f.applied(&revoke).await["receipt"]["state"], "applied");
    f.close().await;
}

#[tokio::test]
async fn denial_staging_failure_rolls_back_admission_and_its_audit() {
    let f = Fixture::new().await;
    let publication = f.register();
    let before = f.kernel.audit().await.unwrap().len();
    f.db().execute_batch("CREATE TRIGGER injected_deny BEFORE INSERT ON proto_publication_drains BEGIN SELECT RAISE(ABORT,'deny persistence'); END").unwrap();
    let revoke = f.request(6, true);
    assert!(f.call(&revoke).await["receipt"].is_null());
    assert_eq!(f.kernel.audit().await.unwrap().len(), before);
    assert!(publication.with_poll(&mut || Ok(())).is_ok());
    f.db().execute_batch("DROP TRIGGER injected_deny").unwrap();
    assert_eq!(f.call(&revoke).await["receipt"]["state"], "queued");
    assert!(publication.with_poll(&mut || Ok(())).is_err());
    drop(publication);
    assert_eq!(f.applied(&revoke).await["receipt"]["state"], "applied");
    f.close().await;
}

#[tokio::test]
async fn reopen_preserves_original_actor_intent_denial_and_timeout_independent_retry() {
    let mut f = Fixture::new().await;
    let publication = f.register();
    let revoke = f.request(7, true);
    assert_eq!(f.call(&revoke).await["receipt"]["state"], "queued");
    let mut wait_only = revoke.clone();
    wait_only["timeout_ms"] = json!(1);
    assert_eq!(f.call(&wait_only).await["receipt"]["state"], "queued");
    let mut different = revoke.clone();
    different["params"]["generation"] = json!(3);
    assert_eq!(f.call(&different).await["error"]["code"], "conflict");
    f.restart(&format!("coglet:{}", "22".repeat(32))).await;
    let refused = f.call(&revoke).await;
    assert!(
        refused["receipt"].is_null(),
        "different configured actor cannot adopt outstanding drain: {refused}"
    );
    assert!(publication.with_poll(&mut || Ok(())).is_err());
    f.restart(&format!("coglet:{}", "11".repeat(32))).await;
    assert_eq!(f.call(&revoke).await["receipt"]["state"], "queued");
    drop(publication);
    assert_eq!(f.applied(&wait_only).await["receipt"]["state"], "applied");
    f.close().await;
}

#[tokio::test]
async fn semantic_failure_completes_only_with_failed_receipt_and_never_revokes() {
    let f = Fixture::new().await;
    let publication = f.register();
    let mut invalid = f.request(8, true);
    invalid["params"]["generation"] = json!(1); // Cannot revoke current generation.
    assert_eq!(f.call(&invalid).await["receipt"]["state"], "queued");
    assert!(publication.with_poll(&mut || Ok(())).is_err());
    drop(publication);
    let failed = f.applied(&invalid).await;
    assert_eq!(failed["receipt"]["state"], "failed", "{failed}");
    f.authority
        .authorize(f.device, "hub.status", None, Some(10), 1)
        .unwrap();
    let count = f.kernel.audit().await.unwrap().len();
    assert_eq!(f.call(&invalid).await, failed);
    assert_eq!(f.kernel.audit().await.unwrap().len(), count);
    assert!(f.register().with_poll(&mut || Ok(())).is_ok());
    f.close().await;
}
