//! Store-only qualification: real connections/process death, no guest execution proof.
use super::*;
use coglet_hub::work_router::{MemoryAttempt, MemoryExecution, MemoryFinish};
use rusqlite::{Connection, ErrorCode};
use std::sync::Barrier;

#[tokio::test]
async fn memory_final_precheck_admit_consume_expiry_rolls_back() {
    for stage in ["check", "admit", "consume"] {
        for boundary in ["valid", "query", "intent"] {
            if stage == "check" && boundary == "intent" {
                continue; // check-only metadata has no proposed intent/deadline.
            }
            let env = Env::new().await;
            let mut case = Case::new(&env, "e5").await;
            if boundary == "query" {
                case.intent.deadline_unix_s = 1100;
            }
            let attempt = if stage == "consume" {
                Some(case.admit(&mut env.b()).unwrap())
            } else {
                None
            };
            let db = Connection::open(&env.b.path).unwrap();
            let audit_before = count(&db, "audit");
            let samples = std::cell::Cell::new(0);
            let clock = || {
                samples.set(samples.get() + 1);
                WorkClock {
                    unix_s: Some(if samples.get() == 3 {
                        match boundary {
                            "query" => 1000,
                            "intent" => 900,
                            _ => 100,
                        }
                    } else {
                        100
                    }),
                    logical_us: Some(100),
                }
            };
            {
                let mut store = env.b();
                let ok = match stage {
                    "check" => store
                        .work_memory_check(
                            &case.witness(),
                            &case.intent.id,
                            &case.request,
                            &[],
                            std::slice::from_ref(&case.source),
                            true,
                            clock,
                        )
                        .is_ok(),
                    "admit" => store
                        .work_memory_admit(
                            &case.witness(),
                            &case.intent.id,
                            &case.request,
                            &case.intent,
                            &case.session,
                            b"{}",
                            &[],
                            &[],
                            std::slice::from_ref(&case.source),
                            true,
                            clock,
                        )
                        .is_ok(),
                    _ => store
                        .work_memory_consume(
                            attempt.unwrap(),
                            &case.witness(),
                            &case.request,
                            true,
                            clock,
                        )
                        .is_ok(),
                };
                assert_eq!(samples.get(), 3, "{stage}/{boundary}: final sample reached");
                assert_eq!(ok, boundary == "valid", "{stage}/{boundary}");
                if boundary != "valid" {
                    assert_eq!(
                        count(&db, "audit"),
                        audit_before,
                        "{stage}/{boundary}: audit rollback"
                    );
                    assert_eq!(count(&db, "work_memory_consumed_v1"), 0);
                    assert_eq!(
                        count(&db, "work_memory_attempts_v1"),
                        i64::from(stage == "consume")
                    );
                    assert_eq!(
                        store
                            .work_router_state(WorkRole::Executor, &case.intent.id)
                            .unwrap()
                            .as_deref(),
                        Some(if stage == "consume" {
                            "assigned"
                        } else {
                            "claimed"
                        })
                    );
                }
            }
            env.close().await;
        }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Case {
    witness: WitnessPin,
    request: Value,
    source: SourceBinding,
    intent: Intent,
    session: ActorSession,
}

impl Case {
    async fn new(env: &Env, tag: &str) -> Self {
        let request = to_claimed(env, tag).await;
        let w = &env.b.witness;
        let source = SourceBinding {
            source: "qualification-source".into(),
            target: w.target.clone(),
            owner: "owner".into(),
            scope: "private".into(),
            generation: 1,
        };
        env.b().memory_bind_source(&source).unwrap();
        let case = Self {
            witness: WitnessPin::of(w),
            intent: Intent {
                id: request["request"].as_str().unwrap().into(),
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
            source,
            request,
        };
        env.b()
            .memory_provision_grant(&case.grant(), Some(100))
            .unwrap();
        case
    }

    // This is a serialized pin of the parent's actually enrolled runtime, not
    // freshly invented authority. Store still checks the on-disk Authority.
    fn witness(&self) -> Witness {
        let p = &self.witness;
        Witness {
            hub: p.hub.parse().unwrap(),
            device: p.device.parse().unwrap(),
            target: p.target.clone(),
            scope: Scope {
                actor: p.actor.clone(),
                ticket: p.ticket.clone(),
            },
            grant: Grant {
                method: p.method.clone(),
                target: Some(p.target.clone()),
                generation: p.generation,
                expires: p.expires,
            },
            delegation_generation: p.delegation_generation,
        }
    }

    fn grant(&self) -> AccessGrant {
        AccessGrant {
            source: self.source.clone(),
            actor: self.witness.actor.clone(),
            purpose: Purpose::Query,
            generation: 1,
            expires_unix_s: 1000,
        }
    }

    fn admit(&self, store: &mut Store) -> Result<MemoryAttempt, Error> {
        store
            .work_memory_admit(
                &self.witness(),
                &self.intent.id,
                &self.request,
                &self.intent,
                &self.session,
                b"{}",
                &[],
                &[],
                std::slice::from_ref(&self.source),
                true,
                || NOW,
            )
            .map(|(attempt, receipts)| {
                assert!(receipts.is_empty());
                attempt
            })
    }

    fn install(&self, store: &mut Store) {
        store
            .memory_runtime_installed(
                &self.witness(),
                &self.intent,
                &self.session.runtime,
                Some(100),
            )
            .unwrap();
    }

    fn consume(&self, store: &mut Store, attempt: MemoryAttempt) -> MemoryExecution {
        store
            .work_memory_consume(attempt, &self.witness(), &self.request, true, || NOW)
            .unwrap()
    }

    fn assert_pending_cannot_recover(&self, store: &mut Store) {
        assert!(
            self.admit(store).is_err(),
            "pending must not mint a new capability"
        );
        assert!(
            store
                .work_memory_completed(
                    &self.witness(),
                    &self.intent.id,
                    &self.request,
                    true,
                    || NOW,
                )
                .is_err(),
            "original-ID reconciliation must refuse pending"
        );
        assert!(
            store
                .work_memory_finish(
                    &self.witness(),
                    &self.intent.id,
                    &self.request,
                    MemoryFinish::Reconciled,
                    true,
                    || NOW,
                )
                .is_err(),
            "pending cannot produce a completed Work report"
        );
        assert!(
            store
                .work_memory_refuse_legacy(&self.witness.target, &self.intent.id)
                .is_err()
        );
    }
}

fn count(db: &Connection, table: &str) -> i64 {
    db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[tokio::test]
async fn memory_admission_competes_on_independent_connections_at_a_barrier() {
    let env = Env::new().await;
    let case = Case::new(&env, "e1").await;
    // Initialize independently before spawning: a failed open cannot strand
    // another thread at the barrier, and migrations are not the contention tested.
    let stores = [
        Store::open(&env.b.path).unwrap(),
        Store::open(&env.b.path).unwrap(),
    ];
    let start = Barrier::new(3);
    let results = std::thread::scope(|scope| {
        let handles = stores
            .into_iter()
            .map(|mut store| {
                let start = &start;
                let case = &case;
                scope.spawn(move || {
                    start.wait();
                    case.admit(&mut store)
                })
            })
            .collect::<Vec<_>>();
        start.wait();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });
    let mut winners = results
        .into_iter()
        .filter_map(Result::ok)
        .collect::<Vec<_>>();
    assert_eq!(
        winners.len(),
        1,
        "exactly one connection receives live move-only custody"
    );
    let db = Connection::open(&env.b.path).unwrap();
    for table in [
        "work_memory_attempts_v1",
        "scoped_memory_actor_sessions_v1",
        "scoped_memory_intents",
    ] {
        assert_eq!(count(&db, table), 1, "{table}");
    }
    assert_eq!(count(&db, "work_memory_consumed_v1"), 0);
    let assigned: (String, i64) = db
        .query_row(
            "SELECT state,attempted FROM work_router_items WHERE role='executor' AND request=?1",
            [&case.intent.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(assigned, ("assigned".into(), 1));
    let admissions: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM audit WHERE json_extract(record,'$.method')='work.memory.admit'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(admissions, 1);
    let mut reopened = Store::open(&env.b.path).unwrap();
    let custody = case.consume(&mut reopened, winners.pop().unwrap());
    assert_eq!(count(&db, "work_memory_consumed_v1"), 1);
    drop(custody); // Only the actual winner could move custody into consumption.
    case.assert_pending_cannot_recover(&mut reopened);
    env.close().await;
}

const CHILD_INPUT: &str = "COGLET_MEMORY_STORE_DEATH_INPUT";

// A separate invocation of this same integration-test binary. process::exit
// intentionally bypasses all Rust destructors, including SQLite transaction Drop.
#[test]
fn memory_store_death_child() {
    let Some(input) = std::env::var_os(CHILD_INPUT) else {
        return;
    };
    let input: Value = serde_json::from_slice(&std::fs::read(input).unwrap()).unwrap();
    let case: Case = serde_json::from_value(input["case"].clone()).unwrap();
    let boundary = input["boundary"].as_str().unwrap();
    let mut store = Store::open(input["db"].as_str().unwrap()).unwrap();
    let attempt = case.admit(&mut store).unwrap();
    if boundary == "admitted" {
        std::process::exit(86);
    }
    let execution = case.consume(&mut store, attempt);
    if boundary == "consumed" {
        std::process::exit(86);
    }
    case.install(&mut store);
    if boundary == "installed" {
        std::process::exit(86);
    }
    assert_eq!(boundary, "begin");
    let samples = std::cell::Cell::new(0);
    let _: Result<(RuntimePin, ()), Error> = store.work_memory_run(
        execution,
        &case.witness(),
        &case.intent.id,
        &case.request,
        &case.intent,
        &case.session,
        &[],
        std::slice::from_ref(&case.source),
        true,
        || {
            samples.set(samples.get() + 1);
            // Fourth sample is in the second writer, AFTER begin committed,
            // and strictly BEFORE the local callback can be entered.
            if samples.get() == 4 {
                std::process::exit(86);
            }
            NOW
        },
        || panic!("death at begin must precede callback entry"),
    );
    panic!("requested death boundary was not reached");
}

#[tokio::test]
async fn memory_process_death_never_reconstructs_pending_at_each_boundary() {
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    for (boundary, consumed, sequence) in [
        ("admitted", 0, 0),
        ("consumed", 1, 0),
        ("installed", 1, 1),
        ("begin", 1, 2),
    ] {
        let env = Env::new().await;
        let case = Case::new(&env, "e2").await;
        let input = env.b.path.with_extension("death-input.json");
        std::fs::write(
            &input,
            serde_json::to_vec(&json!({
                "case":case, "db":env.b.path, "boundary":boundary,
            }))
            .unwrap(),
        )
        .unwrap();
        let mut child = ChildGuard(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "work_router::memory_executor::qualification::memory_store_death_child",
                    "--nocapture",
                ])
                .env(CHILD_INPUT, &input)
                .spawn()
                .unwrap(),
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                break status;
            }
            if std::time::Instant::now() >= deadline {
                panic!("{boundary}: child exceeded bounded wait");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(
            status.code(),
            Some(86),
            "{boundary}: child must reach actual death hook"
        );
        let db = Connection::open(&env.b.path).unwrap();
        assert_eq!(count(&db, "work_memory_attempts_v1"), 1, "{boundary}");
        assert_eq!(
            count(&db, "work_memory_consumed_v1"),
            consumed,
            "{boundary}"
        );
        let observed: i64 = db
            .query_row("SELECT MAX(sequence) FROM scoped_memory_runtime", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(observed, sequence, "{boundary}");
        let mut reopened = Store::open(&env.b.path).unwrap();
        let before = reopened.audit().unwrap();
        case.assert_pending_cannot_recover(&mut reopened);
        assert_eq!(
            reopened.audit().unwrap(),
            before,
            "{boundary}: refusal has no new execution audit"
        );
        assert_eq!(count(&db, "work_memory_consumed_v1"), consumed);
        let after: i64 = db
            .query_row("SELECT MAX(sequence) FROM scoped_memory_runtime", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            after, sequence,
            "{boundary}: reopening never advances pending runtime"
        );
        env.close().await;
    }
}

fn assert_writer_blocks(db: &Connection, sql: &str) {
    let err = db.execute(sql, []).unwrap_err();
    assert_eq!(err.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
}

#[tokio::test]
async fn memory_consume_writer_serializes_independent_fences_then_begin_refuses() {
    for fence in ["revoke", "cancel", "deadline"] {
        let env = Env::new().await;
        let case = Case::new(&env, "e3").await;
        let attempt = case.admit(&mut env.b()).unwrap();
        // Cancellation is authenticated and delivered over real iroh first;
        // the independent executor ingests it only AFTER the consume writer.
        if fence == "cancel" {
            let r = &case.request;
            let cancel = json!({"request":r["request"],"owner":r["owner"],"executor":r["executor"],"turn":r["turn"],"call":r["call"],"epoch":r["epoch"],"deadline":r["deadline"]});
            env.a()
                .work_router_cancel(&env.a.witness, &cancel, &NOW)
                .unwrap();
            env.a_dispatch(&case.intent.id, MsgKind::Cancel)
                .await
                .unwrap();
        }
        let db = Connection::open(&env.b.path).unwrap();
        coglet_hub::sqlite::busy_timeout(&db, Duration::ZERO).unwrap();
        let sql = match fence {
            "revoke" => "UPDATE scoped_memory_grants SET generation='2'",
            "cancel" => "UPDATE work_router_items SET cancel=1 WHERE role='executor'",
            _ => "UPDATE work_router_items SET local_deadline='100' WHERE role='executor'",
        };
        let samples = std::cell::Cell::new(0);
        let execution = env
            .b()
            .work_memory_consume(attempt, &case.witness(), &case.request, true, || {
                samples.set(samples.get() + 1);
                // Lock probes do not install state: use the real public fence
                // operation below once this writer has committed.
                assert_writer_blocks(&db, sql);
                NOW
            })
            .unwrap();
        assert_eq!(samples.get(), 3);
        case.install(&mut env.b());
        let mut independent = Store::open(&env.b.path).unwrap();
        match fence {
            "revoke" => independent
                .memory_revoke_grant(&case.grant(), 2, Some(100))
                .unwrap(),
            "cancel" => assert_eq!(
                independent.work_router_ingest_inbox(true).unwrap(),
                Ingested::Cancel(case.intent.id.clone())
            ),
            _ => assert_eq!(
                independent.work_router_expire(Some(1_000_000)).unwrap(),
                vec![case.intent.id.clone()]
            ),
        }
        if fence == "cancel" {
            assert!(
                independent
                    .work_router_cancel_flag(WorkRole::Executor, &case.intent.id)
                    .unwrap()
            );
        }
        let called = std::cell::Cell::new(false);
        let result: Result<(RuntimePin, ()), Error> = independent.work_memory_run(
            execution,
            &case.witness(),
            &case.intent.id,
            &case.request,
            &case.intent,
            &case.session,
            &[],
            std::slice::from_ref(&case.source),
            true,
            || {
                if fence == "deadline" {
                    at(1_000_000)
                } else {
                    NOW
                }
            },
            || {
                called.set(true);
                Err(Error::Denied)
            },
        );
        assert!(result.is_err(), "{fence}");
        assert!(
            !called.get(),
            "{fence}: fence before begin must prevent callback"
        );
        let sequence: i64 = db
            .query_row("SELECT MAX(sequence) FROM scoped_memory_runtime", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(sequence, 1, "{fence}: begin was not retained");
        case.assert_pending_cannot_recover(&mut independent);
        env.close().await;
    }
}

#[tokio::test]
async fn memory_run_and_final_return_hold_writer_against_independent_revoke() {
    for revoke in [false, true] {
        memory_run_writer_revoke_case(revoke).await;
    }
}

async fn memory_run_writer_revoke_case(revoke: bool) {
    let env = Env::new().await;
    let case = Case::new(&env, "e4").await;
    let attempt = case.admit(&mut env.b()).unwrap();
    let execution = case.consume(&mut env.b(), attempt);
    // Valid synthetic Store custody, not a compiled runtime preparation or WAL.
    env.b()
        .memory_capsule_prepare(
            &case.witness(),
            &case.intent,
            &case.session.runtime.configuration,
            b"synthetic-store-only-prepared",
            Some(100),
        )
        .unwrap();
    case.install(&mut env.b());
    let db = Connection::open(&env.b.path).unwrap();
    coglet_hub::sqlite::busy_timeout(&db, Duration::ZERO).unwrap();
    let samples = std::cell::Cell::new(0);
    let called = std::cell::Cell::new(0);
    // A supplied local closure proves only Store transaction/custody behavior.
    // It does not execute, install, or qualify any native/compiled guest.
    let result = env.b().work_memory_run(
        execution,
        &case.witness(),
        &case.intent.id,
        &case.request,
        &case.intent,
        &case.session,
        &[],
        std::slice::from_ref(&case.source),
        true,
        || {
            samples.set(samples.get() + 1);
            assert_writer_blocks(&db, "UPDATE scoped_memory_grants SET generation='2'");
            NOW
        },
        || {
            called.set(called.get() + 1);
            assert_writer_blocks(&db, "UPDATE scoped_memory_grants SET generation='2'");
            Ok((case.session.runtime.clone(), ()))
        },
    );
    assert!(result.is_ok());
    assert_eq!(called.get(), 1);
    assert_eq!(samples.get(), 6, "includes final private-return sample");
    let sequence: i64 = db
        .query_row("SELECT MAX(sequence) FROM scoped_memory_runtime", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(sequence, 3);
    let mut independent = Store::open(&env.b.path).unwrap();
    // Successful original-ID loading before revoke proves the completed chain
    // is usable; otherwise missing prepared custody would mask both refusals.
    let completed = independent
        .work_memory_completed(
            &case.witness(),
            &case.intent.id,
            &case.request,
            true,
            || NOW,
        )
        .expect("authorized completed custody must load before revocation");
    assert_eq!(completed.intent(), &case.intent);
    assert_eq!(completed.session(), &case.session);
    assert_eq!(completed.final_pin(), &case.session.runtime);
    assert_eq!(completed.command(), b"{}");
    assert_eq!(completed.prepared(), b"synthetic-store-only-prepared");
    if revoke {
        // After the writer releases, the real independent revoke must commit.
        independent
            .memory_revoke_grant(&case.grant(), 2, Some(100))
            .unwrap();
    }
    let before = independent.audit().unwrap();
    let loaded = independent.work_memory_completed(
        &case.witness(),
        &case.intent.id,
        &case.request,
        true,
        || NOW,
    );
    let finished = independent.work_memory_finish(
        &case.witness(),
        &case.intent.id,
        &case.request,
        MemoryFinish::Executed,
        true,
        || NOW,
    );
    if revoke {
        assert!(matches!(loaded, Err(Error::Denied)));
        assert!(matches!(finished, Err(Error::Denied)));
        assert_eq!(independent.audit().unwrap(), before);
    } else {
        assert!(loaded.is_ok(), "unrevoked disclosure positive control");
        finished.expect("unrevoked terminal admission positive control");
        assert!(independent.audit().unwrap().len() > before.len());
    }
    assert_eq!(
        independent
            .work_router_state(WorkRole::Executor, &case.intent.id)
            .unwrap()
            .as_deref(),
        Some(if revoke { "assigned" } else { "terminal" })
    );
    env.close().await;
}
