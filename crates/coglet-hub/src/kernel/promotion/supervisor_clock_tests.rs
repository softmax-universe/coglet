use super::*;
use crate::Store;

fn read(db: &mut Connection, boot: &str, ms: u64) -> Result<SupervisorTime> {
    sample_and_commit(db, || Ok((boot.to_owned(), ms)))
}
fn state(db: &Connection) -> (String, String, String, bool) {
    db.query_row(
        "SELECT boot,origin_ms,high_ms,faulted FROM promotion_supervisor_clock",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .unwrap()
}

#[test]
fn supervisor_clock_reopen_includes_downtime_and_retains_uint64() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut store = Store::open(&path).unwrap();
    let start = u64::MAX - 100;
    assert_eq!(
        read(&mut store.db, "boot-a", start)
            .unwrap()
            .continuous_ms(),
        start
    );
    drop(store);
    let mut reopened = Store::open(&path).unwrap();
    assert_eq!(
        read(&mut reopened.db, "boot-a", u64::MAX)
            .unwrap()
            .continuous_ms(),
        u64::MAX
    );
    assert_eq!(
        state(&reopened.db),
        (
            "boot-a".into(),
            start.to_string(),
            u64::MAX.to_string(),
            false
        )
    );
    assert_eq!(reopened.audit().unwrap().len(), 2);
}

#[test]
fn supervisor_clock_regression_and_boot_change_latch_across_reopen() {
    for (boot, ms) in [("boot-a", 99), ("boot-b", 500)] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("kernel.db");
        let mut store = Store::open(&path).unwrap();
        read(&mut store.db, "boot-a", 100).unwrap();
        assert!(read(&mut store.db, boot, ms).is_err());
        assert_eq!(
            state(&store.db),
            ("boot-a".into(), "100".into(), "100".into(), true)
        );
        drop(store);
        let mut reopened = Store::open(path).unwrap();
        assert!(read(&mut reopened.db, "boot-a", 501).is_err());
        assert_eq!(
            reopened.audit().unwrap().len(),
            2,
            "fault is retained, not repeatedly audited"
        );
    }
}

