#![cfg(not(target_arch = "wasm32"))]

use coglet_memory::revocation::{Error, Grant, Revocations};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Journal(PathBuf);
impl Journal {
    fn new() -> Self {
        let parent = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let path = parent.join(format!(
            "memory-revocation-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        Self(path)
    }
}
impl Drop for Journal {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

// Minimal trusted embedding: only grants/text are checkpointable. Reads and
// publication must consult the current external ledger, never a cached answer.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Checkpoint {
    text: String,
    grants: Vec<Grant>,
}
impl Checkpoint {
    fn read<'a>(&'a self, ledger: &mut Revocations) -> Result<&'a str, Error> {
        ledger.authorize(&self.grants)?;
        Ok(&self.text)
    }
}

#[test]
fn restore_older_checkpoint_keeps_revoked_grant_revoked() {
    let journal = Journal::new();
    let mut ledger = Revocations::create(&journal.0, "domain-one").unwrap();
    let private = ledger.grant("alice", "sharing").unwrap();
    let public = ledger.grant("bob", "public").unwrap();
    let old = Checkpoint {
        text: "private summary".into(),
        grants: vec![private.clone(), public.clone()],
    };
    let saved = serde_json::to_vec(&old).unwrap();
    assert_eq!(old.read(&mut ledger).unwrap(), "private summary");
    assert_eq!(ledger.revoke("alice", "sharing").unwrap(), 1);
    for _ in 0..2 {
        let restored: Checkpoint = serde_json::from_slice(&saved).unwrap();
        assert!(matches!(restored.read(&mut ledger), Err(Error::Revoked)));
        assert!(matches!(
            ledger.authorize(std::slice::from_ref(&private)),
            Err(Error::Revoked)
        ));
        ledger.authorize(std::slice::from_ref(&public)).unwrap();
    }
    drop(ledger);
    let mut restarted = Revocations::open(&journal.0, "domain-one").unwrap();
    let restored: Checkpoint = serde_json::from_slice(&saved).unwrap();
    assert!(matches!(restored.read(&mut restarted), Err(Error::Revoked)));
    let fresh = restarted.grant("alice", "sharing").unwrap();
    restarted.authorize(&[fresh]).unwrap();
    assert!(matches!(restored.read(&mut restarted), Err(Error::Revoked)));
}

#[test]
fn counter_is_monotonic_and_survives_restart() {
    let journal = Journal::new();
    let mut first = Revocations::create(&journal.0, "domain-one").unwrap();
    let original = first.grant("owner", "scope").unwrap();
    assert_eq!(original.counter(), 0);
    let mut second = Revocations::open(&journal.0, "domain-one").unwrap();
    assert_eq!(first.revoke("owner", "scope").unwrap(), 1);
    assert!(matches!(second.authorize(&[original]), Err(Error::Revoked)));
    assert_eq!(second.revoke("owner", "scope").unwrap(), 2);
    assert_eq!(first.grant("owner", "scope").unwrap().counter(), 2);
    drop(first);
    drop(second);
    let mut restarted = Revocations::open(&journal.0, "domain-one").unwrap();
    assert_eq!(restarted.grant("owner", "scope").unwrap().counter(), 2);
    assert_eq!(restarted.revoke("owner", "scope").unwrap(), 3);
    assert_eq!(restarted.grant("owner", "scope").unwrap().counter(), 3);
}

#[test]
fn concurrent_handles_do_not_lose_bumps() {
    let journal = Journal::new();
    let mut initial = Revocations::create(&journal.0, "domain-one").unwrap();
    initial.grant("owner", "scope").unwrap();
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let path = journal.0.clone();
            std::thread::spawn(move || {
                let mut ledger = Revocations::open(path, "domain-one").unwrap();
                for _ in 0..10 {
                    ledger.revoke("owner", "scope").unwrap();
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
    assert_eq!(initial.grant("owner", "scope").unwrap().counter(), 40);
}

#[test]
fn missing_corrupt_and_foreign_journals_fail_closed() {
    let journal = Journal::new();
    assert!(Revocations::open(&journal.0, "domain-one").is_err());
    let mut ledger = Revocations::create(&journal.0, "domain-one").unwrap();
    let grant = ledger.grant("owner", "scope").unwrap();
    assert!(Revocations::create(&journal.0, "domain-one").is_err());
    assert!(matches!(
        Revocations::open(&journal.0, "other-domain"),
        Err(Error::WrongDomain)
    ));
    assert!(matches!(ledger.authorize(&[]), Err(Error::Revoked)));
    let other_journal = Journal::new();
    let mut other = Revocations::create(&other_journal.0, "other-domain").unwrap();
    other.grant("owner", "scope").unwrap();
    assert!(matches!(
        other.authorize(std::slice::from_ref(&grant)),
        Err(Error::WrongDomain)
    ));
    // A torn tail never gets ignored as if the last revocation had not happened.
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(&journal.0)
        .unwrap()
        .write_all(b"{\"owner\":")
        .unwrap();
    assert!(matches!(ledger.authorize(&[grant]), Err(Error::Corrupt)));
    assert!(matches!(
        Revocations::open(&journal.0, "domain-one"),
        Err(Error::Corrupt)
    ));
}

#[test]
fn invalid_and_regressing_records_never_reset_a_counter() {
    let journal = Journal::new();
    let mut ledger = Revocations::create(&journal.0, "domain-one").unwrap();
    assert!(matches!(ledger.grant("", "scope"), Err(Error::Invalid)));
    assert!(matches!(
        ledger.revoke("missing", "scope"),
        Err(Error::Invalid)
    ));
    ledger.grant("owner", "scope").unwrap();
    ledger.revoke("owner", "scope").unwrap();
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(&journal.0)
        .unwrap()
        .write_all(b"{\"owner\":\"owner\",\"scope\":\"scope\",\"counter\":0}\n")
        .unwrap();
    assert!(matches!(
        ledger.grant("owner", "scope"),
        Err(Error::Corrupt)
    ));
}
