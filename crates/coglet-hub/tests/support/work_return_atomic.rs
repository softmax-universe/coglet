//! Sole-writer materialization/write controls. Synthetic Work consumers, not
//! installed private/provider qualification.
use super::*;
use coglet_hub::work_router::{AdapterEpoch, AdapterNow};
use rusqlite::{Connection, ErrorCode};

async fn terminal(env: &Env, tag: &str) -> (Value, Value) {
    let req = to_assigned(env, tag, 1_000_000).await;
    let id = req["request"].as_str().unwrap();
    let report = env.complete(&req, "succeeded");
    env.b()
        .work_router_complete(&env.b.witness, &report, &NOW)
        .unwrap();
    env.b_dispatch(id, MsgKind::Report).await.unwrap();
    env.a().work_router_ingest_inbox(true).unwrap();
    (req, report)
}

fn adapter_now() -> AdapterNow {
    AdapterNow {
        adapter_us: Some(100),
        work: NOW,
    }
}

fn pin(env: &Env, role: WorkRole) -> AdapterEpoch {
    let (coglet, witness) = match role {
        WorkRole::Origin => (&env.face, &env.a.witness),
        WorkRole::Executor => (&env.exec, &env.b.witness),
    };
    AdapterEpoch {
        surface: format!("surface:{}", "bc".repeat(32)),
        role,
        coglet: coglet.clone(),
        grant_epoch: 1,
        expires_us: 1000,
        witness: WitnessPin::of(witness),
    }
}

#[tokio::test]
async fn final_report_materialization_samples_inside_one_writer_and_refuses_independent_revoke() {
    let env = Env::new().await;
    let (req, report) = terminal(&env, "c1").await;
    let id = req["request"].as_str().unwrap();
    let writer = Connection::open(&env.a.path).unwrap();
    writer.busy_timeout(Duration::ZERO).unwrap();
    let mut samples = 0;
    assert_eq!(
        env.a()
            .work_router_take_report_sampled(&env.a.witness, id, true, || {
                samples += 1;
                let error = writer
                    .execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])
                    .unwrap_err();
                assert_eq!(error.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
                NOW
            })
            .unwrap(),
        report
    );
    assert_eq!(samples, 2);
    assert_eq!(
        writer
            .execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])
            .unwrap(),
        1
    );
    let before = env.a().audit().unwrap();
    assert!(
        env.a()
            .work_router_take_report_sampled(&env.a.witness, id, true, || NOW)
            .is_err()
    );
    assert_eq!(env.a().audit().unwrap(), before);
    env.close().await;
}

#[tokio::test]
async fn final_report_resamples_missing_expired_and_rollback_clocks_without_consumption() {
    let env = Env::new().await;
    let (req, report) = terminal(&env, "c2").await;
    let id = req["request"].as_str().unwrap();
    let before = env.a().audit().unwrap();
    let state = env.a().work_router_state(WorkRole::Origin, id).unwrap();
    for later in [
        WorkClock {
            unix_s: None,
            ..NOW
        },
        WorkClock {
            unix_s: Some(u64::MAX),
            ..NOW
        },
        WorkClock {
            logical_us: None,
            ..NOW
        },
        WorkClock {
            unix_s: Some(99),
            ..NOW
        },
        WorkClock {
            logical_us: Some(99),
            ..NOW
        },
    ] {
        let mut samples = 0;
        assert!(
            env.a()
                .work_router_take_report_sampled(&env.a.witness, id, true, || {
                    samples += 1;
                    if samples == 1 { NOW } else { later }
                })
                .is_err()
        );
        assert_eq!(samples, 2);
        assert_eq!(
            env.a().work_router_state(WorkRole::Origin, id).unwrap(),
            state
        );
        assert_eq!(env.a().audit().unwrap(), before);
    }
    assert_eq!(
        env.a()
            .work_router_take_report(&env.a.witness, id, true, &NOW)
            .unwrap(),
        report
    );
    env.close().await;
}

