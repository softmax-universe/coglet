//! Store/process ownership tests, not native browser enrollment or L4 proof.
use super::*;
use rusqlite::Connection;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::process::{Child, Command, Stdio};
use std::time::Instant;

fn root() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    d
}
fn owner() -> String {
    format!("coglet:{}", "a".repeat(64))
}
fn executor() -> String {
    format!("coglet:{}", "b".repeat(64))
}
fn household() -> String {
    "1".repeat(32)
}

#[test]
fn original_driver_keeps_pending_and_partial_publication_until_complete() {
    let mut polls = 0;
    let mut waits = 0;
    finish_publication(
        Instant::now() + Duration::from_secs(1),
        || {
            polls += 1;
            Ok(match polls {
                1 => Poll::Pending,
                2 => Poll::Ready(Ok(false)),
                3 => Poll::Ready(Ok(true)),
                _ => panic!("completed cursor must never be polled again"),
            })
        },
        |timeout| {
            assert!(timeout <= Duration::from_millis(1));
            waits += 1;
            Ok(true)
        },
    )
    .unwrap();
    assert_eq!((polls, waits), (3, 2));
}

#[test]
fn original_driver_rechecks_authority_after_pending_readiness() {
    let mut polls = 0;
    let mut waits = 0;
    let result = finish_publication(
        Instant::now() + Duration::from_secs(1),
        || {
            polls += 1;
            if polls == 1 {
                Ok(Poll::Pending)
            } else {
                Err(Error::Denied)
            }
        },
        |_| {
            waits += 1;
            Ok(true)
        },
    );
    assert!(matches!(result, Err(Error::Denied)));
    assert_eq!((polls, waits), (2, 1));
}

#[test]
fn original_driver_expiry_never_polls_or_acknowledges_a_cursor() {
    assert!(matches!(
        finish_publication(
            Instant::now(),
            || panic!("expired cursor must not write"),
            |_| panic!("expired cursor must not wait")
        ),
        Err(Error::DeadlineExceeded)
    ));
}

#[test]
fn original_driver_write_and_readiness_failure_are_not_terminals() {
    for write_failure in [true, false] {
        let mut polls = 0;
        let result = finish_publication(
            Instant::now() + Duration::from_secs(1),
            || {
                polls += 1;
                Ok(if write_failure {
                    Poll::Ready(Err(std::io::Error::other("fixture write failure")))
                } else {
                    Poll::Pending
                })
            },
            |_| Err(std::io::Error::other("fixture readiness failure")),
        );
        assert!(matches!(result, Err(Error::Unavailable)));
        assert_eq!(polls, 1);
    }
}

#[test]
fn original_driver_does_not_renew_a_pending_publication_budget() {
    let until = Instant::now() + Duration::from_millis(5);
    let result = finish_publication(
        until,
        || Ok(Poll::Pending),
        |timeout| {
            std::thread::sleep(timeout);
            Ok(false)
        },
    );
    assert!(matches!(result, Err(Error::DeadlineExceeded)));
    assert!(Instant::now() >= until);
}

fn begin(root: &std::path::Path, lock: &StateLock) -> Lifetime {
    Lifetime::begin(
        Store::open(root.join("kernel.db")).unwrap(),
        lock,
        &owner(),
        &executor(),
        &household(),
    )
    .unwrap()
}

