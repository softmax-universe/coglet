//! Actual encrypted Work admission plus independently delegated child metadata.
//! No compiled guest, provider or private-result execution is claimed here.
use super::*;
use coglet_hub::{
    memory_boundary::{
        AccessGrant, ActorSession, ActorWrite, Intent, Purpose, Record, RuntimePin, SourceBinding,
    },
    work_router::{MemoryChildAttempt, MemoryChildPlan},
};
use sha2::{Digest, Sha256};

struct Fixture {
    env: Env,
    child: Witness,
    source: SourceBinding,
    request: Value,
    plan: MemoryChildPlan,
}
impl Fixture {
    async fn new(kind: &str) -> Self {
        let key = SecretKey::generate();
        let target = format!("coglet:{}", key.public());
        let env = Env::with_child_targets(false, std::slice::from_ref(&target)).await;
        let parent = &env.b.witness;
        let child = Witness {
            hub: parent.hub,
            device: SecretKey::generate().public(),
            target: target.clone(),
            scope: parent.scope.clone(),
            grant: Grant {
                target: Some(target.clone()),
                ..parent.grant.clone()
            },
            delegation_generation: 4,
        };
        env.b
            .authority
            .provision_scope(child.hub, &child.scope, &child.grant)
            .unwrap();
        let statement = json!({"purpose":"delegation","coglet":target,"hub":child.hub.to_string(),"device":child.device.to_string(),"generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
        let sig = key.sign(&signing::preimage("delegation", &statement).unwrap());
        env.b.authority.accept_delegation(child.hub,child.device,&target,&json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(sig.to_bytes())}),||Some(10)).unwrap();
        let source = SourceBinding {
            source: "child-source".into(),
            target,
            owner: "owner".into(),
            scope: "private".into(),
            generation: 1,
        };
        env.b().memory_bind_source(&source).unwrap();
        for purpose in [Purpose::Query, Purpose::Write] {
            env.b()
                .memory_provision_grant(
                    &AccessGrant {
                        source: source.clone(),
                        actor: child.scope.actor.clone(),
                        purpose,
                        generation: 1,
                        expires_unix_s: 1000,
                    },
                    Some(100),
                )
                .unwrap();
        }
        let mut request = env.request("d2", 1_000_000);
        request["kind"] = json!(kind);
        let id = request["request"].as_str().unwrap();
        env.a()
            .work_router_admit_request(&env.a.witness, &request, &NOW)
            .unwrap();
        env.a_dispatch(id, MsgKind::Request).await.unwrap();
        assert_eq!(
            env.b().work_router_ingest_inbox(true).unwrap(),
            Ingested::Request(id.into())
        );
        let plan = MemoryChildPlan {
            intent: Intent {
                id: "e3".repeat(16),
                command_digest: hex::encode(Sha256::digest(b"{}")),
                corpus_revision: "aa".repeat(32),
                deadline_unix_s: 900,
                purpose: Purpose::Query,
            },
            session: ActorSession {
                epoch: 0,
                parent: None,
                guest: "bb".repeat(32),
                runtime: RuntimePin {
                    configuration: "cc".repeat(32),
                    snapshot: "dd".repeat(32),
                    trace: "ee".repeat(32),
                },
            },
            writes: if kind == "remember" {
                vec![ActorWrite {
                    id: "f4".repeat(16),
                    record: Record {
                        id: "local".into(),
                        revision: 1,
                        source: source.clone(),
                        text_digest: "ff".repeat(32),
                    },
                    expected_revision: None,
                    grant_generation: 1,
                }]
            } else {
                vec![]
            },
            imported: vec![],
            dependencies: vec![source.clone()],
        };
        Self {
            env,
            child,
            source,
            request,
            plan,
        }
    }
    fn admit(&self) -> Result<MemoryChildAttempt, Error> {
        self.env
            .b()
            .work_child_memory_admit(
                &self.env.b.witness,
                &self.child,
                &self.request,
                &self.plan,
                b"{}",
                true,
                || NOW,
            )
            .map(|v| v.0)
    }
    fn check(&self, clock: impl Fn() -> WorkClock) -> Result<(), Error> {
        self.env.b().work_child_memory_check(
            &self.env.b.witness,
            &self.child,
            &self.request,
            true,
            clock,
        )
    }
    fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(&self.env.b.path).unwrap()
    }
    fn count(&self, table: &str) -> i64 {
        self.db()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }
    fn pristine(&self) {
        for table in [
            "work_memory_children_v1",
            "scoped_memory_intents",
            "scoped_memory_actor_sessions_v1",
            "scoped_memory_writes",
        ] {
            assert_eq!(self.count(table), 0, "{table}");
        }
        assert_eq!(
            self.env
                .b()
                .work_router_state(
                    WorkRole::Executor,
                    self.request["request"].as_str().unwrap()
                )
                .unwrap()
                .as_deref(),
            Some("claimed")
        );
    }
    fn revoke(&self, purpose: Purpose) {
        self.env
            .b()
            .memory_revoke_grant(
                &AccessGrant {
                    source: self.source.clone(),
                    actor: self.child.scope.actor.clone(),
                    purpose,
                    generation: 1,
                    expires_unix_s: 1000,
                },
                2,
                Some(100),
            )
            .unwrap();
    }
}

