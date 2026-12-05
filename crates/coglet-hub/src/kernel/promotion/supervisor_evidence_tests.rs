use super::*;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

fn setup() -> (tempfile::TempDir, Store) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("kernel.db")).unwrap();
    (root, store)
}
fn controlled(store: &mut Store) -> (SupervisorEvidenceSession, Arc<AtomicU64>, Arc<AtomicU8>) {
    let now = Arc::new(AtomicU64::new(100));
    let mode = Arc::new(AtomicU8::new(0));
    let session = SupervisorEvidenceSession::begin_with(store, {
        let now = now.clone();
        let mode = mode.clone();
        Arc::new(move || match mode.load(Ordering::SeqCst) {
            1 => Err(Error::Denied),
            2 => Ok(("different-boot".into(), now.load(Ordering::SeqCst))),
            _ => Ok(("original-boot".into(), now.load(Ordering::SeqCst))),
        })
    })
    .unwrap();
    (session, now, mode)
}
fn pending(store: &Store) -> bool {
    store
        .db
        .query_row(
            "SELECT pending FROM promotion_clock_check WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap()
}
#[test]
fn os_domain_survives_connection_reopen_and_callbacks_do_not_reenter_writer() {
    let (root, mut store) = setup();
    let session = SupervisorEvidenceSession::begin(&mut store).unwrap();
    let source = session.source();
    let first = source().unwrap();
    let mut reopened = Store::open(root.path().join("kernel.db")).unwrap();
    let tx = reopened
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(source().unwrap() >= first);
    tx.commit().unwrap();
    assert!(pending(&reopened));
    drop(source);
    let final_time = session.finish(&mut reopened).unwrap();
    assert!(final_time.continuous_ms() >= first);
    assert!(!pending(&reopened));
    let (boot, micros) = coglet_runtime::supervisor_clock_sample().unwrap();
    assert_eq!(final_time.boot_identity(), boot);
    assert!(micros / 1000 >= final_time.continuous_ms());
    let next = SupervisorEvidenceSession::begin(&mut reopened).unwrap();
    next.finish(&mut reopened).unwrap();
}
#[test]
fn original_highwater_boot_and_sampler_faults_remain_terminal() {
    for fault in [0, 1, 2] {
        let (root, mut store) = setup();
        let (session, now, mode) = controlled(&mut store);
        let source = session.source();
        now.store(200, Ordering::SeqCst);
        assert_eq!(source().unwrap(), 200);
        if fault == 0 {
            now.store(199, Ordering::SeqCst);
        } else {
            mode.store(fault, Ordering::SeqCst);
        }
        assert!(source().is_err());
        now.store(201, Ordering::SeqCst);
        mode.store(0, Ordering::SeqCst);
        assert!(source().is_err(), "no in-memory fault repair");
        drop(source);
        assert!(session.finish(&mut store).is_err());
        let mut reopened = Store::open(root.path().join("kernel.db")).unwrap();
        assert!(SupervisorEvidenceSession::begin(&mut reopened).is_err());
        assert!(pending(&reopened));
        let faulted: bool = reopened
            .db
            .query_row("SELECT faulted FROM promotion_supervisor_clock", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(faulted);
    }
}
#[test]
fn live_source_users_prevent_retirement_and_drop_never_clears_guard() {
    let (root, mut store) = setup();
    let (session, _, _) = controlled(&mut store);
    let source = session.source();
    let cloned = source.clone();
    drop(source);
    assert!(session.finish(&mut store).is_err());
    assert!(pending(&store));
    drop(cloned);
    let mut reopened = Store::open(root.path().join("kernel.db")).unwrap();
    assert!(SupervisorEvidenceSession::begin(&mut reopened).is_err());
}
#[test]
fn retirement_audit_failure_never_loses_committed_uncertainty() {
    for fault in [false, true] {
        let (root, mut store) = setup();
        let (session, now, _) = controlled(&mut store);
        if fault {
            now.store(99, Ordering::SeqCst);
            assert!(session.now_ms().is_err());
        }
        store.db.execute_batch("CREATE TRIGGER fail_clock_finish BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.reason') IN ('evidence_session_retirement','evidence_session_retired') BEGIN SELECT RAISE(ABORT,'evidence retirement audit failure'); END;").unwrap();
        let error = session.finish(&mut store).unwrap_err();
        assert!(
            matches!(error, Error::Storage(rusqlite::Error::SqliteFailure(_, Some(ref message))) if message == "evidence retirement audit failure")
        );
        assert!(pending(&store));
        store
            .db
            .execute_batch("DROP TRIGGER fail_clock_finish")
            .unwrap();
        let mut reopened = Store::open(root.path().join("kernel.db")).unwrap();
        assert!(SupervisorEvidenceSession::begin(&mut reopened).is_err());
    }
}
#[test]
fn competing_observation_refuses_without_sampling_and_invalidates_session() {
    let (_root, mut store) = setup();
    let (session, _, _) = controlled(&mut store);
    assert!(
        sample_and_commit(&mut store.db, || panic!(
            "pending ownership must precede sampling"
        ))
        .is_err()
    );
    assert!(session.now_ms().is_err());
    assert!(session.finish(&mut store).is_err());
    assert!(pending(&store));
}
#[test]
fn wrong_store_cannot_finish_session() {
    let (_first_root, mut first) = setup();
    let (_second_root, mut second) = setup();
    let (session, _, _) = controlled(&mut first);
    assert!(
        session
            .source_for_store_path(std::path::Path::new(second.db.path().unwrap()))
            .is_err()
    );
    assert!(session.finish(&mut second).is_err());
    assert!(pending(&first));
}
#[test]
fn crash_child() {
    let Some(path) = std::env::var_os("COGLET_EVIDENCE_CLOCK_CRASH_CHILD") else {
        return;
    };
    let mut store = Store::open(path).unwrap();
    let session = SupervisorEvidenceSession::begin(&mut store).unwrap();
    session.now_ms().unwrap();
    // Actual SIGKILL: no Drop, retirement or opportunity to persist a diagnostic.
    unsafe {
        libc::kill(libc::getpid(), libc::SIGKILL);
    }
    panic!("SIGKILL returned");
}
#[test]
fn sigkill_leaves_pending_and_reopen_never_recovers_from_reports_or_new_sampler() {
    use std::os::unix::process::ExitStatusExt;
    let (root, store) = setup();
    drop(store);
    let path = root.path().join("kernel.db");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "kernel::promotion::supervisor_evidence::tests::crash_child",
            "--nocapture",
        ])
        .env("COGLET_EVIDENCE_CLOCK_CRASH_CHILD", &path)
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(libc::SIGKILL));
    let mut reopened = Store::open(path).unwrap();
    assert!(pending(&reopened));
    assert!(SupervisorEvidenceSession::begin(&mut reopened).is_err());
}
