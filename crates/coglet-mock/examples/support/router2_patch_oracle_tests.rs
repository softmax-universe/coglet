use super::*;
use rusqlite::params;

fn fixture() -> (tempfile::TempDir, Value) {
    let root = tempfile::tempdir().unwrap();
    let expected: Value = serde_json::from_str(include_str!(
        "router2-patch-inputs/patch-staging-retry.json"
    ))
    .unwrap();
    let expected = super::super::fixture::expand(expected).unwrap();
    let db = Connection::open(root.path().join("state.db")).unwrap();
    // Observation controls do not call Authority/PatchStore or reuse its schema.
    db.execute_batch("CREATE TABLE proto_patch_operations(peer,operation_id,target,digest,request,patch,grant_generation,delegation_generation,device,receipt);
    CREATE TABLE proto_patch_audit(peer,operation_id,target,digest,actor,ticket,generation,revision,outcome,completed_at);
    CREATE TABLE proto_patch_watermarks(hub,target,generation);
    CREATE TABLE proto_patch_staging(hub,target,generation,revision,files,operation_id);
    CREATE TABLE proto_scopes(peer,actor,ticket,method,target,expires,generation);
    CREATE TABLE proto_patch_cancellations(operation_id);").unwrap();
    for scope in expected["scopes"].as_array().unwrap() {
        db.execute(
            "INSERT INTO proto_scopes VALUES(?,?,?,?,?,?,?)",
            params![
                scope["peer"].as_str(),
                scope["actor"].as_str(),
                scope["ticket"].as_str(),
                scope["method"].as_str(),
                scope["target"].as_str(),
                scope["expires"].as_str(),
                scope["generation"].as_str()
            ],
        )
        .unwrap();
    }
    let o = &expected["operation"];
    db.execute(
        "INSERT INTO proto_patch_operations VALUES(?,?,?,?,?,?,?,?,?,?)",
        params![
            o["peer"].as_str(),
            o["operation_id"].as_str(),
            o["target"].as_str(),
            o["digest"].as_str(),
            o["request"].to_string(),
            hex::decode(o["patch_hex"].as_str().unwrap()).unwrap(),
            o["grant_generation"].as_str(),
            o["delegation_generation"].as_str(),
            o["device"].as_str(),
            o["receipt"].to_string()
        ],
    )
    .unwrap();
    let a = &expected["audit"];
    db.execute(
        "INSERT INTO proto_patch_audit VALUES(?,?,?,?,?,?,?,?,?,?)",
        params![
            a["peer"].as_str(),
            a["operation_id"].as_str(),
            a["target"].as_str(),
            a["digest"].as_str(),
            a["actor"].as_str(),
            Option::<String>::None,
            a["generation"].as_str(),
            a["revision"].as_str(),
            a["outcome"].to_string(),
            a["completed_at"].as_str()
        ],
    )
    .unwrap();
    let s = &expected["staging"];
    db.execute(
        "INSERT INTO proto_patch_staging VALUES(?,?,?,?,?,?)",
        params![
            s["hub"].as_str(),
            s["target"].as_str(),
            s["generation"].as_str(),
            s["revision"].as_str(),
            s["files"].to_string(),
            s["operation_id"].as_str()
        ],
    )
    .unwrap();
    drop(db);
    (root, expected)
}

#[test]
fn committed_staging_observer_requires_exact_original_custody() {
    let (root, expected) = fixture();
    verify(&root.path().join("state.db"), &expected).unwrap();
}

#[test]
fn original_custody_observer_rejects_independent_committed_corruption() {
    for sql in [
        "DELETE FROM proto_scopes WHERE method='manage.patch'",
        "UPDATE proto_scopes SET actor='foreign'",
        "DELETE FROM proto_patch_operations",
        "INSERT INTO proto_patch_operations SELECT * FROM proto_patch_operations",
        "UPDATE proto_patch_operations SET peer='foreign'",
        "UPDATE proto_patch_operations SET operation_id='replacement'",
        "UPDATE proto_patch_operations SET target='foreign'",
        "UPDATE proto_patch_operations SET digest='wrong'",
        "UPDATE proto_patch_operations SET request='{}'",
        "UPDATE proto_patch_operations SET patch=x'00'",
        "UPDATE proto_patch_operations SET grant_generation='8'",
        "UPDATE proto_patch_operations SET delegation_generation='10'",
        "UPDATE proto_patch_operations SET device='foreign'",
        "UPDATE proto_patch_operations SET receipt='{}'",
        "UPDATE proto_patch_audit SET actor='foreign'",
        "UPDATE proto_patch_audit SET ticket='invented-ticket'",
        "UPDATE proto_patch_audit SET outcome='\"applied\"'",
        "UPDATE proto_patch_audit SET revision='wrong'",
        "UPDATE proto_patch_audit SET completed_at='1800000001'",
        "INSERT INTO proto_patch_watermarks VALUES('hub','target','6')",
        "UPDATE proto_patch_staging SET files='{}'",
        "UPDATE proto_patch_staging SET operation_id='replacement'",
        "INSERT INTO proto_patch_cancellations VALUES('new')",
    ] {
        let (root, expected) = fixture();
        let path = root.path().join("state.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(sql).unwrap();
        drop(db);
        assert!(
            verify(&path, &expected).is_err(),
            "accepted mutation: {sql}"
        );
    }
}

#[test]
fn upload_storage_observer_rejects_partial_leaks() {
    let root = tempfile::tempdir().unwrap();
    no_uploads(root.path()).unwrap();
    std::fs::write(root.path().join("partial-upload"), [1, 2, 3]).unwrap();
    assert!(no_uploads(root.path()).is_err());
}