#[tokio::test]
async fn two_targets_admit_consume_reopen_and_never_renew_attempt() {
    let f = Fixture::new("remember").await;
    assert_ne!(f.env.b.witness.target, f.child.target);
    let attempt = f.admit().unwrap();
    assert_eq!(f.count("work_memory_children_v1"), 1);
    assert_eq!(f.count("scoped_memory_writes"), 1);
    let mut other = Store::open(&f.env.b.path).unwrap();
    assert!(
        other
            .work_child_memory_admit(
                &f.env.b.witness,
                &f.child,
                &f.request,
                &f.plan,
                b"{}",
                true,
                || NOW
            )
            .is_err()
    );
    assert!(
        other
            .memory_actor_session_admit_records(
                &f.child,
                &f.plan.intent,
                &f.plan.session,
                b"{}",
                &f.plan.writes,
                &[],
                &f.plan.dependencies,
                Some(100)
            )
            .is_err()
    );
    assert!(
        other
            .work_memory_refuse_legacy(&f.child.target, &f.plan.intent.id)
            .is_err()
    );
    f.check(|| NOW).unwrap();
    let execution = other
        .work_child_memory_consume(
            attempt,
            &f.env.b.witness,
            &f.child,
            &f.request,
            true,
            || NOW,
        )
        .unwrap();
    assert_eq!(f.count("work_memory_children_consumed_v1"), 1);
    drop(execution);
    assert!(
        f.admit().is_err(),
        "lost execution cannot mint a replacement"
    );
    assert_eq!(
        f.count("scoped_memory_runtime"),
        1,
        "metadata reservation is not guest installation"
    );
    f.env.close().await;
}

