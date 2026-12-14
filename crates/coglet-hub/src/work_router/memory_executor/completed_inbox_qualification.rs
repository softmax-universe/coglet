use super::*;
include!("completed_inbox_tests.rs");
#[path = "completed_inbox_retention.rs"]
mod retention;
#[path = "completed_inbox_wire.rs"]
mod wire;

// Store-only: the callback is not a Session future or compiled/native runtime.
#[tokio::test]
async fn completed_inbox_store_positive_pending_release_and_sticky_revocation() {
    for mode in [
        "retain_positive",
        "retain_revoke",
        "retain_absent_revoke",
        "retain_audit",
        "retain_audit_ignore",
        "retain_insert_ignore",
        "retain_blocked_revoke",
        "retain_serialize",
        "retain_absent",
        "retain_expiry",
        "positive",
        "wire",
        "query",
        "adapter",
        "cancel",
        "deadline",
        "rollback",
        "adapter_expiry",
        "logical_expiry",
        "adapter_rollback",
        "logical_rollback",
        "missing",
        "audit",
        "substitution",
        "shared",
        "postquery",
        "union",
        "write",
        "reconciled_write",
    ] {
        let env = Env::new().await;
        let case = Case::new(&env, "e7").await;
        let mut hidden = case.source.clone();
        hidden.source = "unreturned-dependency".into();
        env.b().memory_bind_source(&hidden).unwrap();
        let mut hidden_grant = case.grant();
        hidden_grant.source = hidden.clone();
        env.b()
            .memory_provision_grant(&hidden_grant, Some(100))
            .unwrap();
        let mut write_grant = case.grant();
        write_grant.purpose = crate::memory_boundary::Purpose::Write;
        env.b()
            .memory_provision_grant(&write_grant, Some(100))
            .unwrap();
        let writes = vec![crate::memory_boundary::ActorWrite {
            id: "ab".repeat(16),
            record: crate::memory_boundary::Record {
                id: "local".into(),
                revision: 1,
                source: case.source.clone(),
                text_digest: "ff".repeat(32),
            },
            expected_revision: None,
            grant_generation: 1,
        }];
        let mut hidden_write = write_grant.clone();
        hidden_write.source = hidden.clone();
        env.b()
            .memory_provision_grant(&hidden_write, Some(100))
            .unwrap();
        let dependencies = vec![case.source.clone(), hidden];
        let (attempt, receipts) = env
            .b()
            .work_memory_admit(
                &case.witness(),
                &case.intent.id,
                &case.request,
                &case.intent,
                &case.session,
                b"{}",
                &writes,
                &[],
                &dependencies,
                true,
                || NOW,
            )
            .unwrap();
        assert_eq!(receipts.len(), 1);
        let execution = case.consume(&mut env.b(), attempt);
        env.b()
            .memory_capsule_prepare(
                &case.witness(),
                &case.intent,
                &case.session.runtime.configuration,
                b"store-only-prepared",
                Some(100),
            )
            .unwrap();
        case.install(&mut env.b());
        env.b()
            .work_memory_run(
                execution,
                &case.witness(),
                &case.intent.id,
                &case.request,
                &case.intent,
                &case.session,
                &writes,
                &dependencies,
                true,
                || NOW,
                || Ok((case.session.runtime.clone(), ())),
            )
            .unwrap();
        env.b()
            .work_memory_finish(
                &case.witness(),
                &case.intent.id,
                &case.request,
                MemoryFinish::Executed,
                true,
                || NOW,
            )
            .unwrap();
        let w = case.witness();
        let receiver = std::array::from_fn(|i| {
            let mut w = case.witness();
            w.grant.method = ["hub.inbox", "hub.receipt", "manage.read"][i].into();
            w
        });
        let adapter = adapter::AdapterEpoch {
            surface: format!("surface:{}", "44".repeat(32)),
            role: WorkRole::Executor,
            coglet: w.target.clone(),
            grant_epoch: 1,
            expires_us: 1000,
            witness: WitnessPin::of(&w),
        };
        env.b().work_adapter_pin_epoch(&adapter).unwrap();
        let message = json!({"id":"ef".repeat(16),"sender":w.scope.actor,"event":{"source":w.scope.actor,"seq":1,"logical_time":0,"kind":"llm.reply","payload":{},"correlation_id":"ee".repeat(16)}});
        let pin = CompletedMemoryDelivery {
            execution: w,
            receiver,
            adapter,
            request: case.intent.id.clone(),
            expected: case.request.clone(),
            message: message.clone(),
            mode: MemoryFinish::Executed,
            max_inbox_bytes: 65536,
        };
        if mode == "wire" {
            wire::exercise(&env, pin).await;
            env.close().await;
            continue;
        }
        let tick = Arc::new(std::sync::atomic::AtomicU64::new(100));
        let clock_tick = tick.clone();
        let mut fence = CompletedWorkInboxFence {
            owner: Mutex::new(Owner {
                store: Store::open(&env.b.path).unwrap(),
                high: None,
            }),
            failed: std::sync::atomic::AtomicBool::new(false),
            pin,
            clock: Box::new(move || {
                let n = clock_tick.load(std::sync::atomic::Ordering::SeqCst);
                adapter::AdapterNow {
                    adapter_us: Some(if matches!(mode, "adapter_expiry" | "adapter_rollback") {
                        n
                    } else {
                        100
                    }),
                    work: WorkClock {
                        unix_s: Some(if matches!(mode, "deadline" | "rollback" | "postquery") {
                            n
                        } else {
                            100
                        }),
                        logical_us: if mode == "missing" && n == 0 {
                            None
                        } else {
                            Some(if matches!(mode, "logical_expiry" | "logical_rollback") {
                                n
                            } else {
                                100
                            })
                        },
                    },
                }
            }),
            binding: "fixture-immutable-binding".into(),
        };
        if mode == "audit" {
            let db = rusqlite::Connection::open(&env.b.path).unwrap();
            db.execute_batch("CREATE TRIGGER fail_delivery_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'audit failure'); END;").unwrap();
            assert!(fence.observe(None, None, true).is_err());
            let count: i64 = db
                .query_row("SELECT COUNT(*) FROM work_memory_deliveries_v1", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(count, 0, "custody insertion rolls back with delivery audit");
            env.close().await;
            continue;
        }
        let _ = fence
            .observe(None, None, true)
            .expect("real completed Store + preparation positive");
        if mode.starts_with("retain_") {
            retention::exercise(&env, &case, fence, mode);
            env.close().await;
            continue;
        }
        let mut request = json!({"method":"hub.inbox","target":fence.pin.receiver[0].target,"correlation_id":message["id"],"timeout_ms":5000,"params":{"actor":fence.pin.receiver[0].scope.actor,"message":message}});
        assert!(matches!(
            fence.poll(&request, &mut || Poll::Pending).unwrap(),
            Poll::Pending
        ));
        if mode == "reconciled_write" {
            fence.pin.mode = MemoryFinish::Reconciled;
            request = json!({"method":"hub.receipt","target":fence.pin.receiver[0].target,"correlation_id":"df".repeat(16),"timeout_ms":5000,"context":{"actor":fence.pin.receiver[0].scope.actor},"params":{"operation_id":message["id"]}});
        }
        let db = rusqlite::Connection::open(&env.b.path).unwrap();
        crate::sqlite::busy_timeout(&db, Duration::ZERO).unwrap();
        db.execute_batch("BEGIN IMMEDIATE; COMMIT;")
            .expect("Pending released writer");
        match mode {
            "query" => env
                .b()
                .memory_revoke_grant(&case.grant(), 2, Some(100))
                .unwrap(),
            "union" => env
                .b()
                .memory_revoke_grant(&hidden_grant, 2, Some(100))
                .unwrap(),
            "write" | "reconciled_write" => env
                .b()
                .memory_revoke_grant(&write_grant, 2, Some(100))
                .unwrap(),
            "adapter" => {
                let mut p = fence.pin.adapter.clone();
                p.grant_epoch = 2;
                env.b().work_adapter_pin_epoch(&p).unwrap();
            }
            "cancel" => {
                db.execute(
                    "UPDATE work_router_items SET cancel=1 WHERE role='executor'",
                    [],
                )
                .unwrap();
            }
            "deadline" => tick.store(900, std::sync::atomic::Ordering::SeqCst),
            "adapter_expiry" => tick.store(1000, std::sync::atomic::Ordering::SeqCst),
            "logical_expiry" => tick.store(1_000_000, std::sync::atomic::Ordering::SeqCst),
            "adapter_rollback" | "logical_rollback" => {
                tick.store(99, std::sync::atomic::Ordering::SeqCst)
            }
            "missing" => tick.store(0, std::sync::atomic::Ordering::SeqCst),
            "rollback" => tick.store(99, std::sync::atomic::Ordering::SeqCst),
            "substitution" => request["params"]["message"]["id"] = json!("aa".repeat(16)),
            "shared" => {
                db.execute(
                    "UPDATE proto_grants SET expires='0' WHERE method='manage.read'",
                    [],
                )
                .unwrap();
            }
            _ => (),
        }
        let called = std::cell::Cell::new(false);
        let result = fence.poll(&request, &mut || {
            called.set(true);
            if mode == "postquery" {
                tick.store(1000, std::sync::atomic::Ordering::SeqCst);
            }
            Poll::Ready(Ok(json!({})))
        });
        assert_eq!(
            result.is_ok(),
            matches!(mode, "positive" | "reconciled_write"),
            "{mode}"
        );
        assert_eq!(
            called.get(),
            matches!(mode, "positive" | "reconciled_write") || mode == "postquery",
            "{mode}"
        );
        if matches!(mode, "positive" | "reconciled_write") {
            fence.check_line(None).unwrap();
            fence
                .check_return(
                    &fence.pin.receiver[0].target,
                    &fence.pin.receiver[0].scope,
                    message["id"].as_str().unwrap(),
                )
                .unwrap();
            let mut line = message;
            line["index"] = json!(7);
            fence
                .check_line(Some(&serde_json::to_vec(&line).unwrap()))
                .unwrap();
            line["event"]["payload"] = json!({"changed":true});
            assert!(
                fence
                    .check_line(Some(&serde_json::to_vec(&line).unwrap()))
                    .is_err()
            );
        }
        assert!(
            fence
                .poll(&request, &mut || panic!("sticky refusal never polls"))
                .is_err()
        );
        env.close().await;
    }
}
