//! Sole-Store executor claim tests; compiled guest gates live in runner tests.
use super::*;
use coglet_hub::memory_boundary::{
    AccessGrant, ActorSession, ActorWrite, Intent, Purpose, Record, RuntimePin, SourceBinding,
};
use sha2::{Digest, Sha256};

#[path = "work_memory_executor_qualification.rs"]
mod qualification;

#[tokio::test]
async fn memory_attempt_is_unique_consumed_once_and_never_adopts_pending() {
    for mode in 0..3 {
        memory_attempt_case(mode).await;
    }
}

#[tokio::test]
async fn memory_attempt_final_sample_rechecks_private_authority() {
    for mode in 3..7 {
        memory_attempt_case(mode).await;
    }
}

#[tokio::test]
async fn memory_attempt_suppressed_consume_begin_complete_and_exact_write_revoke() {
    for mode in 7..13 {
        memory_attempt_case(mode).await;
    }
}

#[tokio::test]
async fn legacy_work_admission_refuses_child_owned_target_before_any_durable_effect() {
    // This is a direct public Store admission control, not compiled guest proof.
    memory_attempt_case(13).await;
}

async fn memory_attempt_case(mode: u8) {
    let env = Env::new().await;
    let req = to_claimed(&env, "d1").await;
    let id = req["request"].as_str().unwrap();
    let w = &env.b.witness;
    let source = SourceBinding {
        source: "executor-source".into(),
        target: w.target.clone(),
        owner: "owner".into(),
        scope: "private".into(),
        generation: 1,
    };
    env.b().memory_bind_source(&source).unwrap();
    env.b()
        .memory_provision_grant(
            &AccessGrant {
                source: source.clone(),
                actor: w.scope.actor.clone(),
                purpose: Purpose::Query,
                generation: 1,
                expires_unix_s: if mode == 3 { 1100 } else { 1000 },
            },
            Some(100),
        )
        .unwrap();
    env.b()
        .memory_provision_grant(
            &AccessGrant {
                source: source.clone(),
                actor: w.scope.actor.clone(),
                purpose: Purpose::Write,
                generation: 1,
                expires_unix_s: if mode == 4 { 1100 } else { 1000 },
            },
            Some(100),
        )
        .unwrap();
    let writes = vec![ActorWrite {
        id: "ab".repeat(16),
        record: Record {
            id: "local".into(),
            revision: 1,
            source: source.clone(),
            text_digest: "ff".repeat(32),
        },
        expected_revision: None,
        grant_generation: 1,
    }];
    let bytes = b"{}";
    let intent = Intent {
        id: id.into(),
        command_digest: hex::encode(Sha256::digest(bytes)),
        corpus_revision: "aa".repeat(32),
        deadline_unix_s: if mode == 3 || mode == 4 { 1100 } else { 900 },
        purpose: Purpose::Query,
    };
    let session = ActorSession {
        epoch: 0,
        parent: None,
        guest: "bb".repeat(32),
        runtime: RuntimePin {
            configuration: "cc".repeat(32),
            snapshot: "dd".repeat(32),
            trace: "ee".repeat(32),
        },
    };
    let admit = |store: &mut Store| {
        store.work_memory_admit(
            w,
            id,
            &req,
            &intent,
            &session,
            bytes,
            &writes,
            &[],
            std::slice::from_ref(&source),
            true,
            || NOW,
        )
    };
    if mode == 13 {
        // An inert synthetic ownership row isolates the permanent TARGET fence:
        // it grants no actor/runtime authority and does not claim child execution.
        // The same exact request/witness/session/writes without that row is
        // positively admitted by mode 0 above.
        let db = rusqlite::Connection::open(&env.b.path).unwrap();
        db.execute(
            "INSERT INTO work_memory_children_v1 VALUES(?1,?2,?3,'{}')",
            rusqlite::params!["cd".repeat(16), w.target, "ef".repeat(16)],
        )
        .unwrap();
        assert!(
            admit(&mut env.b()).is_err(),
            "legacy Work must refuse a child-owned target even with fresh independent authority"
        );
        for table in [
            "work_memory_attempts_v1",
            "scoped_memory_actor_sessions_v1",
            "scoped_memory_writes",
            "scoped_memory_records",
            "scoped_memory_dependencies",
            "scoped_memory_runtime",
        ] {
            assert_eq!(
                db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0,
                "{table}"
            );
        }
        assert_eq!(
            env.b()
                .work_router_state(WorkRole::Executor, id)
                .unwrap()
                .as_deref(),
            Some("claimed")
        );
        env.close().await;
        return;
    }
    let (attempt, receipts) = admit(&mut env.b()).unwrap();
    assert_eq!(receipts.len(), 1);
    let mut independent = Store::open(&env.b.path).unwrap();
    assert!(
        admit(&mut independent).is_err(),
        "identical retry cannot mint custody"
    );
    assert!(
        independent
            .work_memory_completed(w, id, &req, true, || NOW)
            .is_err(),
        "pending cannot recover"
    );
    let fault_db = rusqlite::Connection::open(&env.b.path).unwrap();
    if mode == 7 {
        fault_db.execute_batch("CREATE TRIGGER suppress_consume BEFORE INSERT ON work_memory_consumed_v1 BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        assert!(
            env.b()
                .work_memory_consume(attempt, w, &req, true, || NOW)
                .is_err()
        );
        assert_eq!(
            fault_db
                .query_row("SELECT COUNT(*) FROM work_memory_consumed_v1", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            fault_db
                .query_row("SELECT MAX(sequence) FROM scoped_memory_runtime", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert!(
            admit(&mut independent).is_err(),
            "lost live capability cannot be reacquired"
        );
        env.close().await;
        return;
    }
    let execution = env
        .b()
        .work_memory_consume(attempt, w, &req, true, || NOW)
        .unwrap();
    assert!(
        admit(&mut independent).is_err(),
        "consumption cannot reopen admission"
    );
    env.b()
        .memory_runtime_installed(w, &intent, &session.runtime, Some(100))
        .unwrap();
    match mode {
        8 | 9 => fault_db.execute_batch(&format!("CREATE TRIGGER suppress_step BEFORE INSERT ON scoped_memory_runtime WHEN NEW.sequence={} BEGIN SELECT RAISE(IGNORE); END;",if mode==8 {2}else{3})).unwrap(),
        10 | 11 => fault_db.execute_batch(&format!("CREATE TRIGGER suppress_audit BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='memory.runtime.custody' AND json_extract(NEW.record,'$.boundary')={} BEGIN SELECT RAISE(IGNORE); END;",if mode==10 {2}else{3})).unwrap(),
        12 => env.b().memory_revoke_grant(&AccessGrant { source:source.clone(),actor:w.scope.actor.clone(),purpose:Purpose::Write,generation:1,expires_unix_s:1000 },2,Some(100)).unwrap(),
        _ => (),
    }
    let called = std::cell::Cell::new(0);
    let samples = std::cell::Cell::new(0);
    {
        let result: Result<(RuntimePin, ()), Error> = independent.work_memory_run(
            execution,
            w,
            id,
            &req,
            &intent,
            &session,
            if mode == 1 { &[] } else { &writes },
            if mode == 2 {
                &[]
            } else {
                std::slice::from_ref(&source)
            },
            true,
            || {
                samples.set(samples.get() + 1);
                WorkClock {
                    unix_s: Some(if samples.get() == 6 && (3..6).contains(&mode) {
                        if mode == 5 { 900 } else { 1000 }
                    } else {
                        100
                    }),
                    logical_us: Some(100),
                }
            },
            || {
                called.set(called.get() + 1);
                if mode >= 3 {
                    Ok((session.runtime.clone(), ()))
                } else {
                    Err(Error::Denied)
                }
            },
        );
        if mode == 6 {
            assert!(result.is_ok());
        } else {
            assert!(
                result.is_err(),
                "mode {mode}: expired final private sample must refuse result"
            );
        }
    }
    assert_eq!(
        called.get(),
        if matches!(mode, 0 | 3..=6 | 9 | 11) {
            1
        } else {
            0
        },
        "exact retained write/dependency sets and live capability gate callback"
    );
    assert!(
        admit(&mut independent).is_err(),
        "uncertain attempt never reacquires custody"
    );
    assert!(
        independent
            .work_memory_completed(w, id, &req, true, || NOW)
            .is_err()
    );
    assert!(
        independent
            .work_memory_refuse_legacy(&w.target, id)
            .is_err()
    );
    let db = rusqlite::Connection::open(&env.b.path).unwrap();
    assert_eq!(
        db.query_row("SELECT MAX(sequence) FROM scoped_memory_runtime", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        if mode == 6 {
            3
        } else if matches!(mode, 0 | 3..=5 | 9 | 11) {
            2
        } else {
            1
        }
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM work_memory_consumed_v1", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(
        db.execute(
            "INSERT OR REPLACE INTO work_memory_attempts_v1 SELECT * FROM work_memory_attempts_v1",
            []
        )
        .is_err()
    );
    assert!(
        db.execute("UPDATE work_memory_attempts_v1 SET rowid=rowid+100", [])
            .is_err()
    );
    assert!(
        db.execute("UPDATE work_memory_consumed_v1 SET rowid=rowid+100", [])
            .is_err()
    );
    env.close().await;
}

#[tokio::test]
async fn memory_attempt_suppressed_writes_roll_back_entire_assignment_and_admission() {
    for table in [
        "work_memory_attempts_v1",
        "scoped_memory_actor_sessions_v1",
        "scoped_memory_runtime",
        "audit",
        "work_router_items",
    ] {
        let env = Env::new().await;
        let req = to_claimed(&env, "d2").await;
        let id = req["request"].as_str().unwrap();
        let w = &env.b.witness;
        let source = SourceBinding {
            source: "executor-source".into(),
            target: w.target.clone(),
            owner: "owner".into(),
            scope: "private".into(),
            generation: 1,
        };
        env.b().memory_bind_source(&source).unwrap();
        env.b()
            .memory_provision_grant(
                &AccessGrant {
                    source: source.clone(),
                    actor: w.scope.actor.clone(),
                    purpose: Purpose::Query,
                    generation: 1,
                    expires_unix_s: 1000,
                },
                Some(100),
            )
            .unwrap();
        let db = rusqlite::Connection::open(&env.b.path).unwrap();
        let action = if table == "work_router_items" {
            "UPDATE"
        } else {
            "INSERT"
        };
        db.execute_batch(&format!(
            "CREATE TRIGGER suppress BEFORE {action} ON {table} BEGIN SELECT RAISE(IGNORE); END;"
        ))
        .unwrap();
        let intent = Intent {
            id: id.into(),
            command_digest: hex::encode(Sha256::digest(b"{}")),
            corpus_revision: "aa".repeat(32),
            deadline_unix_s: 900,
            purpose: Purpose::Query,
        };
        let session = ActorSession {
            epoch: 0,
            parent: None,
            guest: "bb".repeat(32),
            runtime: RuntimePin {
                configuration: "cc".repeat(32),
                snapshot: "dd".repeat(32),
                trace: "ee".repeat(32),
            },
        };
        assert!(
            env.b()
                .work_memory_admit(
                    w,
                    id,
                    &req,
                    &intent,
                    &session,
                    b"{}",
                    &[],
                    &[],
                    &[source],
                    true,
                    || NOW
                )
                .is_err(),
            "{table}"
        );
        for retained in [
            "work_memory_attempts_v1",
            "scoped_memory_actor_sessions_v1",
            "scoped_memory_runtime",
            "scoped_memory_capsule_commands_v1",
            "scoped_memory_intents",
        ] {
            assert_eq!(
                db.query_row(&format!("SELECT COUNT(*) FROM {retained}"), [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0,
                "{table}: {retained}"
            );
        }
        assert_eq!(
            env.b()
                .work_router_state(WorkRole::Executor, id)
                .unwrap()
                .as_deref(),
            Some("claimed")
        );
        env.close().await;
    }
}