#[tokio::test]
async fn child_query_write_and_dependency_authority_do_not_inherit_parent() {
    for purpose in [Purpose::Query, Purpose::Write] {
        let f = Fixture::new("remember").await;
        f.revoke(purpose);
        assert!(f.admit().is_err());
        f.pristine();
        f.env.close().await;
    }
}
#[tokio::test]
async fn revoked_child_query_or_write_blocks_consumption() {
    for purpose in [Purpose::Query, Purpose::Write] {
        let f = Fixture::new("remember").await;
        let attempt = f.admit().unwrap();
        f.revoke(purpose);
        assert!(
            f.env
                .b()
                .work_child_memory_consume(
                    attempt,
                    &f.env.b.witness,
                    &f.child,
                    &f.request,
                    true,
                    || NOW
                )
                .is_err()
        );
        assert_eq!(f.count("work_memory_children_consumed_v1"), 0);
        assert!(f.admit().is_err());
        f.env.close().await;
    }
}
#[tokio::test]
async fn wrong_actor_ticket_hub_and_parent_target_refuse_without_effect() {
    for mode in 0..4 {
        let mut f = Fixture::new("recall").await;
        match mode {
            0 => f.child.scope.actor = format!("coglet:{}", SecretKey::generate().public()),
            1 => f.child.scope.ticket = Some("12".repeat(16)),
            2 => f.child.hub = SecretKey::generate().public(),
            _ => f.child.target = f.env.b.witness.target.clone(),
        }
        assert!(f.admit().is_err(), "mode {mode}");
        f.pristine();
        f.env.close().await;
    }
}
#[tokio::test]
async fn wrong_kind_command_digest_id_and_query_write_shape_refuse() {
    for mode in 0..6 {
        let mut f = Fixture::new("recall").await;
        match mode {
            0 => f.request["text"] = json!("changed"),
            1 => f.plan.intent.command_digest = "ab".repeat(32),
            2 => f.plan.intent.id = f.request["request"].as_str().unwrap().into(),
            3 => f.plan.intent.id.push('\n'),
            4 => f.plan.intent.purpose = Purpose::Write,
            _ => f.request["kind"] = json!("remember"),
        }
        assert!(f.admit().is_err(), "mode {mode}");
        f.pristine();
        f.env.close().await;
    }
}
#[tokio::test]
async fn admission_cannot_adopt_independent_actor_command() {
    let f = Fixture::new("recall").await;
    f.env
        .b()
        .memory_actor_session_admit_records(
            &f.child,
            &f.plan.intent,
            &f.plan.session,
            b"{}",
            &[],
            &[],
            &f.plan.dependencies,
            Some(100),
        )
        .unwrap();
    assert!(f.admit().is_err());
    assert_eq!(f.count("work_memory_children_v1"), 0);
    assert_eq!(f.count("scoped_memory_actor_sessions_v1"), 1);
    f.env.close().await;
}
#[tokio::test]
async fn suppressed_child_actor_audit_or_assignment_rolls_back_whole_admission() {
    for (table, event) in [
        ("work_memory_children_v1", "INSERT"),
        ("scoped_memory_actor_sessions_v1", "INSERT"),
        ("audit", "INSERT"),
        ("work_router_items", "UPDATE"),
    ] {
        let f = Fixture::new("remember").await;
        f.db()
            .execute_batch(&format!(
                "CREATE TRIGGER suppress BEFORE {event} ON {table} BEGIN SELECT RAISE(IGNORE); END;"
            ))
            .unwrap();
        assert!(f.admit().is_err(), "{table}");
        f.pristine();
        f.db().execute_batch("DROP TRIGGER suppress").unwrap();
        f.admit().unwrap();
        f.env.close().await;
    }
}
#[tokio::test]
async fn suppressed_consumption_and_audit_cannot_publish_capability() {
    for table in ["work_memory_children_consumed_v1", "audit"] {
        let f = Fixture::new("recall").await;
        let attempt = f.admit().unwrap();
        f.db()
            .execute_batch(&format!(
                "CREATE TRIGGER suppress BEFORE INSERT ON {table} BEGIN SELECT RAISE(IGNORE); END;"
            ))
            .unwrap();
        assert!(
            f.env
                .b()
                .work_child_memory_consume(
                    attempt,
                    &f.env.b.witness,
                    &f.child,
                    &f.request,
                    true,
                    || NOW
                )
                .is_err()
        );
        assert_eq!(f.count("work_memory_children_consumed_v1"), 0);
        f.db().execute_batch("DROP TRIGGER suppress").unwrap();
        assert!(f.admit().is_err(), "failure consumed the sole live attempt");
        f.env.close().await;
    }
}
#[tokio::test]
async fn current_parent_child_and_both_clocks_fence_metadata_reads() {
    for mode in 0..8 {
        let f = Fixture::new("remember").await;
        f.admit().unwrap();
        match mode {
            0 => f
                .db()
                .execute(
                    "UPDATE work_router_items SET cancel=1 WHERE role='executor'",
                    [],
                )
                .unwrap(),
            1 => f
                .db()
                .execute(
                    "UPDATE work_router_links SET active=0 WHERE role='executor'",
                    [],
                )
                .unwrap(),
            2 => {
                f.env.b.authority.revoke_peer(f.child.hub).unwrap();
                0
            }
            _ => 0,
        };
        let calls = std::cell::Cell::new(0);
        let result = f.check(|| {
            calls.set(calls.get() + 1);
            match mode {
                3 => WorkClock {
                    unix_s: None,
                    ..NOW
                },
                4 => WorkClock {
                    logical_us: None,
                    ..NOW
                },
                5 => at(1_000_000),
                6 => WorkClock {
                    unix_s: Some(900),
                    ..NOW
                },
                7 if calls.get() > 1 => WorkClock {
                    unix_s: Some(99),
                    ..NOW
                },
                _ => NOW,
            }
        });
        assert!(result.is_err(), "mode {mode}");
        f.env.close().await;
    }
}
#[tokio::test]
async fn immutable_child_replace_update_delete_and_id_collision_refuse() {
    let f = Fixture::new("recall").await;
    f.admit().unwrap();
    let db = f.db();
    for sql in [
        "UPDATE work_memory_children_v1 SET operation='different'",
        "DELETE FROM work_memory_children_v1",
        "INSERT OR REPLACE INTO work_memory_children_v1 SELECT * FROM work_memory_children_v1",
        "INSERT INTO work_memory_children_v1 SELECT 'different',target,operation,body FROM work_memory_children_v1",
    ] {
        assert!(db.execute(sql, []).is_err(), "{sql}");
    }
    f.check(|| NOW).unwrap();
    assert_eq!(f.count("work_memory_children_v1"), 1);
    f.env.close().await;
}
#[tokio::test]
async fn child_capacity_is_reserved_before_permanent_actor_or_work_effects() {
    for rows in [false, true] {
        let f = Fixture::new("recall").await;
        let db = f.db();
        // Deliberately inert quota fixtures, NOT authenticated child bindings.
        // Exercise the actual aggregate query and admission order without
        // decoding, consuming or exporting any of these synthetic bodies.
        let n = if rows { 4096 } else { 128 };
        let body = if rows {
            "{}".to_string()
        } else {
            "x".repeat(1024 * 1024)
        };
        db.execute("WITH RECURSIVE seq(n) AS (SELECT 0 UNION ALL SELECT n+1 FROM seq WHERE n+1<?1) INSERT INTO work_memory_children_v1 SELECT 'quota-'||n,'quota-target',CAST(n AS TEXT),?2 FROM seq",rusqlite::params![n,body]).unwrap();
        assert!(matches!(f.admit(), Err(Error::Full)), "row ceiling={rows}");
        assert_eq!(f.count("work_memory_children_v1"), n);
        assert_eq!(f.count("scoped_memory_intents"), 0);
        assert_eq!(f.count("scoped_memory_actor_sessions_v1"), 0);
        assert_eq!(
            f.env
                .b()
                .work_router_state(WorkRole::Executor, f.request["request"].as_str().unwrap())
                .unwrap()
                .as_deref(),
            Some("claimed")
        );
        f.env.close().await;
    }
}

