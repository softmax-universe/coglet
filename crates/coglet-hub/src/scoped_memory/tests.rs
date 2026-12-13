use super::*;

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn memory_grants_are_exact_for_source_actor_purpose_and_expiry() {
    for sql in [
        "UPDATE memory_grants SET source='other-source'",
        "UPDATE memory_grants SET actor='other-actor'",
        "UPDATE memory_grants SET purpose='provider-disclosure'",
        "UPDATE memory_grants SET expires=10",
        "UPDATE memory_grants SET source_generation=2",
    ] {
        let mut f = Fixture::new();
        f.store.db.execute(sql, []).unwrap();
        assert_eq!(
            f.install(vec![record("imported", "owner", "scope")]).err(),
            Some(DENIED),
            "{sql}"
        );
        assert_eq!(f.steps, 0);
    }
}

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn memory_current_authority_remains_necessary_in_store_transaction() {
    for loss in ["peer", "scope", "delegation", "signature", "generation"] {
        let mut f = Fixture::new();
        let mut r = f
            .install(vec![record("imported", "owner", "scope")])
            .unwrap();
        f.compute(&mut r, "01", query()).unwrap();
        let other = Store::open(f.path()).unwrap();
        let sql = match loss {
            "peer" => "DELETE FROM proto_peers",
            "scope" => "DELETE FROM proto_scopes",
            "delegation" => "UPDATE proto_delegations SET active=0",
            "signature" => "UPDATE proto_delegations SET signed='{}'",
            _ => "UPDATE proto_grants SET generation='8'",
        };
        other.db.execute(sql, []).unwrap();
        assert_eq!(f.publish(&r, "01"), Err(DENIED), "{loss}");
        f.reopen();
        assert!(f.restore().is_err(), "{loss}");
    }
}

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn memory_stale_source_generation_and_intent_results_cannot_alias() {
    let mut f = Fixture::new();
    let mut r = f
        .install(vec![record("imported", "owner", "scope")])
        .unwrap();
    f.compute(&mut r, "01", query()).unwrap();
    let count = f.steps;
    f.compute(&mut r, "01", query()).unwrap();
    assert_eq!(f.steps, count, "identical retry must not execute");
    f.compute(&mut r, "02", query()).unwrap();
    assert_eq!(
        f.publish(&r, "01"),
        Err(DENIED),
        "latest candidates cannot impersonate old result"
    );
    assert!(f.publish(&r, "02").is_ok());
    f.store
        .db
        .execute(
            "UPDATE memory_grants SET source_generation=2,generation=2",
            [],
        )
        .unwrap();
    assert_eq!(f.publish(&r, "02"), Err(DENIED));
    assert!(f.compute(&mut r, "03", query()).is_err());
}

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn memory_local_write_classification_is_bound_before_guest_execution() {
    let mut f = Fixture::new();
    let mut r = f
        .install(vec![record("imported", "owner", "scope")])
        .unwrap();
    let mut command = f.local_write("local", "synthetic");
    command["command"]["record"]["provenance"]["owner_principal"] = json!("other");
    assert!(f.compute(&mut r, "01", command).is_err());
    assert_eq!(f.steps, 0);
    assert!(f.check_binding(&r.binding()).is_ok());
}

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn memory_query_and_local_write_compile_replay_and_publish() {
    let mut f = Fixture::new();
    let mut runner = f
        .install(vec![record("imported", "owner", "scope")])
        .unwrap();
    let write = f.local_write("local", "synthetic blue moon");
    f.compute(&mut runner, "01", write).unwrap();
    let receipt = f.publish(&runner, "01").unwrap();
    assert_eq!(receipt, Vec::<String>::new());
    drop(runner);
    f.reopen();
    let mut runner = f.restore().unwrap();
    f.compute(&mut runner, "02", query()).unwrap();
    assert_eq!(
        f.publish(&runner, "02").unwrap(),
        ["synthetic blue moon", "synthetic blue moon"]
    );
    runner.replay();
}

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn memory_query_refuses_foreign_owner() {
    let mut f = Fixture::new();
    let error = f
        .install(vec![record("foreign", "other", "scope")])
        .err()
        .unwrap();
    assert_eq!(error, "permission_denied");
    assert_eq!(f.steps, 0);
}

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn memory_query_refuses_missing_scope() {
    let mut f = Fixture::new();
    assert_eq!(
        f.install(vec![record("foreign", "owner", "other")])
            .err()
            .unwrap(),
        "permission_denied"
    );
    assert_eq!(f.steps, 0);
}

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn memory_query_rejects_stale_generation_and_derived_export() {
    let mut f = Fixture::new();
    let mut r = f
        .install(vec![record("imported", "owner", "scope")])
        .unwrap();
    f.compute(&mut r, "01", query()).unwrap();
    for path in [
        "provider", "network", "manage", "debug", "status", "receipt", "step", "trace", "archive",
        "shadow",
    ] {
        assert_eq!(f.export(path), Err("permission_denied"));
    }
    f.grant(2, 0);
    assert_eq!(f.publish(&r, "01"), Err("permission_denied"));
    assert!(f.compute(&mut r, "02", query()).is_err());
    assert!(f.try_grant(1, 100).is_err(), "generation cannot resurrect");
}

