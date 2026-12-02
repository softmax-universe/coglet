//! Same-identity corruption controls. Local SQL damage is test-only; no reset API.
use super::*;

#[test]
fn generation_custody_missing_or_regressed_summaries_refuse_before_verification() {
    for damage in [
        "DELETE FROM proto_patch_staging",
        "UPDATE proto_patch_staging SET generation='1'",
        "UPDATE proto_patch_staging SET generation='18446744073709551616'",
        "UPDATE proto_patch_staging SET operation_id='missing'",
        "INSERT INTO proto_patch_watermarks SELECT hub,target,'99' FROM proto_patch_staging",
        "DROP TRIGGER proto_patch_audit_no_delete; DELETE FROM proto_patch_audit",
        "DROP TRIGGER proto_patch_audit_no_update; UPDATE proto_patch_audit SET generation='1'",
        "DROP TRIGGER proto_patch_completion_only; UPDATE proto_patch_operations SET receipt=json_set(receipt,'$.state','queued')",
    ] {
        let f = Fixture::new(std::path::Path::new(":memory:"));
        let (original, patch) = f.operation(191, 41);
        f.store
            .admit(&original, &patch, &f.pins(), || Some(10), || Ok(()))
            .unwrap();
        assert_eq!(
            f.store
                .complete_preinstall(&original, &f.pins(), || Some(10), || Ok(true), |_| Ok(()))
                .unwrap()["state"],
            "applied"
        );
        f.authority
            .0
            .lock()
            .unwrap()
            .db
            .execute_batch(damage)
            .unwrap();
        // Read raw bytes: deliberately corrupt receipts must not become valid
        // disclosure oracles merely for this test's unchanged-storage assertion.
        let retained: String = f
            .authority
            .0
            .lock()
            .unwrap()
            .db
            .query_row(
                "SELECT receipt FROM proto_patch_operations WHERE operation_id=?1",
                [original.request()["correlation_id"].as_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        let (next, patch) = f.operation(192, 42);
        f.store
            .admit(&next, &patch, &f.pins(), || Some(10), || Ok(()))
            .unwrap();
        let result = f.store.complete_preinstall(
            &next,
            &f.pins(),
            || Some(10),
            || Ok(true),
            |_| panic!("corrupt custody reached verifier: {damage}"),
        );
        assert!(
            matches!(result, Err(patches::StoreError::Storage)),
            "{damage}: {result:?}"
        );
        assert_eq!(
            f.store.receipt(&next, || Some(10)).unwrap().unwrap()["state"],
            "queued"
        );
        let after: String = f
            .authority
            .0
            .lock()
            .unwrap()
            .db
            .query_row(
                "SELECT receipt FROM proto_patch_operations WHERE operation_id=?1",
                [original.request()["correlation_id"].as_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(after, retained);
    }
}

#[test]
fn generation_custody_missing_schema_is_not_recreated_on_original_store_reopen() {
    for damage in [
        "DROP TABLE proto_patch_staging",
        "DROP TABLE proto_patch_watermarks",
        "DROP TABLE proto_patch_audit",
        "DROP TRIGGER proto_patch_no_delete",
        "ALTER TABLE proto_patch_watermarks RENAME TO damaged_watermarks; CREATE TABLE proto_patch_watermarks(hub TEXT,target TEXT,generation TEXT)",
    ] {
        let root = std::env::temp_dir().join(format!(
            "patch-custody-{}",
            iroh::SecretKey::generate().public()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("authority.sqlite");
        let f = Fixture::new(&path);
        let (op, patch) = f.operation(193, 41);
        f.store
            .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
            .unwrap();
        f.store
            .complete_preinstall(&op, &f.pins(), || Some(10), || Ok(true), |_| Ok(()))
            .unwrap();
        f.authority
            .0
            .lock()
            .unwrap()
            .db
            .execute_batch(damage)
            .unwrap();
        drop(f);
        let before: Vec<(String, Option<String>)> = {
            let db = Connection::open(&path).unwrap();
            db.prepare("SELECT name,sql FROM sqlite_master ORDER BY name")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .map(|row| row.unwrap())
                .collect()
        };
        assert!(
            matches!(Authority::open(&path), Err(AuthorityError::Storage)),
            "silently repaired {damage}"
        );
        let db = Connection::open(&path).unwrap();
        let after: Vec<(String, Option<String>)> = db
            .prepare("SELECT name,sql FROM sqlite_master ORDER BY name")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(before, after, "failed open mutated schema: {damage}");
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn generation_custody_reopen_detects_lost_rows_and_preserves_original_bytes() {
    for damage in [
        "DELETE FROM proto_patch_staging",
        "UPDATE proto_patch_staging SET generation='1'",
        "DROP TRIGGER proto_patch_audit_no_delete; DELETE FROM proto_patch_audit",
    ] {
        let root = std::env::temp_dir().join(format!(
            "patch-custody-rows-{}",
            iroh::SecretKey::generate().public()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("authority.sqlite");
        let f = Fixture::new(&path);
        let (op, patch) = f.operation(194, u64::MAX);
        f.store
            .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
            .unwrap();
        f.store
            .complete_preinstall(&op, &f.pins(), || Some(10), || Ok(true), |_| Ok(()))
            .unwrap();
        let saved: (String, Vec<u8>, String) = f
            .authority
            .0
            .lock()
            .unwrap()
            .db
            .query_row(
                "SELECT request,patch,receipt FROM proto_patch_operations",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        f.authority
            .0
            .lock()
            .unwrap()
            .db
            .execute_batch(damage)
            .unwrap();
        drop(f);
        assert!(
            matches!(Authority::open(&path), Err(AuthorityError::Storage)),
            "reopened corrupt lifetime: {damage}"
        );
        let db = Connection::open(&path).unwrap();
        let retained: (String, Vec<u8>, String) = db
            .query_row(
                "SELECT request,patch,receipt FROM proto_patch_operations",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(saved, retained);
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
}
