//! SQL custody qualification; no daemon/native execution claims.
use super::super::patches::StoreError;
use super::*;

fn count(f: &Fixture, table: &str) -> i64 {
    f.authority
        .0
        .lock()
        .unwrap()
        .db
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}
fn empty_effects(f: &Fixture, op: &PatchOperation) {
    assert_eq!(
        f.store.receipt(op, || Some(10)).unwrap().unwrap()["state"],
        "queued"
    );
    for table in [
        "proto_patch_cancellations",
        "proto_patch_audit",
        "proto_patch_staging",
        "proto_patch_watermarks",
    ] {
        assert_eq!(count(f, table), 0, "{table}");
    }
}
#[test]
fn cancellation_rolls_back_audit_original_and_intent_on_each_sql_fault() {
    for table in ["proto_patch_operations", "proto_patch_cancellations"] {
        let f = Fixture::new(std::path::Path::new(":memory:"));
        let (op, patch) = f.operation(81, 3);
        f.store
            .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
            .unwrap();
        let event = if table == "proto_patch_operations" {
            "UPDATE"
        } else {
            "INSERT"
        };
        f.authority.0.lock().unwrap().db.execute_batch(&format!("CREATE TRIGGER test_cancel_fault BEFORE {event} ON {table} BEGIN SELECT RAISE(ABORT,'cancel fault'); END;")).unwrap();
        let cancel = cancel_request(&op, 82);
        assert!(matches!(
            f.store.cancel_preinstall(
                f.pins().hub,
                &cancel,
                &f.pins(),
                || Some(10),
                || Ok(true),
                || Ok(()),
                || Ok(())
            ),
            Err(StoreError::Storage)
        ));
        empty_effects(&f, &op);
        f.authority
            .0
            .lock()
            .unwrap()
            .db
            .execute_batch("DROP TRIGGER test_cancel_fault;")
            .unwrap();
        assert_eq!(
            f.store
                .cancel_preinstall(
                    f.pins().hub,
                    &cancel,
                    &f.pins(),
                    || Some(10),
                    || Ok(true),
                    || Ok(()),
                    || Ok(())
                )
                .unwrap()
                .unwrap()["state"],
            "cancelled"
        );
        for sql in [
            "DELETE FROM proto_patch_cancellations",
            "UPDATE proto_patch_cancellations SET digest='changed'",
            "INSERT OR REPLACE INTO proto_patch_cancellations SELECT * FROM proto_patch_cancellations",
        ] {
            assert!(f.authority.0.lock().unwrap().db.execute_batch(sql).is_err());
        }
    }
}
#[test]
fn cancellation_rechecks_both_authorities_time_absence_and_liveness_before_commit() {
    for mode in 0..12 {
        let f = Fixture::new(std::path::Path::new(":memory:"));
        let (op, patch) = f.operation(81, 3);
        f.store
            .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
            .unwrap();
        let mut pins = f.pins();
        match mode {
            0 | 1 => {
                let method = if mode == 0 {
                    "hub.cancel"
                } else {
                    "manage.patch"
                };
                f.authority
                    .0
                    .lock()
                    .unwrap()
                    .db
                    .execute("DELETE FROM proto_scopes WHERE method=?1", [method])
                    .unwrap();
            }
            2 => {
                f.authority.revoke_delegation(pins.hub, &f.coglet).unwrap();
            }
            3 => pins.device = iroh::SecretKey::from_bytes(&[99; 32]).public(),
            4 => pins.grant_generation += 1,
            _ => {}
        }
        let clock = std::cell::Cell::new(Some(10));
        let calls = std::cell::Cell::new(0);
        let result = f.store.cancel_preinstall(
            f.pins().hub,
            &cancel_request(&op, 82),
            &pins,
            || clock.get(),
            || {
                match mode {
                    5 => return Ok(false),
                    6 => return Err("unknown WAL".into()),
                    7 => clock.set(None),
                    8 => clock.set(Some(9)),
                    9 => clock.set(Some(1000)),
                    _ => {}
                }
                Ok(true)
            },
            || Ok(()),
            || {
                calls.set(calls.get() + 1);
                if mode == 10 {
                    return Err("reply expired".into());
                }
                if mode == 11 && calls.get() == 2 {
                    clock.set(Some(1000));
                }
                Ok(())
            },
        );
        assert!(result.is_err(), "mode {mode}");
        // Do not require revoked disclosure to inspect the independently stored original.
        let saved: String = f
            .authority
            .0
            .lock()
            .unwrap()
            .db
            .query_row("SELECT receipt FROM proto_patch_operations", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&saved).unwrap()["state"],
            "queued"
        );
        for table in [
            "proto_patch_cancellations",
            "proto_patch_audit",
            "proto_patch_staging",
            "proto_patch_watermarks",
        ] {
            assert_eq!(count(&f, table), 0, "{mode}:{table}");
        }
    }
}
#[test]
fn cancellation_foreign_and_unknown_are_identical_with_both_scopes_provisioned() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    let (op, patch) = f.operation(81, 3);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    let mut foreign = cancel_request(&op, 82);
    foreign["context"]["ticket"] = json!("ab".repeat(16));
    for method in ["hub.cancel", "manage.patch"] {
        f.authority
            .provision_scope(
                f.pins().hub,
                &Scope {
                    actor: foreign["context"]["actor"].as_str().unwrap().into(),
                    ticket: foreign["context"]["ticket"].as_str().map(str::to_owned),
                },
                &Grant {
                    method: method.into(),
                    target: Some(f.coglet.clone()),
                    expires: 1000,
                    generation: 7,
                },
            )
            .unwrap();
    }
    for unknown in [false, true] {
        let mut request = foreign.clone();
        if unknown {
            request["params"]["operation_id"] = json!("ee".repeat(16));
        }
        assert!(
            f.store
                .cancel_preinstall(
                    f.pins().hub,
                    &request,
                    &f.pins(),
                    || Some(10),
                    || panic!("foreign absence"),
                    || panic!("foreign fence"),
                    || Ok(())
                )
                .unwrap()
                .is_none()
        );
    }
    empty_effects(&f, &op);
}
#[test]
fn cancellation_reopen_retains_both_ids_and_fences_new_patch_and_lifecycle_ids() {
    let root = std::env::temp_dir().join(format!(
        "cancel-store-{}",
        iroh::SecretKey::generate().public()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("authority.db");
    let f = Fixture::new(&path);
    let (op, patch) = f.operation(81, 3);
    let pins = f.pins();
    let peer = pins.hub;
    f.store
        .admit(&op, &patch, &pins, || Some(10), || Ok(()))
        .unwrap();
    let cancel = cancel_request(&op, 82);
    let terminal = f
        .store
        .cancel_preinstall(
            peer,
            &cancel,
            &pins,
            || Some(10),
            || Ok(true),
            || Ok(()),
            || Ok(()),
        )
        .unwrap()
        .unwrap();
    drop(f);
    let authority = Authority::open(&path).unwrap();
    let store = PatchStore::new(authority.clone()).unwrap();
    let mut retry = cancel.clone();
    retry["timeout_ms"] = json!(999);
    assert_eq!(
        store
            .cancel_preinstall(
                peer,
                &retry,
                &pins,
                || Some(10),
                || panic!("retry absence"),
                || panic!("retry fence"),
                || Ok(())
            )
            .unwrap()
            .unwrap(),
        terminal
    );
    let scope = Scope {
        actor: cancel["context"]["actor"].as_str().unwrap().into(),
        ticket: None,
    };
    let target = cancel["target"].as_str().unwrap();
    let id = cancel["correlation_id"].as_str().unwrap();
    assert_eq!(
        store
            .cancellation_receipt_for_scope(peer, target, id, &scope)
            .unwrap()
            .unwrap(),
        terminal
    );
    let mut reused = op.request().clone();
    reused["correlation_id"] = json!(id);
    let reused = PatchOperation::new(peer, &reused).unwrap();
    assert!(matches!(
        store.admit(
            &reused,
            &patch,
            &pins,
            || Some(10),
            || panic!("collision fence")
        ),
        Err(StoreError::Conflict)
    ));
    assert_eq!(
        authority
            .runtime_boundary_operation(
                peer,
                pins.device,
                target,
                &scope,
                &Grant {
                    method: "hub.install".into(),
                    target: Some(target.into()),
                    expires: 1000,
                    generation: 7
                },
                9,
                None,
                Some(id),
                || Some(10),
                |_, _| Ok(())
            )
            .unwrap_err(),
        "conflict"
    );
    assert!(
        store
            .cancel_preinstall(
                peer,
                &retry,
                &pins,
                || Some(1000),
                || panic!("expired retry"),
                || Ok(()),
                || Ok(())
            )
            .is_err()
    );
    drop(store);
    drop(authority);
    std::fs::remove_dir_all(root).unwrap();
}
thread_local! {
    static BUSY_MARKER: std::cell::RefCell<Option<std::sync::mpsc::Sender<()>>> = const { std::cell::RefCell::new(None) };
}
fn observed_sql_contention(attempt: i32) -> bool {
    BUSY_MARKER.with(|marker| {
        if let Some(sender) = marker.borrow_mut().take() {
            let _ = sender.send(());
        }
    });
    std::thread::yield_now();
    attempt < 1_000_000
}

#[test]
fn cancellation_capacity_refuses_before_effect_but_keeps_original_retries() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    let (first, patch) = f.operation(81, 3);
    f.store
        .admit(&first, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    let cancel = cancel_request(&first, 82);
    let terminal = f
        .store
        .cancel_preinstall(
            f.pins().hub,
            &cancel,
            &f.pins(),
            || Some(10),
            || Ok(true),
            || Ok(()),
            || Ok(()),
        )
        .unwrap()
        .unwrap();
    // Explicit synthetic ledger-pressure rows, not signed-operation provenance
    // proof. The original and boundary admissions below use the real API.
    f.authority.0.lock().unwrap().db.execute_batch("WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<4094) INSERT INTO proto_patch_cancellations SELECT peer,printf('%032x',n.x+1000),target,digest,request,receipt,device,grant_generation,delegation_generation,completed_at FROM proto_patch_cancellations,n WHERE operation_id='52525252525252525252525252525252';").unwrap();
    assert_eq!(count(&f, "proto_patch_cancellations"), 4095);
    let (second, patch2) = f.operation(83, 3);
    f.store
        .admit(&second, &patch2, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    f.store
        .cancel_preinstall(
            f.pins().hub,
            &cancel_request(&second, 84),
            &f.pins(),
            || Some(10),
            || Ok(true),
            || Ok(()),
            || Ok(()),
        )
        .unwrap()
        .unwrap();
    assert_eq!(count(&f, "proto_patch_cancellations"), 4096);
    assert_eq!(
        f.store
            .cancel_preinstall(
                f.pins().hub,
                &cancel,
                &f.pins(),
                || Some(10),
                || panic!("full retry absence"),
                || panic!("full retry fence"),
                || Ok(())
            )
            .unwrap()
            .unwrap(),
        terminal
    );
    let (third, patch3) = f.operation(85, 3);
    f.store
        .admit(&third, &patch3, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    assert!(matches!(
        f.store.cancel_preinstall(
            f.pins().hub,
            &cancel_request(&third, 86),
            &f.pins(),
            || Some(10),
            || Ok(true),
            || Ok(()),
            || Ok(())
        ),
        Err(StoreError::Authority(AuthorityError::ResourceExhausted))
    ));
    assert_eq!(
        f.store.receipt(&third, || Some(10)).unwrap().unwrap()["state"],
        "queued"
    );
    assert_eq!(count(&f, "proto_patch_cancellations"), 4096);
    assert_eq!(count(&f, "proto_patch_audit"), 2);
    assert_eq!(count(&f, "proto_patch_staging"), 0);
    assert_eq!(count(&f, "proto_patch_watermarks"), 0);
}

#[test]
fn cancellation_and_completion_serialize_under_independent_sql_writers() {
    for cancel_first in [false, true] {
        let root = std::env::temp_dir().join(format!(
            "cancel-race-{}",
            iroh::SecretKey::generate().public()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("authority.db");
        let f = Fixture::new(&path);
        let other_authority = Authority::open(&path).unwrap();
        let other = PatchStore::new(other_authority.clone()).unwrap();
        let (op, patch) = f.operation(81, 3);
        f.store
            .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
            .unwrap();
        let cancel = cancel_request(&op, 82);
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (busy_tx, busy_rx) = std::sync::mpsc::channel();
        other_authority
            .0
            .lock()
            .unwrap()
            .db
            .busy_handler(Some(observed_sql_contention))
            .unwrap();
        let release_rx = std::sync::Mutex::new(release_rx);
        let pins = f.pins();
        std::thread::scope(|s| {
            let first = s.spawn(|| {
                let hold = || {
                    entered_tx.send(()).unwrap();
                    release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                };
                if cancel_first {
                    f.store
                        .cancel_preinstall(
                            pins.hub,
                            &cancel,
                            &pins,
                            || Some(10),
                            || {
                                hold();
                                Ok(true)
                            },
                            || Ok(()),
                            || Ok(()),
                        )
                        .unwrap()
                        .unwrap()
                } else {
                    f.store
                        .complete_preinstall(
                            &op,
                            &pins,
                            || Some(10),
                            || Ok(true),
                            |_| {
                                hold();
                                Ok(())
                            },
                        )
                        .unwrap()
                }
            });
            entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let second = s.spawn(|| {
                BUSY_MARKER.with(|marker| *marker.borrow_mut() = Some(busy_tx));
                if cancel_first {
                    other
                        .complete_preinstall(&op, &pins, || Some(10), || Ok(true), |_| Ok(()))
                        .map(Some)
                } else {
                    other.cancel_preinstall(
                        pins.hub,
                        &cancel,
                        &pins,
                        || Some(10),
                        || Ok(true),
                        || Ok(()),
                        || Ok(()),
                    )
                }
            });
            // SQLite itself confirms the second writer is contending BEFORE
            // releasing the first: this is not merely aligned thread starts.
            let contention = busy_rx.recv_timeout(Duration::from_secs(5));
            release_tx.send(()).unwrap();
            assert!(
                contention.is_ok(),
                "second writer never reached SQLite contention"
            );
            let first = first.join().unwrap();
            let second = second.join().unwrap();
            if cancel_first {
                assert_eq!(first["state"], "cancelled");
                assert_eq!(second.unwrap().unwrap(), first);
            } else {
                assert_eq!(first["state"], "applied");
                assert!(matches!(second, Err(StoreError::Conflict)));
            }
        });
        assert_eq!(count(&f, "proto_patch_audit"), 1);
        assert_eq!(
            count(&f, "proto_patch_cancellations"),
            i64::from(cancel_first)
        );
        drop(other);
        drop(f);
        std::fs::remove_dir_all(root).unwrap();
    }
}
