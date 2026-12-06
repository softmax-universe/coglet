//! Refusal oracles: real local operator, protected Builder and original stores.
use super::*;
#[path = "../../../coglet-mock/examples/support/router2_sql_snapshot.rs"]
mod sql;
pub struct Baseline {
    router: sql::Dump,
    device: sql::Dump,
    audit: Vec<Value>,
}
pub fn baseline(router: &Backend, root: &Path) -> Baseline {
    let snapshot = sql::dump(&router.state_path().join("kernel.db")).unwrap();
    assert!(snapshot["operator_operations"].is_empty());
    assert!(snapshot["operator_sagas"].is_empty());
    Baseline {
        router: snapshot,
        device: sql::dump(&root.join("device.db")).unwrap(),
        audit: Store::open(router.state_path().join("kernel.db"))
            .unwrap()
            .audit()
            .unwrap(),
    }
}
#[allow(clippy::too_many_arguments)]
pub async fn verify_refusal(
    router: &Backend,
    root: &Path,
    uid: u32,
    deploy: &Value,
    result: &Value,
    observed: &LoseAck,
    before: Baseline,
) {
    let id = deploy["operation_id"].as_str().unwrap();
    let pins: Value =
        serde_json::from_slice(&std::fs::read(root.join("publication-pins.json")).unwrap())
            .unwrap();
    let source_sha256 = hash(&std::fs::read(root.join("source/guest.wat")).unwrap());
    let source_tree_after = source_tree(&root.join("source"));
    let source_case = std::env::var(CHILD)
        .unwrap()
        .ends_with("_source_substitution");
    if source_case {
        assert_ne!(source_sha256, pins["source_sha256"]);
        assert_ne!(source_tree_after, deploy["params"]["source_tree"]);
        assert_eq!(pins["configured_output_sha256"], pins["rewritten_sha256"]);
    } else {
        assert_eq!(source_sha256, pins["source_sha256"]);
        assert_eq!(source_tree_after, deploy["params"]["source_tree"]);
        assert_ne!(pins["configured_output_sha256"], pins["rewritten_sha256"]);
    }
    for (name, field) in [
        ("fixture-original.wasm", "original_sha256"),
        ("fixture-rewritten.wasm", "rewritten_sha256"),
    ] {
        assert_eq!(hash(&std::fs::read(root.join(name)).unwrap()), pins[field]);
    }
    let error = json!({"code":"permission_denied","message":"permission_denied","retryable":false,"details":{}});
    assert_eq!(
        *result,
        json!({"version":"local-1","operation_id":id,"op":"deploy",
        "receipt":{"operation_id":id,"state":"failed","step":null,"error":error},
        "result":null,"error":null}),
        "actual operator terminal refusal"
    );
    let dbpath = router.state_path().join("kernel.db");
    let store = Store::open(&dbpath).unwrap();
    assert!(store.build_artifact(uid, id).unwrap().is_none());
    assert!(
        observed.patches.lock().unwrap().is_empty(),
        "no target patch invocation"
    );
    assert!(
        observed.receipts.lock().unwrap().is_empty(),
        "no target receipt reconciliation"
    );
    sql::identical(&before.device, &sql::dump(&root.join("device.db")).unwrap()).unwrap();
    let after = sql::dump(&dbpath).unwrap();
    let mut unchanged_before = before.router.clone();
    let mut unchanged_after = after.clone();
    // These THREE tables alone may acquire the exact rejected operation and
    // its admission/terminal audits. Sequence, artifacts, blobs, registry,
    // grants, delegation, relay, dedupe and every other table are unchanged.
    for table in ["operator_operations", "operator_sagas", "audit"] {
        unchanged_before.remove(table);
        unchanged_after.remove(table);
    }
    sql::identical(&unchanged_before, &unchanged_after).unwrap();
    let db =
        rusqlite::Connection::open_with_flags(&dbpath, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let (intent, digest, response): (Vec<u8>, String, String) = db
        .query_row(
            "SELECT intent,digest,response FROM operator_operations WHERE uid=?1 AND id=?2",
            rusqlite::params![uid, id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let mut expected_intent = deploy.clone();
    expected_intent
        .as_object_mut()
        .unwrap()
        .remove("timeout_ms");
    assert_eq!(
        intent,
        coglet_proto::wire::encode(&expected_intent).unwrap()
    );
    assert_eq!(digest, hash(&intent));
    assert_eq!(serde_json::from_str::<Value>(&response).unwrap(), *result);
    let count: i64 = db
        .query_row("SELECT count(*) FROM operator_operations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, before.router["operator_operations"].len() as i64 + 1);
    let progress: String = db
        .query_row(
            "SELECT progress FROM operator_sagas WHERE uid=?1 AND id=?2",
            rusqlite::params![uid, id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&progress).unwrap(),
        json!({"format":"manage.patch/v1",
        "actor":format!("hub:{}", SecretKey::from_bytes(&[2;32]).public()),
        "children":[],"outcomes":[],"attempted":[],"tree":"","generation":0})
    );
    let count: i64 = db
        .query_row("SELECT count(*) FROM operator_sagas", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, before.router["operator_sagas"].len() as i64 + 1);
    let audit = store.audit().unwrap();
    assert_eq!(&audit[..before.audit.len()], before.audit);
    let added = &audit[before.audit.len()..];
    assert_eq!(added.len(), 2, "no publication/signing retention audit");
    let admitted = &added[0];
    assert_eq!(admitted["method"], "operator.admit");
    assert_eq!(admitted["uid"], uid);
    assert_eq!(admitted["operation_id"], id);
    assert_eq!(admitted["op"], "deploy");
    assert_eq!(admitted["intent_sha256"], digest);
    assert_eq!(
        added[1],
        json!({"method":"operator.finish","uid":uid,"operation_id":id,
        "op":"deploy","state":"failed","step":null})
    );
    // Terminal retry remains rejection with identical public/durable custody;
    // it must not replace the original admitted bytes or retry the builder.
    std::fs::rename(root.join("source"), root.join("source-retired")).unwrap();
    std::fs::remove_file(root.join("issuer.secret")).unwrap();
    assert_eq!(call(router.state_path(), deploy).await, *result);
    sql::identical(&after, &sql::dump(&dbpath).unwrap()).unwrap();
    sql::identical(&before.device, &sql::dump(&root.join("device.db")).unwrap()).unwrap();
    assert!(observed.patches.lock().unwrap().is_empty());
    if let Some(out) = std::env::var_os("COGLET_ROUTER2_PUBLICATION_DIR") {
        let case = if std::env::var(CHILD)
            .unwrap()
            .ends_with("_source_substitution")
        {
            "protected-source-substitution"
        } else {
            "protected-output-pin-substitution"
        };
        let backend = if matches!(router, Backend::Reference(_)) {
            "reference"
        } else {
            "mock"
        };
        let out = std::path::PathBuf::from(out).join(case).join(backend);
        std::fs::create_dir_all(&out).unwrap();
        // Public diagnostic counts/hashes only; no arbitrary DB/key export.
        std::fs::write(
            out.join("refusal-oracle.json"),
            serde_json::to_vec(&json!({
                "case":case,"backend":backend,"receipt":result,"intent_sha256":digest,
                "router_tables_unchanged":unchanged_after.keys().collect::<Vec<_>>(),
                "device_tables_unchanged":before.device.keys().collect::<Vec<_>>(),
                "added_audits":added,"target_patch_calls":0,"retained_artifact":false,
                "terminal_retry_identical":true,"source_tree":deploy["params"]["source_tree"],
            "source_tree_after":source_tree_after,"source_sha256_after":source_sha256,"fixture_pins":pins
            }))
            .unwrap(),
        )
        .unwrap();
    }
}
