//! Faults at real Store writers, applied to the compiled-consumer composition.
//! No receipt objects are synthesized here. SQL triggers suppress/fail the actual
//! persistence calls; expected state is read through a separate Store connection.
use super::*;

fn counts(db: &rusqlite::Connection) -> Vec<i64> {
    ["work_browser_receipts", "work_browser_operations", "audit"]
        .iter()
        .map(|table| {
            db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        })
        .collect()
}

pub(super) fn joined_writes(
    store: &mut Store,
    path: &Path,
    witness: &Witness,
    evidence: &coglet_runtime::browser_work::BrowserJoinedEvidence,
) {
    let db = rusqlite::Connection::open(path).unwrap();
    let before = counts(&db);
    for table in ["work_browser_receipts", "work_browser_operations", "audit"] {
        for failure in ["IGNORE", "ABORT,'injected persistence failure'"] {
            db.execute_batch(&format!("CREATE TRIGGER fail_join BEFORE INSERT ON {table} BEGIN SELECT RAISE({failure}); END;")).unwrap();
            assert!(
                store
                    .work_browser_retain_joined(WorkRole::Executor, witness, evidence, &clock(200))
                    .is_err(),
                "{table}/{failure}"
            );
            assert_eq!(
                counts(&db),
                before,
                "joined receipt, operations and audit roll back atomically"
            );
            db.execute_batch("DROP TRIGGER fail_join").unwrap();
            *store = Store::open(path).unwrap();
            assert_eq!(
                counts(&db),
                before,
                "restart cannot manufacture the missing join"
            );
        }
    }
}

pub(super) fn terminal_writes(
    store: &mut Store,
    path: &Path,
    witness: &Witness,
    report: &Value,
    mut observe: impl FnMut() -> coglet_hub::Result<(
        WorkClock,
        coglet_runtime::browser_work::BrowserExecutionReadiness,
    )>,
) {
    let db = rusqlite::Connection::open(path).unwrap();
    let before = counts(&db);
    for (operation, table, condition) in [
        (
            "UPDATE",
            "work_router_items",
            "WHEN NEW.terminal IS NOT NULL AND OLD.terminal IS NULL",
        ),
        ("INSERT", "audit", ""),
    ] {
        for failure in ["IGNORE", "ABORT,'injected persistence failure'"] {
            db.execute_batch(&format!("CREATE TRIGGER fail_terminal BEFORE {operation} ON {table} {condition} BEGIN SELECT RAISE({failure}); END;")).unwrap();
            assert!(
                store
                    .work_browser_complete(witness, report, &mut observe)
                    .is_err(),
                "{table}/{failure}"
            );
            assert_eq!(
                counts(&db),
                before,
                "failed terminal writes must not append audit"
            );
            let state: (String, bool, bool) = db.query_row("SELECT state,terminal IS NOT NULL,body IS NOT NULL FROM work_router_items WHERE role='executor' AND request=?1", [report["request"].as_str().unwrap()], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
            assert_eq!(
                state,
                ("assigned".into(), false, true),
                "no success or body compaction before receipt+audit"
            );
            db.execute_batch("DROP TRIGGER fail_terminal").unwrap();
            *store = Store::open(path).unwrap();
        }
    }
}

pub(super) fn terminal(db: &rusqlite::Connection, role: &str, id: &str) -> Value {
    let body: String = db
        .query_row(
            "SELECT terminal FROM work_router_items WHERE role=?1 AND request=?2",
            rusqlite::params![role, id],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&body).unwrap()
}
