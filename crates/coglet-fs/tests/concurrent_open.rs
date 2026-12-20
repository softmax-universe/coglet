use coglet_fs::{DiskStore, Snapshot};
use std::sync::{Arc, Barrier};

#[test]
fn concurrent_first_openers_share_one_recoverable_store() {
    {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("new-store");
        let gate = Arc::new(Barrier::new(32));
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..32)
                .map(|_| {
                    let root = &root;
                    let gate = gate.clone();
                    scope.spawn(move || {
                        gate.wait();
                        DiskStore::open(root)
                    })
                })
                .collect();
            // Join every opener before asserting so failure cannot strand a thread.
            let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
            let stores: Vec<_> = results.into_iter().map(Result::unwrap).collect();
            let snapshot = Snapshot::default();
            let hash = stores[0].flush(&snapshot, None).unwrap();
            for store in stores {
                assert_eq!(store.recover().unwrap().unwrap().tree_hash(), hash);
                assert_eq!(
                    store.flush(&snapshot, None).unwrap_err().kind(),
                    std::io::ErrorKind::AlreadyExists
                );
            }
        });
        assert!(root.join("LOCK").is_file());
    }
}

#[test]
fn open_rejects_files_and_missing_parents() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("file");
    std::fs::write(&root, b"not a directory").unwrap();
    assert!(DiskStore::open(&root).is_err());
    assert!(DiskStore::open(parent.path().join("missing/child")).is_err());
    assert_eq!(std::fs::read(root).unwrap(), b"not a directory");
}