#[tokio::test]
async fn adapter_assignment_write_rechecks_payload_clock_epoch_and_current_authority() {
    let env = Env::new().await;
    let req = to_assigned(&env, "c3", 1_000_000).await;
    let id = req["request"].as_str().unwrap();
    let pin = pin(&env, WorkRole::Executor);
    env.b().work_adapter_pin_epoch(&pin).unwrap();
    let writer = Connection::open(&env.b.path).unwrap();
    writer.busy_timeout(Duration::ZERO).unwrap();
    let mut polls = 0;
    let mut samples = 0;
    env.b()
        .work_adapter_poll_delivery(
            &pin,
            &env.b.witness,
            id,
            id,
            &req,
            || {
                samples += 1;
                adapter_now()
            },
            || {
                let error = writer
                    .execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])
                    .unwrap_err();
                assert_eq!(error.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
                polls += 1;
            },
        )
        .unwrap();
    assert_eq!((samples, polls), (2, 1));
    for bad in [json!({}), {
        let mut p = req.clone();
        p["text"] = json!("substituted");
        p
    }] {
        assert!(
            env.b()
                .work_adapter_poll_delivery(&pin, &env.b.witness, id, id, &bad, adapter_now, || {
                    polls += 1
                })
                .is_err()
        );
    }
    assert!(
        env.b()
            .work_adapter_poll_delivery(
                &pin,
                &env.b.witness,
                id,
                &"ff".repeat(16),
                &req,
                adapter_now,
                || polls += 1
            )
            .is_err()
    );
    for later in [
        AdapterNow {
            adapter_us: None,
            ..adapter_now()
        },
        AdapterNow {
            adapter_us: Some(1000),
            ..adapter_now()
        },
        AdapterNow {
            adapter_us: Some(99),
            ..adapter_now()
        },
        AdapterNow {
            work: at(1_000_000),
            ..adapter_now()
        },
    ] {
        let mut samples = 0;
        assert!(
            env.b()
                .work_adapter_poll_delivery(
                    &pin,
                    &env.b.witness,
                    id,
                    id,
                    &req,
                    || {
                        samples += 1;
                        if samples == 1 { adapter_now() } else { later }
                    },
                    || polls += 1
                )
                .is_err()
        );
        assert_eq!(samples, 2);
    }
    assert_eq!(polls, 1);
    // An independently opened Authority connection, not the shared Store mutex.
    let independent = Authority::open(&env.b.path).unwrap();
    independent.revoke_peer(env.b.witness.hub).unwrap();
    assert!(
        env.b()
            .work_adapter_poll_delivery(&pin, &env.b.witness, id, id, &req, adapter_now, || {
                polls += 1
            })
            .is_err()
    );
    assert_eq!(polls, 1);
    env.close().await;
}

