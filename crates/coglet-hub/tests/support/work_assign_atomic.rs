//! Local nonprivate assignment admission; not a transport or execution receipt.
use super::*;
use coglet_hub::work_router::{AdapterEpoch, AdapterNow};
use rusqlite::{Connection, ErrorCode};

#[tokio::test]
async fn assignment_writer_serializes_independent_revoke_and_rechecks_on_retry() {
    let env = Env::new().await;
    let req = to_claimed(&env, "81").await;
    let id = req["request"].as_str().unwrap();
    let writer = Connection::open(&env.b.path).unwrap();
    coglet_hub::sqlite::busy_timeout(&writer, Duration::ZERO).unwrap();
    let mut samples = 0;
    let value = env
        .b()
        .work_router_assign_for_sampled(&env.b.witness, id, true, || {
            samples += 1;
            // Both time samples must be inside the SAME immediate writer.
            let err = writer
                .execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])
                .unwrap_err();
            assert_eq!(err.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
            NOW
        })
        .unwrap();
    assert_eq!(samples, 2);
    assert_eq!(value, req);
    // Once assignment commits the independent revoke really succeeds; an
    // identical original-ID retry cannot borrow the old disclosure decision.
    assert_eq!(
        writer
            .execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])
            .unwrap(),
        1
    );
    let before = env.b().audit().unwrap();
    assert!(
        env.b()
            .work_router_assign_for(&env.b.witness, id, true, &NOW)
            .is_err()
    );
    assert_eq!(env.b().audit().unwrap(), before);
    env.close().await;
}

#[tokio::test]
async fn assignment_resamples_deadline_grant_missing_and_rollback_before_commit() {
    let env = Env::new().await;
    for (tag, later) in [
        (
            "82",
            WorkClock {
                logical_us: Some(1_000_000),
                ..NOW
            },
        ),
        (
            "83",
            WorkClock {
                unix_s: Some(u64::MAX),
                ..NOW
            },
        ),
        (
            "84",
            WorkClock {
                logical_us: None,
                ..NOW
            },
        ),
        (
            "85",
            WorkClock {
                unix_s: None,
                ..NOW
            },
        ),
        (
            "86",
            WorkClock {
                logical_us: Some(99),
                ..NOW
            },
        ),
        (
            "87",
            WorkClock {
                unix_s: Some(99),
                ..NOW
            },
        ),
    ] {
        let req = to_claimed(&env, tag).await;
        let id = req["request"].as_str().unwrap();
        let before = env.b().audit().unwrap();
        let mut samples = 0;
        assert!(
            env.b()
                .work_router_assign_for_sampled(&env.b.witness, id, true, || {
                    samples += 1;
                    if samples == 1 { NOW } else { later }
                })
                .is_err()
        );
        assert_eq!(samples, 2);
        let db = Connection::open(&env.b.path).unwrap();
        let retained: (String, i64) = db.query_row(
            "SELECT state,attempted FROM work_router_items WHERE role='executor' AND request=?1",
            [id], |r| Ok((r.get(0)?, r.get(1)?)),
        ).unwrap();
        assert_eq!(retained, ("claimed".into(), 0));
        assert_eq!(env.b().audit().unwrap(), before);
        // Failed final checks did not consume assignment or advance the durable
        // clock high-water. Same bytes with valid current time still succeed.
        assert_eq!(
            env.b()
                .work_router_assign_for(&env.b.witness, id, true, &NOW)
                .unwrap(),
            req
        );
    }
    env.close().await;
}

#[tokio::test]
async fn installed_assignment_resamples_adapter_expiry_and_rolls_back() {
    let env = Env::new().await;
    let req = to_claimed(&env, "88").await;
    let id = req["request"].as_str().unwrap();
    let pin = AdapterEpoch {
        surface: "surface:abababababababababababababababababababababababababababababababab".into(),
        role: WorkRole::Executor,
        coglet: env.exec.clone(),
        grant_epoch: 1,
        expires_us: 200,
        witness: WitnessPin::of(&env.b.witness),
    };
    env.b().work_adapter_pin_epoch(&pin).unwrap();
    let before = env.b().audit().unwrap();
    for later in [Some(200), Some(99), None] {
        let mut samples = 0;
        assert!(
            env.b()
                .work_adapter_assign_for_sampled(&pin, &env.b.witness, id, true, || {
                    samples += 1;
                    AdapterNow {
                        adapter_us: if samples == 1 { Some(100) } else { later },
                        work: NOW,
                    }
                })
                .is_err()
        );
        assert_eq!(samples, 2);
        assert_eq!(
            env.b()
                .work_router_state(WorkRole::Executor, id)
                .unwrap()
                .as_deref(),
            Some("claimed")
        );
        assert_eq!(env.b().audit().unwrap(), before);
    }
    assert_eq!(
        env.b()
            .work_adapter_assign_for_sampled(&pin, &env.b.witness, id, true, || AdapterNow {
                adapter_us: Some(100),
                work: NOW
            })
            .unwrap(),
        req
    );
    env.close().await;
}

#[tokio::test]
async fn assignment_missing_initial_time_never_reaches_second_sample() {
    let env = Env::new().await;
    for (tag, first) in [
        (
            "8b",
            WorkClock {
                unix_s: None,
                ..NOW
            },
        ),
        (
            "8c",
            WorkClock {
                logical_us: None,
                ..NOW
            },
        ),
    ] {
        let req = to_claimed(&env, tag).await;
        let id = req["request"].as_str().unwrap();
        let before = env.b().audit().unwrap();
        let mut samples = 0;
        assert!(
            env.b()
                .work_router_assign_for_sampled(&env.b.witness, id, true, || {
                    samples += 1;
                    if samples == 1 { first } else { NOW }
                })
                .is_err()
        );
        assert_eq!(samples, 1);
        assert_eq!(
            env.b()
                .work_router_state(WorkRole::Executor, id)
                .unwrap()
                .as_deref(),
            Some("claimed")
        );
        assert_eq!(env.b().audit().unwrap(), before);
        assert_eq!(
            env.b()
                .work_router_assign_for(&env.b.witness, id, true, &NOW)
                .unwrap(),
            req
        );
    }
    env.close().await;
}

#[tokio::test]
async fn assignment_suppressed_update_or_audit_never_returns_unaudited_success() {
    let env = Env::new().await;
    for (tag, ddl) in [
        (
            "89",
            "CREATE TRIGGER suppress_assign BEFORE UPDATE ON work_router_items BEGIN SELECT RAISE(IGNORE); END",
        ),
        (
            "8a",
            "CREATE TRIGGER suppress_assign BEFORE INSERT ON audit BEGIN SELECT RAISE(IGNORE); END",
        ),
    ] {
        let req = to_claimed(&env, tag).await;
        let id = req["request"].as_str().unwrap();
        let db = Connection::open(&env.b.path).unwrap();
        db.execute_batch(ddl).unwrap();
        let before = env.b().audit().unwrap();
        assert!(
            env.b()
                .work_router_assign_for(&env.b.witness, id, true, &NOW)
                .is_err()
        );
        assert_eq!(
            env.b()
                .work_router_state(WorkRole::Executor, id)
                .unwrap()
                .as_deref(),
            Some("claimed")
        );
        assert_eq!(env.b().audit().unwrap(), before);
        db.execute_batch("DROP TRIGGER suppress_assign").unwrap();
        assert_eq!(
            env.b()
                .work_router_assign_for(&env.b.witness, id, true, &NOW)
                .unwrap(),
            req
        );
    }
    env.close().await;
}
