mod publication;

#[test]
fn memory_clock_cannot_be_replaced_rolled_back_or_reconstructed_after_loss() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut s = Store::open(&path).unwrap();
    let tx =
        s.db.transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
    clock(&tx, Some(u64::MAX - 2)).unwrap();
    tx.commit().unwrap();
    assert!(
        s.db.execute("UPDATE scoped_memory_clock SET high='9'", [])
            .is_err()
    );
    assert!(
        s.db.execute(
            "INSERT OR REPLACE INTO scoped_memory_clock VALUES(1,'0')",
            []
        )
        .is_err()
    );
    s.db.execute_batch(
        "DROP TRIGGER IF EXISTS scoped_memory_clock_d;DELETE FROM scoped_memory_clock;",
    )
    .unwrap();
    drop(s);
    assert!(
        Store::open(&path).is_err(),
        "reopen must not recreate lost high-water custody"
    );
}

use super::*;
use std::{cell::RefCell, sync::mpsc, time::Duration};
thread_local! {static BUSY: RefCell<Option<mpsc::Sender<()>>> = const { RefCell::new(None) };}
fn busy(attempt: i32) -> bool {
    BUSY.with(|cell| {
        if let Some(sender) = cell.borrow().as_ref() {
            let _ = sender.send(());
        }
    });
    std::thread::sleep(Duration::from_millis(1));
    attempt < 1000
}
fn access() -> AccessGrant {
    AccessGrant {
        source: SourceBinding {
            source: "synthetic".into(),
            target: format!("coglet:{}", iroh::SecretKey::generate().public()),
            owner: "owner".into(),
            scope: "scope".into(),
            generation: 1,
        },
        actor: format!("hub:{}", iroh::SecretKey::generate().public()),
        purpose: Purpose::Query,
        generation: 1,
        expires_unix_s: 100,
    }
}
#[test]
fn memory_deferred_stale_wal_clock_upgrade_is_storage_not_denial() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut first = Store::open(&path).unwrap();
    let mut second = Store::open(&path).unwrap();
    let tx = first
        .db
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    assert_eq!(
        tx.query_row("SELECT high FROM scoped_memory_clock", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "0"
    );
    let other = second
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    clock(&other, Some(20)).unwrap();
    other.commit().unwrap();
    assert!(matches!(clock(&tx, Some(10)), Err(Error::Storage(_))));
    drop(tx);
    let tx = first
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(matches!(clock(&tx, Some(19)), Err(Error::Denied)));
}
#[test]
fn memory_independent_pending_revoke_serializes_and_retains_tombstone() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut first = Store::open(&path).unwrap();
    let g = access();
    first.memory_bind_source(&g.source).unwrap();
    first.memory_provision_grant(&g, Some(10)).unwrap();
    let mut second = Store::open(&path).unwrap();
    let (blocked, wait) = mpsc::channel();
    let (done, result) = mpsc::channel();
    let tx = first
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    clock(&tx, Some(11)).unwrap();
    let handle = std::thread::spawn(move || {
        BUSY.with(|cell| *cell.borrow_mut() = Some(blocked));
        second.db.busy_handler(Some(busy)).unwrap();
        let result = second.memory_revoke_grant(&g, 2, Some(12));
        done.send(result).unwrap();
        second
    });
    wait.recv_timeout(Duration::from_secs(3))
        .expect("SQLite busy callback proves independent revoke actually pending");
    assert!(matches!(result.try_recv(), Err(mpsc::TryRecvError::Empty)));
    tx.commit().unwrap();
    result
        .recv_timeout(Duration::from_secs(3))
        .unwrap()
        .unwrap();
    let second = handle.join().unwrap();
    let body: String = second
        .db
        .query_row("SELECT body FROM scoped_memory_grants", [], |r| r.get(0))
        .unwrap();
    let retained: AccessGrant = decode(&body).unwrap();
    assert_eq!((retained.generation, retained.expires_unix_s), (2, 0));
}
#[test]
fn memory_configuration_audit_failure_rolls_back_clock_and_history() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut s = Store::open(&path).unwrap();
    let g = access();
    s.memory_bind_source(&g.source).unwrap();
    s.memory_provision_grant(&g, Some(10)).unwrap();
    s.db.execute_batch(
        "CREATE TRIGGER inject BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'injected'); END;",
    )
    .unwrap();
    assert!(matches!(
        s.memory_revoke_grant(&g, 2, Some(20)),
        Err(Error::Storage(_))
    ));
    let high: String =
        s.db.query_row("SELECT high FROM scoped_memory_clock", [], |r| r.get(0))
            .unwrap();
    assert_eq!(high, "10");
    assert_eq!(
        s.db.query_row(
            "SELECT COUNT(*) FROM scoped_memory_grant_history",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    s.db.execute_batch("DROP TRIGGER inject").unwrap();
    s.memory_revoke_grant(&g, 2, Some(20)).unwrap();
}
