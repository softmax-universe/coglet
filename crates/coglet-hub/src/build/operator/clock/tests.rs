use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

fn fixture() -> (
    tempfile::TempDir,
    Store,
    Arc<AuthorityEpoch>,
    Arc<AtomicU64>,
    OriginalClockSource,
) {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let mode = Arc::new(AtomicU64::new(100));
    let m = mode.clone();
    let source = OriginalClockSource::acquire(
        &mut store,
        epoch.clone(),
        Arc::new(move || match m.load(Ordering::SeqCst) {
            0 => Err(Error::Unavailable),
            1 => Ok(("changed-boot".into(), 101)),
            ms => Ok(("original-boot".into(), ms)),
        }),
    )
    .unwrap();
    (root, store, epoch, mode, source)
}
fn pending(store: &Store) -> bool {
    store
        .db
        .query_row("SELECT pending FROM promotion_clock_check", [], |r| {
            r.get(0)
        })
        .unwrap()
}
#[test]
fn original_clock_wrong_store_and_epoch_refuse_without_sampling() {
    let (_root, mut store, epoch, _, source) = fixture();
    let root2 = tempfile::tempdir().unwrap();
    let mut other = Store::open(root2.path().join("kernel.db")).unwrap();
    let other_epoch = AuthorityEpoch::open(&mut other, "optimizer").unwrap();
    assert!(source.callback(&other_epoch).is_err());
    assert!(OriginalClockSource::open(&mut other, epoch.clone()).is_err());
    let unrelated = AuthorityEpoch::open(&mut store, "other").unwrap();
    assert!(source.callback(&unrelated).is_err());
    assert!(pending(&store));
}
#[test]
fn original_clock_boot_regression_and_sampler_error_are_sticky_across_reopen() {
    for failure in [0, 1, 99] {
        let (root, mut store, epoch, mode, source) = fixture();
        let callback = source.callback(&epoch).unwrap();
        assert_eq!(callback().unwrap(), 100);
        // Failed diagnostic persistence must not erase the observed failure.
        store.db.execute_batch("CREATE TRIGGER reject_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
        mode.store(failure, Ordering::SeqCst);
        assert!(callback().is_err());
        mode.store(101, Ordering::SeqCst);
        assert!(callback().is_err());
        drop(callback);
        assert!(source.retire(&mut store).is_err());
        drop(store);
        let mut reopened = Store::open(root.path().join("kernel.db")).unwrap();
        reopened
            .db
            .execute_batch("DROP TRIGGER reject_audit")
            .unwrap();
        // Healthy-looking same-boot sampler after a crashed faulted owner: the
        // callback fault is not durable (callbacks never write), so only boot
        // or high-water regression can refuse; the regressing cases must.
        let healthy = OriginalClockSource::acquire(
            &mut reopened,
            epoch,
            Arc::new(|| Ok(("original-boot".into(), 50))),
        );
        assert!(healthy.is_err());
    }
}
#[test]
fn original_clock_interrupted_owner_reacquires_same_boot_and_never_reanchors() {
    for keep_callback in [false, true] {
        let (root, mut store, epoch, _, source) = fixture();
        let callback = source.callback(&epoch).unwrap();
        if keep_callback {
            assert!(source.retire(&mut store).is_err());
            assert_eq!(callback().unwrap(), 100, "live callback retains custody");
        } else {
            drop(source); // Same durable state as SIGKILL: no cleanup write.
        }
        drop(callback);
        assert!(pending(&store));
        drop(store);
        let mut reopened = Store::open(root.path().join("kernel.db")).unwrap();
        // Boot change or regression after the crash still latches, never reanchors.
        let bad = OriginalClockSource::acquire(
            &mut reopened,
            epoch.clone(),
            Arc::new(|| Ok(("changed-boot".into(), 500))),
        );
        assert!(bad.is_err());
        assert!(
            OriginalClockSource::acquire(
                &mut reopened,
                epoch.clone(),
                Arc::new(|| Ok(("original-boot".into(), 500))),
            )
            .is_err(),
            "fault is sticky"
        );
    }
    // Same boot, monotonic: the original anchor is reacquired and retires cleanly.
    let (root, store, epoch, _, source) = fixture();
    drop(source);
    drop(store);
    let mut reopened = Store::open(root.path().join("kernel.db")).unwrap();
    let again = OriginalClockSource::acquire(
        &mut reopened,
        epoch.clone(),
        Arc::new(|| Ok(("original-boot".into(), 150))),
    )
    .unwrap();
    assert_eq!(again.now_ms().unwrap(), 150);
    let origin: String = reopened
        .db
        .query_row(
            "SELECT origin_ms FROM promotion_supervisor_clock",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(origin, "100", "original anchor retained");
    again.retire(&mut reopened).unwrap();
    assert!(!pending(&reopened));
    let regress = OriginalClockSource::acquire(
        &mut reopened,
        epoch,
        Arc::new(|| Ok(("original-boot".into(), 120))),
    );
    assert!(regress.is_err(), "regression after reacquisition refuses");
}
#[test]
fn original_clock_readonly_callback_inside_writer_and_clean_retirement() {
    let (_root, mut store, epoch, mode, source) = fixture();
    let callback = source.callback(&epoch).unwrap();
    let tx = store
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    mode.store(105, Ordering::SeqCst);
    assert_eq!(callback().unwrap(), 105, "no second writer/self-deadlock");
    tx.commit().unwrap();
    drop(callback);
    mode.store(106, Ordering::SeqCst);
    source.retire(&mut store).unwrap();
    assert!(!pending(&store));
    let high: String = store
        .db
        .query_row("SELECT high_ms FROM promotion_supervisor_clock", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(high, "106");
    // Same boot/high-water, not a reset/reanchor; original boot remains pinned.
    assert!(
        OriginalClockSource::acquire(
            &mut store,
            epoch,
            Arc::new(|| Ok(("original-boot".into(), 105)))
        )
        .is_err()
    );
}
#[test]
fn original_clock_audit_and_commit_failures_never_retire_or_reanchor() {
    for commit_failure in [false, true] {
        let (root, mut store, epoch, mode, source) = fixture();
        if commit_failure {
            store.db.execute_batch("CREATE TABLE clock_parent(id INTEGER PRIMARY KEY);
                CREATE TABLE clock_child(id INTEGER REFERENCES clock_parent(id) DEFERRABLE INITIALLY DEFERRED);
                CREATE TRIGGER reject_retirement AFTER INSERT ON audit WHEN json_extract(NEW.record,'$.method')='local.optimizer.clock.retire'
                BEGIN INSERT INTO clock_child VALUES(1); END;").unwrap();
        } else {
            store.db.execute_batch("CREATE TRIGGER reject_retirement BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
        }
        mode.store(110, Ordering::SeqCst);
        assert!(source.retire(&mut store).is_err());
        assert!(pending(&store));
        drop(store);
        let mut reopened = Store::open(root.path().join("kernel.db")).unwrap();
        reopened
            .db
            .execute_batch("DROP TRIGGER reject_retirement")
            .unwrap();
        assert!(OriginalClockSource::open(&mut reopened, epoch).is_err());
    }
}
#[test]
fn original_clock_epoch_revocation_latches_original_callback() {
    let (_root, mut store, epoch, _, source) = fixture();
    let callback = source.callback(&epoch).unwrap();
    let tx = store
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    epoch.revoke_in(&tx).unwrap();
    tx.commit().unwrap();
    assert!(callback().is_err());
    drop(callback);
    assert!(source.retire(&mut store).is_err());
    assert!(pending(&store));
}

#[test]
fn original_clock_operator_serializes_observation_through_high_water() {
    use super::super::ObservationClock;
    use std::sync::atomic::AtomicBool;
    let (entered, entry) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel();
    let released = Mutex::new(released);
    let calls = AtomicU64::new(100);
    let clock = Arc::new(ObservationClock {
        observation: Mutex::new(()),
        high: AtomicU64::new(0),
        uncertain: AtomicBool::new(false),
        source: Arc::new(move || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            entered.send(n).unwrap();
            if n == 100 {
                released.lock().unwrap().recv().unwrap();
            }
            Ok(n)
        }),
    });
    let a = clock.clone();
    let first = std::thread::spawn(move || a.now());
    assert_eq!(entry.recv().unwrap(), 100);
    let b = clock.clone();
    let second = std::thread::spawn(move || b.now());
    assert!(matches!(
        clock.observation.try_lock(),
        Err(std::sync::TryLockError::WouldBlock)
    ));
    assert!(
        entry.try_recv().is_err(),
        "second sampler cannot overtake first high-water update"
    );
    release.send(()).unwrap();
    assert_eq!(first.join().unwrap().unwrap(), 100);
    assert_eq!(second.join().unwrap().unwrap(), 101);
    assert_eq!(clock.now().unwrap(), 102);
}
