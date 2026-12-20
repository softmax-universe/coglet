//! Same-Store topology fault controls. The enrollment and browser responses are
//! test fixtures; no installed owner/native enrollment/provider acceptance claim.
use super::*;

pub(super) fn pin_storage(
    store: &mut Store,
    path: &Path,
    household: &str,
    a: &Witness,
    b: &Witness,
    reg: &coglet_runtime::browser_work::BrowserRegistration,
) {
    let db = rusqlite::Connection::open(path).unwrap();
    for table in [
        "work_router_links",
        "work_browser_bindings",
        "work_browser_local_pairs",
        "audit",
    ] {
        for effect in ["IGNORE", "ABORT,'fixture local pin storage'"] {
            db.execute_batch(&format!("CREATE TRIGGER local_pin_fault BEFORE INSERT ON {table} BEGIN SELECT RAISE({effect}); END;")).unwrap();
            assert!(
                store
                    .work_browser_pin_local_pair(household, a, b, reg, &clock(110))
                    .is_err(),
                "{table}/{effect}"
            );
            db.execute_batch("DROP TRIGGER local_pin_fault").unwrap();
            for t in [
                "work_router_links",
                "work_browser_bindings",
                "work_browser_local_pairs",
            ] {
                let count: i64 = db
                    .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
                    .unwrap();
                assert_eq!(count, 0, "partial pin survived {table}/{effect}: {t}");
            }
        }
    }
}

pub(super) fn request_storage(store: &mut Store, path: &Path, a: &Witness, id: &str) {
    let db = rusqlite::Connection::open(path).unwrap();
    for (table, operation, condition) in [
        ("work_browser_origin_pins", "INSERT", ""),
        ("work_browser_items", "INSERT", "WHEN NEW.role='executor'"),
        ("work_router_items", "INSERT", "WHEN NEW.role='executor'"),
        (
            "work_router_items",
            "UPDATE",
            "WHEN NEW.role='origin' AND NEW.attempted=1",
        ),
        ("audit", "INSERT", ""),
    ] {
        for effect in ["IGNORE", "ABORT,'fixture local request storage'"] {
            db.execute_batch(&format!("CREATE TRIGGER local_request_fault BEFORE {operation} ON {table} {condition} BEGIN SELECT RAISE({effect}); END;")).unwrap();
            assert!(
                store.work_browser_local_admit(a, id, &clock(110)).is_err(),
                "{table}/{effect}"
            );
            db.execute_batch("DROP TRIGGER local_request_fault")
                .unwrap();
            assert_eq!(
                store.work_router_state(WorkRole::Executor, id).unwrap(),
                None
            );
            let attempted: bool = db
                .query_row(
                    "SELECT attempted FROM work_router_items WHERE role='origin' AND request=?1",
                    [id],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(
                !attempted,
                "partial origin attempted survived {table}/{effect}"
            );
            for table in ["work_browser_origin_pins", "work_browser_items"] {
                let count: i64 = db
                    .query_row(
                        &format!(
                            "SELECT COUNT(*) FROM {table} WHERE {}request=?1",
                            if table == "work_browser_items" {
                                "role='executor' AND "
                            } else {
                                ""
                            }
                        ),
                        [id],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(count, 0, "partial request pin survived");
            }
        }
    }
}

pub(super) fn report_storage(
    store: &mut Store,
    path: &Path,
    a: &Witness,
    id: &str,
    mut observe: impl FnMut() -> coglet_hub::Result<(
        WorkClock,
        coglet_runtime::browser_work::BrowserExecutionReadiness,
    )>,
) {
    let db = rusqlite::Connection::open(path).unwrap();
    for (table, operation, condition) in [
        (
            "work_router_items",
            "UPDATE",
            "WHEN NEW.role='origin' AND NEW.terminal IS NOT NULL",
        ),
        ("audit", "INSERT", ""),
    ] {
        for effect in ["IGNORE", "ABORT,'fixture local report storage'"] {
            db.execute_batch(&format!("CREATE TRIGGER local_report_fault BEFORE {operation} ON {table} {condition} BEGIN SELECT RAISE({effect}); END;")).unwrap();
            assert!(
                store
                    .work_browser_local_report(a, id, &mut observe)
                    .is_err(),
                "{table}/{effect}"
            );
            db.execute_batch("DROP TRIGGER local_report_fault").unwrap();
            let absent:bool=db.query_row("SELECT terminal IS NULL FROM work_router_items WHERE role='origin' AND request=?1",[id],|r|r.get(0)).unwrap();
            assert!(absent, "partial local terminal survived {table}/{effect}");
        }
    }
}
