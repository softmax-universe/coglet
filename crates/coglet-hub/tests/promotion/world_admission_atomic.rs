//! Admission storage faults after authentic compiled-world evaluation. Retrying
//! an uncommitted request is NOT rerunning or requalifying a failed candidate.
use super::*;
use coglet_hub::build::operator::OperatorAuthority;

pub(super) fn custody(db: &rusqlite::Connection) -> Vec<(String, Vec<Vec<String>>)> {
    // Include complete contents, not counts: a failed transaction must not alter
    // a previous receipt, evaluation, proposal, allocation or live state either.
    let mut tables = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap();
    let tables: Vec<String> = tables
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    tables
        .into_iter()
        .map(|table| {
            // WITHOUT ROWID custody tables must not silently disappear from proof.
            // Quote the engine's own identifiers and canonicalize complete typed rows
            // in memory, without relying on a rowid or any table-specific key shape.
            let quoted = table.replace('"', "\"\"");
            let mut query = db.prepare(&format!("SELECT * FROM \"{quoted}\"")).unwrap();
            let columns = query.column_count();
            let mut rows: Vec<Vec<String>> = query
                .query_map([], |row| {
                    (0..columns)
                        .map(|i| Ok(format!("{:?}", row.get_ref(i)?)))
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap()
                .map(Result::unwrap)
                .collect();
            rows.sort();
            (table, rows)
        })
        .collect()
}

#[test]
fn custody_snapshot_includes_without_rowid_and_exact_values() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE ordinary(x); INSERT INTO ordinary VALUES(NULL),(7),('7'),(X'37');
        CREATE TABLE retained(id TEXT PRIMARY KEY, body BLOB) WITHOUT ROWID;
        INSERT INTO retained VALUES('b',X'00'),('a',X'01');",
    )
    .unwrap();
    let original = custody(&db);
    assert_eq!(original.len(), 2);
    assert_eq!(original[0].1.len(), 4);
    db.execute_batch("UPDATE retained SET body=X'02' WHERE id='b'")
        .unwrap();
    assert_ne!(
        custody(&db),
        original,
        "equal counts do not conceal changed custody"
    );
    db.execute_batch(
        "UPDATE retained SET body=X'00' WHERE id='b';
        DELETE FROM ordinary; INSERT INTO ordinary VALUES(X'37'),('7'),(7),(NULL);",
    )
    .unwrap();
    assert_eq!(
        custody(&db),
        original,
        "physical row order is not custody identity"
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn prove(
    kernel: &Kernel,
    root: &Path,
    handler: &DeviceHandler,
    target: &str,
    reader: &Scope,
    original: &Value,
    caller: &PromotionCaller,
    proposal: &Value,
    authority: Arc<OperatorAuthority>,
    evidence_label: &str,
) {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let evaluations: i64 = db
        .query_row(
            "SELECT count(*) FROM optimizer_native_evaluations_v1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        evaluations, 1,
        "one burned compiled-world evaluation; no retry to green"
    );
    let before = custody(&db);
    let request = coglet_proto::wire::encode(proposal).unwrap();
    let mut faults = Vec::new();
    for (name, expected, trigger) in [
        (
            "audit_abort",
            Some("native admission audit fault"),
            "CREATE TRIGGER native_admission_fault BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.operation')='propose' BEGIN SELECT RAISE(ABORT,'native admission audit fault'); END;",
        ),
        (
            "audit_ignore",
            None,
            "CREATE TRIGGER native_admission_fault BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.operation')='propose' BEGIN SELECT RAISE(IGNORE); END;",
        ),
        (
            "receipt_abort",
            Some("native admission receipt fault"),
            "CREATE TRIGGER native_admission_fault BEFORE INSERT ON promotion_receipts BEGIN SELECT RAISE(ABORT,'native admission receipt fault'); END;",
        ),
    ] {
        db.execute_batch(trigger).unwrap();
        let error = kernel
            .promotion_request(caller.clone(), request.clone(), authority.clone())
            .await
            .unwrap_err();
        let diagnostic = format!("{error:?}");
        match (expected, error) {
            (
                Some(expected),
                coglet_hub::Error::Storage(rusqlite::Error::SqliteFailure(_, Some(actual))),
            ) => assert_eq!(actual, expected),
            (None, coglet_hub::Error::Unavailable) => {}
            (expected, error) => {
                panic!("admission writer fault not reached: {expected:?}, {error:?}")
            }
        }
        assert_eq!(
            custody(&db),
            before,
            "{name}: all admission/evidence custody rolled back"
        );
        assert_eq!(
            handler
                .installed_patch_basis(target, reader)
                .await
                .unwrap()
                .applied(),
            original,
            "{name}: storage failure cannot move the actual native receiver"
        );
        // Reopening the sole Store must see the same rollback, not an uncommitted
        // decision from the failed writer connection's cache.
        let reopened = Store::open(root.join("kernel.db")).unwrap();
        drop(reopened);
        let reopened = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
        assert_eq!(custody(&reopened), before);
        db.execute_batch("DROP TRIGGER native_admission_fault")
            .unwrap();
        faults.push(
            json!({"fault":name,"error":diagnostic,"custody_unchanged":true,
            "native_applied_unchanged":true,"reopened_store_unchanged":true}),
        );
    }
    if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let directory = std::path::PathBuf::from(evidence).join(evidence_label);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("admission-atomic.json"), serde_json::to_vec(&json!({
            "request":proposal,"faults":faults,"candidate_evaluations":evaluations,
            "limitation":"proposal storage transaction rollback and connection reopen only; not process crash, promote allocation rollback or receiver dispatch"})).unwrap()).unwrap();
    }
    eprintln!(
        "native {evidence_label} admission: audit abort/ignore and receipt abort roll back all retained custody; no reevaluation or receiver movement"
    );
}
