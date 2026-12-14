//! Receiver SQL custody only; runtime/native qualification is separate.
use super::super::patches::{BasisReader, StoreError};
use super::*;
use serde_json::Value;
use std::cell::Cell;

fn reader(f: &Fixture) -> Scope {
    Scope {
        actor: format!("hub:{}", f.pins().hub),
        ticket: None,
    }
}
fn observe(f: &Fixture) -> std::result::Result<u64, StoreError> {
    let scope = reader(f);
    f.store.with_installed_basis(
        BasisReader {
            peer: f.pins().hub,
            target: &f.coglet,
            scope: &scope,
        },
        &f.pins(),
        || Some(10),
        |high, gate, _verify| {
            gate()?;
            Ok(high)
        },
    )
}

#[test]
fn installed_basis_refuses_both_queues_and_preserves_witnessed_floor() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    assert_eq!(observe(&f).unwrap(), 0);
    let (op, patch) = f.operation(201, 3);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    assert!(matches!(observe(&f), Err(StoreError::Conflict)));
    f.store
        .complete_preinstall(&op, &f.pins(), || Some(10), || Ok(true), |_| Ok(()))
        .unwrap();
    assert_eq!(observe(&f).unwrap(), 3);
    // A failed higher request is not an applied generation or reservation.
    let (failed, patch) = f.operation(202, 99);
    f.store
        .admit(&failed, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    f.store
        .complete_preinstall(
            &failed,
            &f.pins(),
            || Some(10),
            || Ok(true),
            |_| Err(crate::manage_patch::PatchError::Invalid("test")),
        )
        .unwrap();
    assert_eq!(observe(&f).unwrap(), 3);
    // Historical Git queued custody is independent of the patch queue.
    {
        let state = f.authority.0.lock().unwrap();
        // Storage-only legacy queue projection, not historical Git admission.
        state.db.execute_batch("CREATE TABLE proto_git_operations(peer TEXT,target TEXT,operation_id TEXT,digest TEXT,receipt TEXT,audit_id INTEGER);").unwrap();
        state
            .db
            .execute(
                "INSERT INTO proto_git_operations VALUES(?1,?2,?3,'digest',?4,1)",
                params![
                    f.pins().hub.to_string(),
                    f.coglet,
                    "dd".repeat(16),
                    json!({"state":"queued"}).to_string()
                ],
            )
            .unwrap();
    }
    assert!(matches!(observe(&f), Err(StoreError::Conflict)));
}

#[test]
fn installed_basis_rechecks_clock_and_exact_reader_before_disclosure() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    let scope = reader(&f);
    for samples in [[10, 1000], [10, 9]] {
        let calls = Cell::new(0);
        let result = f.store.with_installed_basis(
            BasisReader {
                peer: f.pins().hub,
                target: &f.coglet,
                scope: &scope,
            },
            &f.pins(),
            || {
                let n = calls.get();
                calls.set(n + 1);
                Some(samples[n.min(1)])
            },
            |_, _, _| Ok("must not disclose"),
        );
        assert!(matches!(
            result,
            Err(StoreError::Authority(AuthorityError::PermissionDenied))
        ));
        assert_eq!(calls.get(), 2);
    }
    for scope in [
        Scope {
            actor: "unprovisioned".into(),
            ticket: None,
        },
        Scope {
            actor: scope.actor.clone(),
            ticket: Some("aa".repeat(16)),
        },
    ] {
        assert!(
            f.store
                .with_installed_basis(
                    BasisReader {
                        peer: f.pins().hub,
                        target: &f.coglet,
                        scope: &scope
                    },
                    &f.pins(),
                    || Some(10),
                    |_, _, _| -> std::result::Result<(), StoreError> {
                        panic!("unauthorized observation")
                    },
                )
                .is_err()
        );
    }
    for kind in 0..3 {
        let mut pins = f.pins();
        match kind {
            0 => pins.device = iroh::SecretKey::from_bytes(&[88; 32]).public(),
            1 => pins.grant_generation += 1,
            _ => pins.delegation_generation += 1,
        }
        assert!(
            f.store
                .with_installed_basis(
                    BasisReader {
                        peer: f.pins().hub,
                        target: &f.coglet,
                        scope: &scope
                    },
                    &pins,
                    || Some(10),
                    |_, _, _| -> std::result::Result<(), StoreError> {
                        panic!("wrong pins observed")
                    },
                )
                .is_err()
        );
    }
    assert_eq!(observe(&f).unwrap(), 0);
    f.authority.revoke_peer(f.pins().hub).unwrap();
    assert!(observe(&f).is_err());
}