#[tokio::test]
async fn successful_adapter_write_persists_clock_high_water_across_reopen() {
    let env = Env::new().await;
    let req = to_assigned(&env, "c5", 1_000_000).await;
    let id = req["request"].as_str().unwrap();
    let pin = pin(&env, WorkRole::Executor);
    env.b().work_adapter_pin_epoch(&pin).unwrap();
    let mut polls = 0;
    env.b()
        .work_adapter_poll_delivery(
            &pin,
            &env.b.witness,
            id,
            id,
            &req,
            || AdapterNow {
                work: WorkClock {
                    unix_s: Some(101),
                    ..NOW
                },
                ..adapter_now()
            },
            || polls += 1,
        )
        .unwrap();
    let mut reopened = Store::open(&env.b.path).unwrap();
    assert!(
        reopened
            .work_adapter_poll_delivery(&pin, &env.b.witness, id, id, &req, adapter_now, || {
                polls += 1
            })
            .is_err()
    );
    assert_eq!(polls, 1);
    let db = Connection::open(&env.b.path).unwrap();
    let high: String = db
        .query_row("SELECT high FROM scoped_memory_clock WHERE id=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(high, "101");
    env.close().await;
}

#[cfg(unix)]
#[tokio::test]
async fn real_socket_pending_releases_store_writer_and_rechecks_independent_revoke_before_next_write()
 {
    use coglet_hub::work_service::Link;
    use std::{
        io::Read,
        os::{fd::AsRawFd, unix::net::UnixStream},
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
    };
    let env = Env::new().await;
    let mut req = env.request("c6", 1_000_000);
    req["text"] = json!("x".repeat(12_000));
    let id = req["request"].as_str().unwrap();
    env.a()
        .work_router_admit_request(&env.a.witness, &req, &NOW)
        .unwrap();
    env.a_dispatch(id, MsgKind::Request).await.unwrap();
    env.b().work_router_ingest_inbox(true).unwrap();
    env.b()
        .work_router_assign_for(&env.b.witness, id, true, &NOW)
        .unwrap();
    let pin = pin(&env, WorkRole::Executor);
    env.b().work_adapter_pin_epoch(&pin).unwrap();
    let (sender, mut receiver) = UnixStream::pair().unwrap();
    let size: libc::c_int = 4096;
    // SAFETY: live disposable socket and correctly sized c_int input.
    assert_eq!(
        unsafe {
            libc::setsockopt(
                sender.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                (&size as *const libc::c_int).cast(),
                std::mem::size_of_val(&size) as libc::socklen_t,
            )
        },
        0
    );
    receiver
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let frame = json!({"type":"event","body":{"source":pin.surface,"kind":"intent.assign",
        "seq":1,"logical_time":100,"payload":req,"correlation_id":id}});
    let (pending_tx, pending_rx) = mpsc::sync_channel(1);
    let bytes = Arc::new(AtomicUsize::new(0));
    let count = bytes.clone();
    let witness = Witness {
        hub: env.b.witness.hub,
        device: env.b.witness.device,
        target: env.b.witness.target.clone(),
        scope: env.b.witness.scope.clone(),
        grant: env.b.witness.grant.clone(),
        delegation_generation: env.b.witness.delegation_generation,
    };
    let (store, req) = (env.b.store.clone(), req.clone());
    let sender_task = std::thread::spawn(move || {
        let mut link = Link::new(sender).unwrap();
        link.send_guarded(&frame, |poll| {
            store.lock().unwrap().work_adapter_poll_delivery(
                &pin,
                &witness,
                req["request"].as_str().unwrap(),
                req["request"].as_str().unwrap(),
                &req,
                adapter_now,
                || {
                    let result = poll();
                    match &result {
                        Ok(n) => {
                            count.fetch_add(*n, Ordering::SeqCst);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            let _ = pending_tx.try_send(());
                        }
                        _ => {}
                    }
                    result
                },
            )
        })
    });
    pending_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let before = bytes.load(Ordering::SeqCst);
    assert!(before > 0);
    // This commits while the sender awaits actual POLLOUT. It would deadlock
    // or time out if Store's writer/State guard survived the Pending boundary.
    Store::open(&env.b.path)
        .unwrap()
        .peering_set_layer_grant(AuthorityLayer::ReceivingPolicy, "intent.request", false)
        .unwrap();
    let mut prefix = Vec::new();
    receiver.read_to_end(&mut prefix).unwrap();
    let result = sender_task.join().unwrap();
    assert!(matches!(result, Err(Error::Denied)), "{result:?}");
    assert_eq!(bytes.load(Ordering::SeqCst), before);
    assert_eq!(prefix.len(), before);
    env.close().await;
}

#[tokio::test]
async fn successful_peering_poll_persists_clock_high_water_across_reopen() {
    let env = Env::new().await;
    let req = env.request("c7", 1_000_000);
    let id = req["request"].as_str().unwrap();
    env.a()
        .work_router_admit_request(&env.a.witness, &req, &NOW)
        .unwrap();
    let plan = env
        .a()
        .work_router_begin_dispatch(
            WorkRole::Origin,
            id,
            MsgKind::Request,
            true,
            Some(0),
            true,
            &NOW,
        )
        .unwrap()
        .unwrap();
    let later = WorkClock {
        unix_s: Some(101),
        ..NOW
    };
    env.a()
        .work_router_poll_dispatch(WorkRole::Origin, id, &plan, Some(0), || later, || ())
        .unwrap();
    let mut reopened = Store::open(&env.a.path).unwrap();
    let mut called = false;
    assert!(
        reopened
            .work_router_poll_dispatch(
                WorkRole::Origin,
                id,
                &plan,
                Some(0),
                || NOW,
                || called = true
            )
            .is_err()
    );
    assert!(!called);
    let db = Connection::open(&env.a.path).unwrap();
    let high: String = db
        .query_row("SELECT high FROM scoped_memory_clock WHERE id=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(high, "101");
    env.close().await;
}

async fn adapter_terminal(env: &Env) -> (AdapterEpoch, Value, Value, String) {
    let pin = pin(env, WorkRole::Origin);
    env.a().work_adapter_pin_epoch(&pin).unwrap();
    let req = env.request("c4", 1_000_000);
    let id = req["request"].as_str().unwrap();
    let corr = "d4".repeat(16);
    let act = json!({"grant_epoch":1,"action":{"coglet":env.face,"id":id,
        "capability":"intent.request","args":req,"deadline":900,"correlation_id":corr}});
    assert!(
        env.a()
            .work_adapter_act(&pin.surface, &env.a.witness, &act, &adapter_now())
            .unwrap()
            .accepted
    );
    env.a_dispatch(id, MsgKind::Request).await.unwrap();
    env.b().work_router_ingest_inbox(true).unwrap();
    env.b()
        .work_router_assign_for(&env.b.witness, id, true, &NOW)
        .unwrap();
    let report = env.complete(&req, "succeeded");
    env.b()
        .work_router_complete(&env.b.witness, &report, &NOW)
        .unwrap();
    env.b_dispatch(id, MsgKind::Report).await.unwrap();
    env.a().work_router_ingest_inbox(true).unwrap();
    (pin, req, report, corr)
}

#[tokio::test]
async fn adapter_report_materialization_and_each_write_bind_original_correlation_and_epoch() {
    let env = Env::new().await;
    let (pin, req, report, corr) = adapter_terminal(&env).await;
    let id = req["request"].as_str().unwrap();
    let before = env.a().audit().unwrap();
    for later in [None, Some(1000), Some(99)] {
        let mut samples = 0;
        assert!(
            env.a()
                .work_adapter_disclose_report_for_sampled(&pin, &env.a.witness, id, true, || {
                    samples += 1;
                    AdapterNow {
                        adapter_us: if samples == 1 { Some(100) } else { later },
                        work: NOW,
                    }
                })
                .is_err()
        );
        assert_eq!(samples, 2);
        assert_eq!(env.a().audit().unwrap(), before);
    }
    assert_eq!(
        env.a()
            .work_adapter_disclose_report_for_sampled(&pin, &env.a.witness, id, true, adapter_now)
            .unwrap(),
        (corr.clone(), report.clone())
    );
    let writer = Connection::open(&env.a.path).unwrap();
    writer.busy_timeout(Duration::ZERO).unwrap();
    let mut polls = 0;
    env.a()
        .work_adapter_poll_delivery(
            &pin,
            &env.a.witness,
            id,
            &corr,
            &report,
            adapter_now,
            || {
                let error = writer
                    .execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])
                    .unwrap_err();
                assert_eq!(error.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
                polls += 1;
            },
        )
        .unwrap();
    assert!(
        env.a()
            .work_adapter_poll_delivery(&pin, &env.a.witness, id, id, &report, adapter_now, || {
                polls += 1
            })
            .is_err()
    );
    let mut changed = report.clone();
    changed["summary"] = json!("substituted");
    assert!(
        env.a()
            .work_adapter_poll_delivery(
                &pin,
                &env.a.witness,
                id,
                &corr,
                &changed,
                adapter_now,
                || polls += 1
            )
            .is_err()
    );
    let mut successor = pin.clone();
    successor.grant_epoch += 1;
    Store::open(&env.a.path)
        .unwrap()
        .work_adapter_pin_epoch(&successor)
        .unwrap();
    assert!(
        env.a()
            .work_adapter_poll_delivery(
                &pin,
                &env.a.witness,
                id,
                &corr,
                &report,
                adapter_now,
                || polls += 1
            )
            .is_err()
    );
    assert_eq!(polls, 1);
    // Rebinding doesn't revive the captured old epoch; original bytes still
    // work under the explicitly installed successor, never by changing IDs.
    env.a()
        .work_adapter_poll_delivery(
            &successor,
            &env.a.witness,
            id,
            &corr,
            &report,
            adapter_now,
            || polls += 1,
        )
        .unwrap();
    assert_eq!(polls, 2);
    Store::open(&env.a.path)
        .unwrap()
        .peering_set_layer_grant(AuthorityLayer::ReceivingPolicy, "intent.report", false)
        .unwrap();
    assert!(
        env.a()
            .work_adapter_poll_delivery(
                &successor,
                &env.a.witness,
                id,
                &corr,
                &report,
                adapter_now,
                || polls += 1
            )
            .is_err()
    );
    assert_eq!(polls, 2);
    env.close().await;
}
