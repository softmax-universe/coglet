//! Observe the runtime's existing exclusive WAL lock without opening a service,
//! repairing a tail, writing a byte, or depending on Linux /proc. Private namespace
//! custody is the caller's prerequisite; this is not a new lock/authority protocol.
use std::{fs::OpenOptions, io, path::Path};

pub fn unowned(path: &Path) -> io::Result<bool> {
    // No create/truncate: absence and all IO errors fail closed. Match the
    // read/write description used by DurableStore::open_mode (journal.rs).
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    match file.try_lock() {
        Ok(()) => {
            file.unlock()?;
            Ok(true)
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

#[test]
fn original_runtime_wal_lock_is_observed_without_recovery_or_mutation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("state.wal");
    assert!(unowned(&path).is_err());
    assert!(!path.exists(), "probe must not create a missing WAL");
    let mut writer = coglet_runtime::DurableStore::open(&path).unwrap();
    writer
        .commit(&serde_json::json!({"files":{},"marker":"retained"}), None)
        .unwrap();
    let before = std::fs::read(&path).unwrap();
    assert!(!before.is_empty());
    assert!(!unowned(&path).unwrap(), "original runtime owns the lock");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(writer);
    assert!(unowned(&path).unwrap(), "actual writer released custody");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    // An incomplete tail must be inspected without invoking WAL recovery.
    use std::io::Write;
    OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"torn")
        .unwrap();
    let torn = std::fs::read(&path).unwrap();
    assert!(unowned(&path).unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), torn);
    assert!(unowned(root.path()).is_err(), "wrong object type refuses");
}

#[test]
#[ignore = "private WAL owner child; selected only by parent"]
fn wal_owner_child() {
    let root = std::path::PathBuf::from(std::env::var_os("COGLET_WAL_LOCK_CHILD").unwrap());
    let mut writer = coglet_runtime::DurableStore::open(&root.join("state.wal")).unwrap();
    writer
        .commit(&serde_json::json!({"files":{},"marker":"child"}), None)
        .unwrap();
    std::fs::write(root.join("ready"), b"original-writer-held").unwrap();
    // Parent must kill/reap this original writer, not cooperate by unlocking.
    std::thread::sleep(std::time::Duration::from_secs(30));
    drop(writer);
    panic!("parent failed to retire original writer within bound");
}

#[test]
fn killed_and_reaped_original_writer_releases_same_wal_lock() {
    struct Owner(std::process::Child);
    impl Drop for Owner {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("state.wal");
    let mut owner = Owner(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "wal_custody::wal_owner_child",
                "--nocapture",
            ])
            .env("COGLET_WAL_LOCK_CHILD", root.path())
            .spawn()
            .unwrap(),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !root.path().join("ready").exists() {
        assert!(
            owner.0.try_wait().unwrap().is_none(),
            "original writer exited"
        );
        assert!(std::time::Instant::now() < deadline, "writer ready bound");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let before = std::fs::read(&path).unwrap();
    assert!(!before.is_empty());
    assert!(!unowned(&path).unwrap(), "live child owns original WAL");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    owner.0.kill().unwrap();
    let exit = owner.0.wait().unwrap();
    assert!(!exit.success());
    assert!(unowned(&path).unwrap(), "killed/reaped writer released WAL");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    // The original runtime can reacquire the SAME WAL after the probe releases.
    let recovered = coglet_runtime::DurableStore::open(&path).unwrap();
    assert!(!unowned(&path).unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(recovered);
    assert!(unowned(&path).unwrap());
}
