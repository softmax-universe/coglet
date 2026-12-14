use super::*;
#[test]
fn provider_clock_projection_checks_both_windows_and_both_runtime_epochs() {
    use std::cell::Cell;
    // Pure clock unit proof, not signed Store/native-provider qualification.
    for (owner_bound, executor_bound) in [(200, 300), (300, 200)] {
        let observed = Cell::new((100, 10, 20));
        let refused = Cell::new(false);
        let check = |u| {
            check_provider_poll_clocks(&observed, &refused, (Some(u), 11, 21), (40, 50), |t| {
                t < owner_bound && t < executor_bound
            })
        };
        assert!(check(199).is_ok());
        assert!(check(200).is_err());
        assert_eq!(observed.get(), (200, 11, 21));
        assert!(check(199).is_err(), "expired window cannot be revived");
    }
    for current in [
        (None, 11, 21),
        (Some(99), 11, 21),
        (Some(101), 9, 21),
        (Some(101), 11, 19),
        (Some(101), 40, 21),
        (Some(101), 11, 50),
    ] {
        let observed = Cell::new((100, 10, 20));
        let refused = Cell::new(false);
        assert!(
            check_provider_poll_clocks(&observed, &refused, current, (40, 50), |_| true).is_err()
        );
        assert!(
            check_provider_poll_clocks(&observed, &refused, (Some(102), 39, 49), (40, 50), |_| {
                true
            })
            .is_err(),
            "denial is sticky"
        );
        assert!(observed.get().0 >= 100);
    }
}
#[test]
fn dispatch_commit_failure_never_returns_reserved_token() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("store.db")).unwrap();
    // Deferred FK failure occurs at COMMIT, after the external boundary.
    store.db.execute_batch("PRAGMA foreign_keys=ON;
        CREATE TABLE dispatch_parent(id INTEGER PRIMARY KEY);
        CREATE TABLE dispatch_child(id INTEGER REFERENCES dispatch_parent(id) DEFERRABLE INITIALLY DEFERRED);
        CREATE TRIGGER fail_dispatch_commit AFTER UPDATE ON scoped_memory_clock
        BEGIN INSERT INTO dispatch_child VALUES(1); END;").unwrap();
    let tx = store
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    crate::memory_boundary::clock(&tx, Some(105)).unwrap();
    let dropped = std::cell::Cell::new(false);
    struct Token<'a>(&'a std::cell::Cell<bool>);
    impl Drop for Token<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    // The runtime reservation/cursor is owned outside the SQL transaction;
    // failure must drop the return token, never undo that external state.
    assert!(commit_dispatch_boundary(tx, Ok(Token(&dropped))).is_err());
    assert!(dropped.get());
    let count: i64 = store
        .db
        .query_row("SELECT COUNT(*) FROM dispatch_child", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}