#[test]
fn supervisor_clock_audit_failure_never_releases_time_or_advances_anchor() {
    let mut store = Store::open(":memory:").unwrap();
    store.db.execute_batch("CREATE TRIGGER reject_clock_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    assert!(read(&mut store.db, "boot-a", 100).is_err());
    assert_eq!(
        store
            .db
            .query_row("SELECT count(*) FROM promotion_supervisor_clock", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    store
        .db
        .execute_batch("DROP TRIGGER reject_clock_audit")
        .unwrap();
    assert!(
        read(&mut store.db, "boot-a", 100).is_err(),
        "failed observation requires separate recovery, not automatic reset"
    );
    let mut store = Store::open(":memory:").unwrap();
    read(&mut store.db, "boot-a", 100).unwrap();
    store.db.execute_batch("CREATE TRIGGER reject_clock_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    assert!(read(&mut store.db, "boot-a", 150).is_err());
    assert_eq!(state(&store.db).2, "100");
    assert!(read(&mut store.db, "boot-b", 200).is_err());
    assert!(
        !state(&store.db).3,
        "no fabricated durable fault if auditing failed"
    );
    store
        .db
        .execute_batch("DROP TRIGGER reject_clock_audit")
        .unwrap();
    assert!(read(&mut store.db, "boot-b", 200).is_err());
    assert!(
        store
            .db
            .query_row("SELECT pending FROM promotion_clock_check", [], |r| r
                .get::<_, bool>(0))
            .unwrap()
    );
}

#[test]
fn supervisor_clock_uncertainty_survives_failed_audit_and_healthy_looking_reopen() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut store = Store::open(&path).unwrap();
    read(&mut store.db, "boot-a", 100).unwrap();
    store.db.execute_batch("CREATE TRIGGER reject_clock_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    assert!(read(&mut store.db, "boot-a", 99).is_err());
    drop(store);
    let mut reopened = Store::open(&path).unwrap();
    reopened
        .db
        .execute_batch("DROP TRIGGER reject_clock_audit")
        .unwrap();
    assert!(
        read(&mut reopened.db, "boot-a", 101).is_err(),
        "already observed regression must not be forgotten after audit repair"
    );
    assert!(
        reopened
            .db
            .query_row("SELECT pending FROM promotion_clock_check", [], |r| r
                .get::<_, bool>(0))
            .unwrap()
    );
    let audit = reopened.audit().unwrap();
    assert_eq!(audit.len(), 2);
    assert_eq!(audit.last().unwrap()["outcome"], "uncertain");
    assert!(read(&mut reopened.db, "boot-a", 102).is_err());
    assert_eq!(
        reopened.audit().unwrap().len(),
        2,
        "pending diagnostic committed exactly once"
    );
}

#[test]
fn supervisor_clock_refuses_missing_mapping_for_inflight_work() {
    for phase in ["activating", "probation", "rolling_back"] {
        let mut store = Store::open(":memory:").unwrap();
        store
            .db
            .execute(
                "INSERT INTO promotion_state(target,state,generation) VALUES('coglet.one',?1,'1')",
                [phase],
            )
            .unwrap();
        assert!(read(&mut store.db, "boot-a", 100).is_err());
        assert_eq!(store.audit().unwrap().len(), 0);
    }
}

#[test]
fn supervisor_clock_unavailable_or_invalid_sample_does_not_create_anchor() {
    let mut store = Store::open(":memory:").unwrap();
    assert!(sample_and_commit(&mut store.db, || Err(Error::Denied)).is_err());
    assert!(store.audit().unwrap().is_empty());
    for boot in ["", &"a".repeat(129), "bad\nboot"] {
        let mut store = Store::open(":memory:").unwrap();
        assert!(read(&mut store.db, boot, 100).is_err());
        assert!(store.audit().unwrap().is_empty());
    }
    let mut store = Store::open(":memory:").unwrap();
    read(&mut store.db, "boot-a", 100).unwrap();
    assert!(sample_and_commit(&mut store.db, || Err(Error::Denied)).is_err());
    assert_eq!(state(&store.db).2, "100");
}

#[test]
fn supervisor_clock_anchor_is_retained_and_numeric_encoding_is_canonical() {
    let mut store = Store::open(":memory:").unwrap();
    read(&mut store.db, "boot-a", 100).unwrap();
    for sql in [
        "DELETE FROM promotion_supervisor_clock",
        "UPDATE promotion_supervisor_clock SET boot='boot-b'",
        "UPDATE promotion_supervisor_clock SET origin_ms='101'",
        "INSERT OR REPLACE INTO promotion_supervisor_clock VALUES(1,'boot-b','101','101',0)",
    ] {
        assert!(store.db.execute_batch(sql).is_err(), "{sql}");
    }
    store
        .db
        .execute("UPDATE promotion_supervisor_clock SET high_ms='0100'", [])
        .unwrap();
    assert!(read(&mut store.db, "boot-a", 101).is_err());
}

#[test]
fn supervisor_clock_independent_connections_serialize_before_sampling() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut first = Store::open(&path).unwrap();
    let mut second = Store::open(&path).unwrap();
    read(&mut first.db, "boot-a", 100).unwrap();
    let tx = first
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (sample_tx, sample_rx) = std::sync::mpsc::channel();
    let child = std::thread::spawn(move || {
        entered_tx.send(()).unwrap();
        sample_and_commit(&mut second.db, || {
            sample_tx.send(()).unwrap();
            Ok(("boot-a".into(), 200))
        })
    });
    entered_rx.recv().unwrap();
    assert!(
        sample_rx
            .recv_timeout(std::time::Duration::from_millis(50))
            .is_err(),
        "sample must occur after writer admission"
    );
    tx.commit().unwrap();
    sample_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert_eq!(child.join().unwrap().unwrap().continuous_ms(), 200);
    assert!(
        read(&mut first.db, "boot-a", 199).is_err(),
        "second connection high-water fences first"
    );
}

#[test]
fn supervisor_clock_crash_child() {
    let Some(path) = std::env::var_os("COGLET_CLOCK_CRASH_DB") else {
        return;
    };
    let mut store = Store::open(path).unwrap();
    read(&mut store.db, "boot-child", 100).unwrap();
    if std::env::var_os("COGLET_CLOCK_CRASH_PENDING").is_some() {
        begin_check(&mut store.db, false).unwrap();
    }
    // Abrupt death after the COMMIT, without dropping this live connection.
    #[cfg(unix)]
    {
        let limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: valid rlimit pointer; this isolated child only disables cores.
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_CORE, &limit) }, 0);
    }
    std::process::abort();
}

#[test]
fn supervisor_clock_recovers_after_actual_child_process_death() {
    for pending in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("kernel.db");
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "kernel::promotion::supervisor_clock::tests::supervisor_clock_crash_child",
            ])
            .env("COGLET_CLOCK_CRASH_DB", &path);
        if pending {
            command.env("COGLET_CLOCK_CRASH_PENDING", "1");
        }
        let status = command.output().unwrap().status;
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(status.signal(), Some(libc::SIGABRT));
        }
        #[cfg(not(unix))]
        assert!(!status.success());
        let mut recovered = Store::open(path).unwrap();
        assert_eq!(
            state(&recovered.db),
            ("boot-child".into(), "100".into(), "100".into(), false)
        );
        if pending {
            assert!(
                read(&mut recovered.db, "boot-child", 200).is_err(),
                "crash during a check cannot be forgotten"
            );
        } else {
            assert_eq!(
                read(&mut recovered.db, "boot-child", 200)
                    .unwrap()
                    .continuous_ms(),
                200
            );
            assert!(read(&mut recovered.db, "boot-child", 199).is_err());
        }
    }
}

#[tokio::test]
async fn supervisor_clock_production_kernel_reopens_same_os_epoch() {
    let root = tempfile::tempdir().unwrap();
    let hub = iroh::SecretKey::from_bytes(&[92; 32]).public();
    let kernel = Kernel::open(root.path(), hub, std::sync::Arc::new(|| Some(1))).unwrap();
    let first = kernel.promotion_time().await.unwrap();
    drop(kernel);
    let reopened = Kernel::open(root.path(), hub, std::sync::Arc::new(|| Some(1))).unwrap();
    let after = reopened.promotion_time().await.unwrap();
    assert_eq!(first.boot_identity(), after.boot_identity());
    assert!(after.continuous_ms() >= first.continuous_ms());
}
