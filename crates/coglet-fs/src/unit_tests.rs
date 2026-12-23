use super::*;

#[test]
fn rename_shares_blob_bytes_and_cached_identity() {
    let old = Snapshot::from_files(BTreeMap::from([
        ("/data/source".into(), vec![7; 1024 * 1024]),
        ("/data/target".into(), b"replaced".to_vec()),
    ]))
    .unwrap();
    let old_hash = old.tree_hash(); // Populate the immutable blob's Git cache.
    let source = &old.files["/data/source"];
    let mut tx = old.transaction();
    tx.rename("/data/source", "/data/target").unwrap();
    let moved = &tx.view.files["/data/target"];
    assert!(Arc::ptr_eq(&source.bytes, &moved.bytes));
    assert!(Arc::ptr_eq(&source.git_id, &moved.git_id));
    assert_eq!(source.hash(), moved.hash());
    assert!(!tx.view.files.contains_key("/data/source"));
    assert_eq!(old.tree_hash(), old_hash);
    assert_eq!(old.read("/data/target").unwrap(), b"replaced");
    assert_eq!(
        tx.snapshot().tree_hash(),
        snapshot_tree_hash(&tx.snapshot().export()).unwrap()
    );
    tx.write_at("/data/target", 0, b"new").unwrap();
    assert_eq!(&old.read("/data/source").unwrap()[..3], &[7; 3]);
    assert_eq!(&tx.snapshot().read("/data/target").unwrap()[..3], b"new");
}

#[test]
fn rename_noop_and_refusals_preserve_shared_tree() {
    let old = Snapshot::from_files(BTreeMap::from([
        ("/data/source".into(), vec![7; 1024]),
        ("/data/dir/child".into(), vec![]),
    ]))
    .unwrap();
    let mut tx = old.transaction();
    tx.rename("/data/source", "/data/source").unwrap();
    for (from, to, error) in [
        ("/data/missing", "/data/missing", Error::NotFound),
        ("/data/source", "/data/dir", Error::Conflict),
        ("/data/source", "/data/dir/child/nested", Error::Conflict),
        ("/data/source", "/data/source/nested", Error::Conflict),
        ("/data/source", INBOX, Error::PermissionDenied),
        ("/data/source", "/code/new", Error::PermissionDenied),
        ("/data/source", "/logs/new", Error::PermissionDenied),
        ("/data/source", "/data/.git/new", Error::PermissionDenied),
    ] {
        assert_eq!(tx.rename(from, to), Err(error), "{from} -> {to}");
        assert!(Arc::ptr_eq(&old.files, &tx.view.files));
    }
}

#[test]
fn snapshots_share_tree_and_unchanged_content_until_write() {
    let old = Snapshot::from_files(BTreeMap::from([
        ("/data/a".into(), vec![1; 1024]),
        ("/data/b".into(), vec![2; 1024]),
    ]))
    .unwrap();
    let mut tx = old.transaction();
    assert!(Arc::ptr_eq(&old.files, &tx.view.files));
    tx.write("/data/a", b"new").unwrap();
    assert!(!Arc::ptr_eq(&old.files, &tx.view.files));
    assert!(Arc::ptr_eq(
        &old.files["/data/b"].bytes,
        &tx.view.files["/data/b"].bytes
    ));
    assert!(!Arc::ptr_eq(
        &old.files["/data/a"].bytes,
        &tx.view.files["/data/a"].bytes
    ));
}