#[tokio::test]
#[ignore = "requires compiled guest; use the qualification runner"]
async fn memory_query_rechecks_after_wait_and_restart() {
    let mut f = Fixture::new();
    let mut r = f
        .install(vec![record("imported", "owner", "scope")])
        .unwrap();
    f.compute(&mut r, "01", query()).unwrap();
    {
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let publication = async {
            wait.await.unwrap();
            f.publish(&r, "01")
        };
        tokio::pin!(publication);
        assert!(
            std::future::poll_fn(|cx| std::task::Poll::Ready(publication.as_mut().poll(cx)))
                .await
                .is_pending()
        );
        // New Store/SQLite owner, not the runner's mutex or connection.
        let mut other = Store::open(f.path()).unwrap();
        Fixture::grant_in(&mut other, 2, 0).unwrap();
        release.send(()).unwrap();
        assert_eq!(publication.await, Err("permission_denied"));
    }
    f.reopen();
    assert_eq!(f.publish(&r, "01"), Err("permission_denied"));
    assert!(f.restore().is_err());
}

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn memory_query_refuses_consistent_rollback_and_missing_custody() {
    let mut f = Fixture::new();
    let mut r = f
        .install(vec![record("imported", "owner", "scope")])
        .unwrap();
    let initial = r.binding();
    let initial_bytes = r.encode();
    f.compute(&mut r, "01", query()).unwrap();
    let previous = r.binding();
    let previous_bytes = r.encode();
    f.compute(&mut r, "02", query()).unwrap();
    f.reopen();
    assert!(
        f.check_binding(&initial).is_err(),
        "both-file loss / initial snapshot"
    );
    assert!(
        f.check_binding(&previous).is_err(),
        "consistent old pair + trace"
    );
    assert!(f.check_binding(&r.binding()).is_ok());
    for snapshot in [initial_bytes, previous_bytes] {
        let mut rollback = Runner::decode(&snapshot).unwrap();
        assert!(
            f.compute(&mut rollback, "03", query()).is_err(),
            "actual rolled-back runtime cannot execute"
        );
    }
    let restored = f.restore().unwrap();
    assert_eq!(restored.binding(), r.binding());
    restored.replay();
    f.store
        .db
        .execute("UPDATE memory_custody SET pending=1", [])
        .unwrap();
    assert!(
        f.restore().is_err(),
        "interrupted install/step denies restart"
    );
    assert!(f.publish(&r, "02").is_err());
    f.store
        .db
        .execute("DELETE FROM memory_custody", [])
        .unwrap();
    assert!(f.publish(&r, "02").is_err());
}

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn memory_revoked_union_blocks_local_summary_after_reopen() {
    let mut f = Fixture::new();
    // Both sources initially authorized: install really reads both before revoke.
    f.second_grant();
    let mut r = f
        .install(vec![
            record("authorized", "owner", "scope"),
            record("foreign", "other", "scope"),
        ])
        .unwrap();
    f.compute(
        &mut r,
        "01",
        f.local_write("summary", "synthetic blue moon"),
    )
    .unwrap();
    f.store
        .db
        .execute(
            "UPDATE memory_grants SET expires=0,generation=2 WHERE owner='other'",
            [],
        )
        .unwrap();
    // The committed local summary retains the entire originally readable union.
    // This is NOT the original malicious-guest candidate-forgery qualification.
    assert_eq!(f.publish(&r, "01"), Err("permission_denied"));
    f.reopen();
    assert_eq!(f.publish(&r, "01"), Err("permission_denied"));
}

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn memory_intent_conflict_expiry_and_clock_rollback_fail_closed() {
    let mut f = Fixture::new();
    let mut r = f
        .install(vec![record("imported", "owner", "scope")])
        .unwrap();
    f.compute(&mut r, "01", query()).unwrap();
    assert!(
        f.compute(&mut r, "01", f.local_write("local", "changed"))
            .is_err()
    );
    f.now = 90; // Original intent deadline; grants do not expire until 100.
    assert!(f.publish(&r, "01").is_err());
    f.now = 9;
    assert!(f.publish(&r, "01").is_err(), "trusted clock rollback");
    f.reopen();
    assert!(f.compute(&mut r, "02", query()).is_err());
}

#[test]
#[ignore = "requires compiled guest; use the qualification runner"]
fn memory_source_binding_and_record_custody_are_immutable() {
    let mut f = Fixture::new();
    let _r = f
        .install(vec![record("imported", "owner", "scope")])
        .unwrap();
    for sql in [
        "UPDATE memory_sources SET owner='other'",
        "DELETE FROM memory_sources",
        "INSERT OR REPLACE INTO memory_sources SELECT * FROM memory_sources",
        "UPDATE memory_records SET text='changed'",
        "DELETE FROM memory_dependencies",
        "INSERT OR REPLACE INTO memory_dependencies SELECT * FROM memory_dependencies",
    ] {
        assert!(f.store.db.execute(sql, []).is_err(), "{sql}");
    }
}
