//! Sole-Store retention controls, not compiled guest/private-serving proof.
use super::*;
fn count(db: &rusqlite::Connection) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM work_memory_delivery_results_v1",
        [],
        |r| r.get(0),
    )
    .unwrap()
}
pub(super) fn exercise(env: &Env, case: &Case, fence: CompletedWorkInboxFence, mode: &str) {
    let mut value = fence.pin.message.clone();
    value["index"] = json!(7);
    let mut line = serde_json::to_vec(&value).unwrap();
    line.push(b'\n');
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let db = rusqlite::Connection::open(&env.b.path).unwrap();
    crate::sqlite::busy_timeout(&db, Duration::ZERO).unwrap();
    match mode {
        "retain_revoke" | "retain_absent_revoke" => {
            // A transport's decoded Ready result exists, but a different Store
            // connection revokes before retention. No callback/check lease wins.
            env.b()
                .memory_revoke_grant(&case.grant(), 2, Some(100))
                .unwrap();
            assert!(
                fence
                    .retain_line(
                        if mode == "retain_revoke" {
                            Some(&line)
                        } else {
                            None
                        },
                        deadline
                    )
                    .is_err()
            );
            assert_eq!(count(&db), 0);
        }
        "retain_audit" | "retain_audit_ignore" | "retain_insert_ignore" => {
            let sql = match mode {
                "retain_audit" => {
                    "CREATE TRIGGER fail_retention BEFORE INSERT ON audit WHEN NEW.record LIKE '%work.memory.delivery.result%' BEGIN SELECT RAISE(ABORT,'failure'); END;"
                }
                "retain_audit_ignore" => {
                    "CREATE TRIGGER fail_retention BEFORE INSERT ON audit WHEN NEW.record LIKE '%work.memory.delivery.result%' BEGIN SELECT RAISE(IGNORE); END;"
                }
                _ => {
                    "CREATE TRIGGER fail_retention BEFORE INSERT ON work_memory_delivery_results_v1 BEGIN SELECT RAISE(IGNORE); END;"
                }
            };
            db.execute_batch(sql).unwrap();
            assert!(fence.retain_line(Some(&line), deadline).is_err());
            assert_eq!(
                count(&db),
                0,
                "audit/required insert failure rolls back bytes"
            );
        }
        "retain_blocked_revoke" => {
            // Hold an independent writer until a different retention thread is
            // known to have entered its Store connection's SQLite busy handler.
            // No timed sleep is used as proof of Pending/lock contention.
            static WAITING: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            WAITING.store(false, std::sync::atomic::Ordering::SeqCst);
            fence
                .owner
                .lock()
                .unwrap()
                .store
                .db
                .busy_handler(Some(|_| {
                    WAITING.store(true, std::sync::atomic::Ordering::SeqCst);
                    std::thread::yield_now();
                    true
                }))
                .unwrap();
            db.execute_batch("BEGIN IMMEDIATE;").unwrap();
            let worker = std::thread::spawn(move || fence.retain_line(Some(&line), deadline));
            let until = std::time::Instant::now() + Duration::from_secs(5);
            while !WAITING.load(std::sync::atomic::Ordering::SeqCst) {
                assert!(
                    std::time::Instant::now() < until,
                    "retention must wait on actual writer"
                );
                std::thread::yield_now();
            }
            db.execute(
                "UPDATE work_router_items SET cancel=1 WHERE role='executor'",
                [],
            )
            .unwrap();
            db.execute_batch("COMMIT;").unwrap();
            assert!(worker.join().unwrap().is_err());
            assert_eq!(count(&db), 0);
        }
        "retain_serialize" => {
            // During the final clock sample, the retention writer is held.
            // An independent writer cannot commit revoke ahead of retention.
            let mut fence = fence;
            let path = env.b.path.clone();
            let observed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let seen = observed.clone();
            fence.clock = Box::new(move || {
                let other = rusqlite::Connection::open(&path).unwrap();
                crate::sqlite::busy_timeout(&other, Duration::ZERO).unwrap();
                assert!(other.execute_batch("BEGIN IMMEDIATE;").is_err());
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                adapter::AdapterNow {
                    adapter_us: Some(100),
                    work: NOW,
                }
            });
            fence.retain_line(Some(&line), deadline).unwrap();
            assert!(observed.load(std::sync::atomic::Ordering::SeqCst) >= 4);
            assert_eq!(count(&db), 1);
            db.execute_batch("BEGIN IMMEDIATE; COMMIT;").unwrap();
        }
        "retain_absent" => {
            fence.retain_line(None, deadline).unwrap();
            assert_eq!(count(&db), 0, "absence never fabricates durable completion");
            fence.retain_line(Some(&line), deadline).unwrap();
            assert_eq!(count(&db), 1);
            assert!(
                fence.retain_line(None, deadline).is_err(),
                "cannot contradict retained positive with absence"
            );
        }
        "retain_expiry" => {
            let mut fence = fence;
            let calls = std::sync::atomic::AtomicUsize::new(0);
            fence.clock = Box::new(move || {
                let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                adapter::AdapterNow {
                    adapter_us: Some(100),
                    work: WorkClock {
                        unix_s: Some(if n >= 3 { 1000 } else { 100 }),
                        logical_us: Some(100),
                    },
                }
            });
            assert!(fence.retain_line(Some(&line), deadline).is_err());
            assert_eq!(
                count(&db),
                0,
                "post-insert clock expiry rolls back bytes and audit"
            );
        }
        "retain_positive" => {
            fence.retain_line(Some(&line), deadline).unwrap();
            fence.retain_line(Some(&line), deadline).unwrap();
            let stored: Vec<u8> = db
                .query_row(
                    "SELECT line FROM work_memory_delivery_results_v1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(stored, line);
            let audits: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM audit WHERE record LIKE '%work.memory.delivery.result%'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(
                audits, 1,
                "same-id retry does not add another retention audit"
            );
            for sql in [
                "UPDATE work_memory_delivery_results_v1 SET line=x'01'",
                "DELETE FROM work_memory_delivery_results_v1",
                "INSERT OR REPLACE INTO work_memory_delivery_results_v1 SELECT request,x'01' FROM work_memory_delivery_results_v1",
            ] {
                assert!(db.execute_batch(sql).is_err(), "{sql}");
            }
            value["index"] = json!(8);
            let mut changed = serde_json::to_vec(&value).unwrap();
            changed.push(b'\n');
            assert!(
                fence.retain_line(Some(&changed), deadline).is_err(),
                "receiver allocated index cannot change on retry"
            );
            assert_eq!(count(&db), 1);
        }
        _ => panic!("unknown retention control {mode}"),
    }
}