fn seed(store: &mut Store) {
    // Explicit trusted SQL fixture. It cannot mint a production registration,
    // consent, native receipt or an authenticated receiving runtime.
    let mut o: crate::work_router::WorkLink = serde_json::from_value(json!({"role":"Origin","household":household(),
        "local_router":"hub:fixture","remote_router":"hub:fixture","origin":owner(),"owner":owner(),
        "executor":executor(),"send_actor":"fixture","send_ticket":null,"recv_actor":"fixture",
        "recv_ticket":null,"private":null,"clock_offset":0,
        "witness":{"hub":"fixture","device":"device","target":owner(),"actor":"fixture","ticket":null,
        "method":"hub.inbox","generation":1,"expires":1000,"delegation_generation":1}})).unwrap();
    for (house, prefix) in [(household(), "selected"), ("2".repeat(32), "foreign")] {
        o.household = house;
        let mut e = o.clone();
        e.role = crate::work_router::WorkRole::Executor;
        e.witness.target = executor();
        for (id, role, link) in [
            (format!("{prefix}-o"), "origin", &o),
            (format!("{prefix}-e"), "executor", &e),
        ] {
            store
                .db
                .execute(
                    "INSERT INTO work_router_links VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'fixture',1)",
                    params![
                        id,
                        role,
                        link.household,
                        link.local_router,
                        link.remote_router,
                        link.origin,
                        link.owner,
                        link.executor,
                        serde_json::to_string(link).unwrap()
                    ],
                )
                .unwrap();
        }
        store
            .db
            .execute(
                "INSERT INTO work_browser_local_pairs VALUES(?1,?2)",
                params![format!("{prefix}-o"), format!("{prefix}-e")],
            )
            .unwrap();
        for role in ["origin", "executor"] {
            for (i, state, attempted) in
                [(1, "admitted", 0), (2, "assigned", 1), (3, "terminal", 1)]
            {
                let request = format!("{i:032x}");
                // Distinct IDs for foreign scope: request IDs are global per role.
                let request = if prefix == "foreign" {
                    format!("{:032x}", i + 10)
                } else {
                    request
                };
                let body = json!({"request":request,"owner":owner(),"executor":executor(),"turn":"2".repeat(32),
                    "call":"3".repeat(32),"epoch":1,"deadline":100,"kind":"do","app":"browser","text":"PRIVATE_CANARY"});
                let terminal = (i==3).then(|| json!({"request":request,"owner":owner(),"executor":executor(),"turn":"2".repeat(32),
                    "call":"3".repeat(32),"epoch":1,"deadline":100,"status":"succeeded","summary":"","error":null}).to_string());
                store.db.execute("INSERT INTO work_router_items(role,request,link,digest,body,state,witness_digest,deadline,local_deadline,attempted,terminal)
                    VALUES(?1,?2,?3,'original-digest',?4,?5,'fixture','100','100',?6,?7)",
                    params![role,request,format!("{prefix}-{}",if role=="origin" {"o"} else {"e"}),body.to_string(),state,attempted,terminal]).unwrap();
            }
        }
    }
}
fn verify_recovered(db: &Connection) {
    for role in ["origin", "executor"] {
        for i in 1..=3 {
            let (cancel,terminal,body,digest):(i64,String,Option<String>,String) = db.query_row(
                "SELECT cancel,terminal,body,digest FROM work_router_items WHERE role=?1 AND request=?2",
                params![role,format!("{i:032x}")],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
            assert_eq!(cancel, 1);
            assert_eq!(digest, "original-digest");
            let t: Value = serde_json::from_str(&terminal).unwrap();
            if i == 3 {
                assert_eq!(t["status"], "succeeded");
            } else {
                assert_eq!(t["status"], "failed");
                assert_eq!(t["summary"], "");
                assert_eq!(t["error"]["code"], "unavailable");
                assert_eq!(t["error"]["retryable"], false);
                assert_eq!(t["error"]["details"]["effect"], "unknown");
                assert!(body.is_none());
                assert!(!terminal.contains("PRIVATE_CANARY"));
            }
        }
    }
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM work_router_items WHERE link LIKE 'foreign-%' AND cancel=0",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        6
    );
}
#[test]
fn supervisor_same_process_and_foreign_root_refused() {
    let r = root();
    let lock = StateLock::acquire(r.path()).unwrap();
    let a = begin(r.path(), &lock);
    assert!(
        Lifetime::begin(
            Store::open(r.path().join("kernel.db")).unwrap(),
            &lock,
            &owner(),
            &executor(),
            &household()
        )
        .is_err()
    );
    assert!(StateLock::acquire(r.path()).is_err());
    let foreign = root();
    let db = Store::open(foreign.path().join("kernel.db")).unwrap();
    assert!(Lifetime::begin(db, &lock, &owner(), &executor(), &household()).is_err());
    drop(a);
    let b = begin(r.path(), &lock);
    assert_eq!(b.generation, 2);
}
#[test]
fn supervisor_retirement_is_atomic_and_retryable_after_audit_failure() {
    let r = root();
    let lock = StateLock::acquire(r.path()).unwrap();
    let mut a = begin(r.path(), &lock);
    seed(&mut a.store);
    a.running().unwrap();
    a.store.db.execute_batch("CREATE TRIGGER fail_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    assert!(a.retire(StopReason::Stop).is_err());
    assert!(!a.retired);
    assert_eq!(
        a.store
            .db
            .query_row(
                "SELECT count(*) FROM work_router_items WHERE cancel=1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert_eq!(
        a.store
            .db
            .query_row("SELECT state FROM browser_supervisor", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "running"
    );
    a.store.db.execute_batch("DROP TRIGGER fail_audit").unwrap();
    a.retire(StopReason::Stop).unwrap();
    verify_recovered(&a.store.db);
    let audit_count: i64 = a
        .store
        .db
        .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
        .unwrap();
    a.retire(StopReason::Disconnect).unwrap();
    assert_eq!(
        a.store
            .db
            .query_row("SELECT count(*) FROM audit", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        audit_count
    );
    drop(a);
    let mut b = begin(r.path(), &lock);
    assert_eq!(b.generation, 2);
    verify_recovered(&b.store.db);
    b.retire(StopReason::Stop).unwrap();
}
#[test]
fn supervisor_changed_pair_cannot_hide_retained_lifetime() {
    let r = root();
    let lock = StateLock::acquire(r.path()).unwrap();
    drop(begin(r.path(), &lock));
    assert!(
        Lifetime::begin(
            Store::open(r.path().join("kernel.db")).unwrap(),
            &lock,
            &owner(),
            &executor(),
            &"9".repeat(32)
        )
        .is_err()
    );
    assert_eq!(begin(r.path(), &lock).generation, 2);
}

#[test]
fn supervisor_startup_recovery_rolls_back_and_never_wraps_generation() {
    let r = root();
    let lock = StateLock::acquire(r.path()).unwrap();
    let mut a = begin(r.path(), &lock);
    seed(&mut a.store);
    a.running().unwrap();
    a.store.db.execute_batch("CREATE TRIGGER fail_recovery BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    drop(a);
    assert!(
        Lifetime::begin(
            Store::open(r.path().join("kernel.db")).unwrap(),
            &lock,
            &owner(),
            &executor(),
            &household()
        )
        .is_err()
    );
    let db = Store::open(r.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.db
            .query_row("SELECT generation FROM browser_supervisor", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "1"
    );
    assert_eq!(
        db.db
            .query_row(
                "SELECT count(*) FROM work_router_items WHERE cancel=1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    db.db.execute_batch("DROP TRIGGER fail_recovery").unwrap();
    drop(db);
    let mut a = begin(r.path(), &lock);
    verify_recovered(&a.store.db);
    a.retire(StopReason::Stop).unwrap();
    a.store
        .db
        .execute(
            "UPDATE browser_supervisor SET generation=?1",
            [u64::MAX.to_string()],
        )
        .unwrap();
    drop(a);
    assert!(matches!(
        Lifetime::begin(
            Store::open(r.path().join("kernel.db")).unwrap(),
            &lock,
            &owner(),
            &executor(),
            &household()
        ),
        Err(Error::Full)
    ));
    let db = Store::open(r.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.db
            .query_row("SELECT generation FROM browser_supervisor", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        u64::MAX.to_string()
    );
}

#[test]
fn supervisor_first_boot_fences_preexisting_local_custody() {
    let r = root();
    let lock = StateLock::acquire(r.path()).unwrap();
    let mut store = Store::open(r.path().join("kernel.db")).unwrap();
    seed(&mut store);
    drop(store);
    let a = begin(r.path(), &lock);
    assert_eq!(a.generation, 1);
    verify_recovered(&a.store.db);
}

#[test]
fn supervisor_process_loss_child() {
    let Some(root) = std::env::var_os("COGLET_SUPERVISOR_CHILD_ROOT") else {
        return;
    };
    let path = std::path::Path::new(&root);
    let lock = StateLock::acquire(path).unwrap();
    let mut state = begin(path, &lock);
    seed(&mut state.store);
    if std::env::var("COGLET_SUPERVISOR_CHILD_PHASE").unwrap() == "running" {
        state.running().unwrap();
    }
    std::fs::write(path.join("ready"), b"committed").unwrap();
    // Parent kills this actual process, so neither Lifetime nor process lock drops.
    loop {
        std::thread::park();
    }
}
struct Reap(Child);
impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[test]
fn supervisor_sigkill_starting_and_running_recover_unknown_without_replay() {
    for phase in ["starting", "running"] {
        let r = root();
        let mut child = Reap(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "work_router::browser_impl::supervisor::tests::supervisor_process_loss_child",
                    "--nocapture",
                ])
                .env("COGLET_SUPERVISOR_CHILD_ROOT", r.path())
                .env("COGLET_SUPERVISOR_CHILD_PHASE", phase)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let until = Instant::now() + Duration::from_secs(15);
        while !r.path().join("ready").exists() {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "child exited before committed marker"
            );
            assert!(Instant::now() < until, "child readiness");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            StateLock::acquire(r.path()).is_err(),
            "actual live process retains lock"
        );
        child.0.kill().unwrap();
        let status = child.0.wait().unwrap();
        assert!(!status.success());
        let lock = StateLock::acquire(r.path()).unwrap();
        let a = begin(r.path(), &lock);
        assert_eq!(a.generation, 2);
        verify_recovered(&a.store.db);
        let count: i64 = a
            .store
            .db
            .query_row(
                "SELECT count(*) FROM audit WHERE record LIKE '%process_loss%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        drop(a);
        let b = begin(r.path(), &lock);
        assert_eq!(b.generation, 3);
        verify_recovered(&b.store.db);
    }
}
