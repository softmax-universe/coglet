use coglet_fs::{DiskStore, EVENTS, Error, HEARD, INBOX, Snapshot};

#[test]
fn reserved_ancestor_and_descendant_aliases_cannot_wedge_host_boundaries() {
    for path in [
        "/data/runtime",
        "/data/runtime/heard.cbor/x",
        "/data/inbox.jsonl/x",
        "/logs/events.jsonl/x",
    ] {
        let mut tx = Snapshot::default().transaction();
        tx.write("/data/source", b"source").unwrap();
        let hash = tx.snapshot().tree_hash();
        assert_eq!(
            tx.create(path),
            Err(Error::PermissionDenied),
            "create {path}"
        );
        assert_eq!(
            tx.append(path, b"bad"),
            Err(Error::PermissionDenied),
            "append {path}"
        );
        assert_eq!(
            tx.write(path, b"bad"),
            Err(Error::PermissionDenied),
            "write {path}"
        );
        assert_eq!(
            tx.rename("/data/source", path),
            Err(Error::PermissionDenied),
            "rename {path}"
        );
        assert_eq!(
            tx.manage_write(path, b"bad"),
            Err(Error::PermissionDenied),
            "debug {path}"
        );
        assert_eq!(tx.snapshot().tree_hash(), hash);
        tx.host_append_inbox(b"inbox\n").unwrap();
        tx.host_replace_heard(b"heard").unwrap();
        tx.host_append_log(b"log\n").unwrap();
        assert_eq!(tx.snapshot().read(INBOX).unwrap(), b"inbox\n");
        assert_eq!(tx.snapshot().read(HEARD).unwrap(), b"heard");
        assert_eq!(tx.snapshot().read(EVENTS).unwrap(), b"log\n");
    }
    let mut tx = Snapshot::default().transaction();
    tx.write("/data/runtime/other", b"allowed").unwrap();
    tx.host_replace_heard(b"heard").unwrap();
}

#[test]
fn unallocatable_truncate_returns_resource_error_without_mutation() {
    let mut tx = Snapshot::default().transaction();
    tx.write("/data/file", b"old").unwrap();
    let hash = tx.snapshot().tree_hash();
    assert_eq!(
        tx.truncate("/data/file", usize::MAX),
        Err(Error::ResourceExhausted)
    );
    assert_eq!(tx.snapshot().tree_hash(), hash);
}

#[test]
fn reserved_log_component_is_rejected_before_snapshot_or_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let store = DiskStore::open(dir.path()).unwrap();
    let mut tx = Snapshot::default().transaction();
    let before = tx.snapshot().tree_hash();
    // ADR-0035's path grammar survives retirement of repository export.
    // Rejection must leave both the snapshot and durable checkpoint untouched.
    for path in [
        "/logs/.git/config",
        "/logs/.Git/config",
        "/logs/nested/.GIT/x",
    ] {
        assert_eq!(
            tx.append(path, b"invalid guest path"),
            Err(Error::PermissionDenied)
        );
        assert_eq!(tx.snapshot().tree_hash(), before);
        assert!(store.recover().unwrap().is_none());
    }
    tx.append("/logs/git/config", b"valid guest path").unwrap();
    let expected = tx.commit();
    store.flush(&expected, None).unwrap();
    drop(store);
    let recovered = DiskStore::open(dir.path())
        .unwrap()
        .recover()
        .unwrap()
        .unwrap();
    assert_eq!(recovered.export(), expected.export());
    assert_eq!(
        recovered.read("/logs/git/config").unwrap(),
        b"valid guest path"
    );
    assert!(!dir.path().join(".git").exists());
}