#[tokio::test]
async fn simultaneous_connections_admit_only_one_original_child_attempt() {
    let f = Fixture::new("recall").await;
    let mut first = Store::open(&f.env.b.path).unwrap();
    let mut second = Store::open(&f.env.b.path).unwrap();
    let barrier = std::sync::Barrier::new(2);
    let attempt = |store: &mut Store| {
        barrier.wait();
        store
            .work_child_memory_admit(
                &f.env.b.witness,
                &f.child,
                &f.request,
                &f.plan,
                b"{}",
                true,
                || NOW,
            )
            .is_ok()
    };
    let winners = std::thread::scope(|scope| {
        let a = scope.spawn(|| attempt(&mut first));
        let b = scope.spawn(|| attempt(&mut second));
        usize::from(a.join().unwrap()) + usize::from(b.join().unwrap())
    });
    assert_eq!(winners, 1);
    assert_eq!(f.count("work_memory_children_v1"), 1);
    assert_eq!(f.count("scoped_memory_actor_sessions_v1"), 1);
    assert_eq!(f.count("work_memory_children_consumed_v1"), 0);
    assert!(
        f.admit().is_err(),
        "lost winning capability cannot be recovered"
    );
    f.env.close().await;
}

#[tokio::test]
async fn child_delegation_and_exact_operation_grant_are_independent() {
    for revoke_delegation in [false, true] {
        let f = Fixture::new("recall").await;
        let attempt = f.admit().unwrap();
        f.check(|| NOW).unwrap();
        if revoke_delegation {
            f.env
                .b
                .authority
                .revoke_delegation(f.child.hub, &f.child.target)
                .unwrap();
        } else {
            let mut db = f.db();
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .unwrap();
            Authority::revoke_grant_in(&tx, f.child.hub, "hub.inbox", Some(&f.child.target), 6)
                .unwrap();
            tx.commit().unwrap();
        }
        // Same hub/actor and original parent are still authorized. The specific
        // independently granted child, not common enrollment, was withdrawn.
        let mut db = f.db();
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        Authority::authorize_runtime_in(
            &tx,
            f.env.b.witness.hub,
            f.env.b.witness.device,
            &f.env.b.witness.target,
            &f.env.b.witness.scope,
            &f.env.b.witness.grant,
            f.env.b.witness.delegation_generation,
            Some(100),
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(f.check(|| NOW).is_err());
        assert!(
            f.env
                .b()
                .work_child_memory_consume(
                    attempt,
                    &f.env.b.witness,
                    &f.child,
                    &f.request,
                    true,
                    || NOW
                )
                .is_err()
        );
        assert_eq!(f.count("work_memory_children_consumed_v1"), 0);
        f.env.close().await;
    }
}

#[tokio::test]
async fn oversized_child_metadata_refuses_before_admission() {
    let mut f = Fixture::new("recall").await;
    f.plan.dependencies[0].source = "x".repeat(1024 * 1024);
    assert!(matches!(f.admit(), Err(Error::Full)));
    f.pristine();
    f.env.close().await;
}

#[tokio::test]
async fn unqualified_child_cannot_bypass_success_but_unknown_failure_is_honest() {
    let f = Fixture::new("recall").await;
    f.admit().unwrap();
    assert!(matches!(
        f.env.b().work_router_complete(
            &f.env.b.witness,
            &f.env.complete(&f.request, "succeeded"),
            &NOW
        ),
        Err(Error::Unavailable)
    ));
    let mut failure = f.env.complete(&f.request, "failed");
    assert!(
        f.env
            .b()
            .work_router_complete(&f.env.b.witness, &failure, &NOW)
            .is_err()
    );
    failure["error"]["details"] = json!({"effect":"unknown"});
    f.env
        .b()
        .work_router_complete(&f.env.b.witness, &failure, &NOW)
        .unwrap();
    f.env
        .b()
        .work_router_complete(&f.env.b.witness, &failure, &NOW)
        .unwrap();
    assert!(
        f.check(|| NOW).is_err(),
        "terminal parent forbids child continuation"
    );
    f.env.close().await;
}