#[test]
fn installed_basis_corrupt_floor_fails_before_observation_and_reopens_read_only() {
    let dir = std::env::temp_dir().join(format!(
        "basis-{}-{}",
        std::process::id(),
        iroh::SecretKey::generate().public()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("authority.sqlite");
    let f = Fixture::new(&path);
    let (op, patch) = f.operation(203, u64::MAX);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    f.store
        .complete_preinstall(&op, &f.pins(), || Some(10), || Ok(true), |_| Ok(()))
        .unwrap();
    assert_eq!(observe(&f).unwrap(), u64::MAX);
    let before = {
        let state = f.authority.0.lock().unwrap();
        state
            .db
            .query_row("SELECT count(*) FROM proto_patch_operations", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
    };
    let scope = reader(&f);
    let reopened = PatchStore::new(Authority::open(&path).unwrap()).unwrap();
    let high = reopened
        .with_installed_basis(
            BasisReader {
                peer: f.pins().hub,
                target: &f.coglet,
                scope: &scope,
            },
            &f.pins(),
            || Some(10),
            |high, _, _| Ok(high),
        )
        .unwrap();
    assert_eq!(high, u64::MAX);
    {
        let state = f.authority.0.lock().unwrap();
        assert_eq!(
            state
                .db
                .query_row("SELECT count(*) FROM proto_patch_operations", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            before
        );
        state
            .db
            .execute("DELETE FROM proto_patch_watermarks", [])
            .unwrap();
        state
            .db
            .execute("UPDATE proto_patch_staging SET generation='1'", [])
            .unwrap();
    }
    assert!(matches!(observe(&f), Err(StoreError::Storage)));
    drop(reopened);
    drop(f);
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn installed_basis_holds_sql_writer_across_observation() {
    let dir = std::env::temp_dir().join(format!(
        "basis-writer-{}-{}",
        std::process::id(),
        iroh::SecretKey::generate().public()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("authority.sqlite");
    let f = Fixture::new(&path);
    let mut other = rusqlite::Connection::open(&path).unwrap();
    crate::sqlite::busy_timeout(&other, Duration::ZERO).unwrap();
    let scope = reader(&f);
    let result = f.store.with_installed_basis(
        BasisReader { peer: f.pins().hub, target: &f.coglet, scope: &scope },
        &f.pins(), || Some(10), |high, gate, _verify| {
            let refusal = match other.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) {
                Err(error) => error,
                Ok(_) => panic!("independent writer must wait"),
            };
            assert!(matches!(refusal, rusqlite::Error::SqliteFailure(e, _) if e.code == rusqlite::ErrorCode::DatabaseBusy));
            gate()?;
            Ok(high)
        },
    ).unwrap();
    assert_eq!(result, 0);
    // The writer is released, and the observation retained no mutation receipt.
    other
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(
        other
            .query_row("SELECT count(*) FROM proto_patch_operations", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(other);
    drop(f);
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn installed_basis_crosschecks_original_applied_operation_not_reader_scope() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    let (op, patch) = f.operation(204, 1);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    let receipt = f
        .store
        .complete_preinstall(&op, &f.pins(), || Some(10), || Ok(true), |_| Ok(()))
        .unwrap();
    // This is a SQL witness fixture, not runtime attestation or code activation.
    let claim = json!({"router":f.pins().hub.to_string(),"target":f.coglet,
        "generation":1,"commit":patch.value()["revision"],"receipt":receipt,
        "boundary":{"kind":"code"},"code":{"operation_id":op.request()["correlation_id"],"intent":op.intent(),
        "signed_ref":null,"patch":patch.value(),"scope":{"actor":op.request()["context"]["actor"],"ticket":null,"method":"manage.patch"}}});
    let current = Scope {
        actor: format!("hub:{}", iroh::SecretKey::from_bytes(&[99; 32]).public()),
        ticket: Some("ae".repeat(16)),
    };
    f.authority
        .provision_scope(
            f.pins().hub,
            &current,
            &Grant {
                method: "manage.patch".into(),
                target: Some(f.coglet.clone()),
                expires: 1000,
                generation: 7,
            },
        )
        .unwrap();
    let run = |claim: &Value| {
        f.store.with_installed_basis(
            BasisReader {
                peer: f.pins().hub,
                target: &f.coglet,
                scope: &current,
            },
            &f.pins(),
            || Some(10),
            |_, gate, verify| {
                verify(claim)?;
                gate()?;
                Ok(())
            },
        )
    };
    run(&claim).unwrap();
    for (pointer, value) in [
        ("/code/operation_id", json!("fe".repeat(16))),
        ("/code/intent", json!("00".repeat(32))),
        ("/code/scope/actor", json!(current.actor)),
        ("/code/scope/ticket", json!(current.ticket)),
        ("/code/scope/method", json!("hub.install")),
        ("/code/patch/generation", json!(2)),
        ("/generation", json!(2)),
        ("/receipt/operation_id", json!("fe".repeat(16))),
        ("/boundary/kind", json!("unknown")),
    ] {
        let mut bad = claim.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(run(&bad).is_err(), "accepted altered {pointer}");
    }
}
