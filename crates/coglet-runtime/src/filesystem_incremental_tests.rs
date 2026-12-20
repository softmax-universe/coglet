use super::*;

#[test]
fn single_path_update_matches_full_validation_and_invalidates_caches() {
    let original = Snapshot::new(BTreeMap::from([
        ("/code/bin/step.wasm".into(), "ab".repeat(1024 * 1024)),
        ("/data/parent/child".into(), "01".into()),
        ("/data/existing".into(), "02".into()),
    ]))
    .unwrap();
    let hash = original.tree_hash().unwrap();
    #[cfg(feature = "native-engine")]
    original.decoded_fs().unwrap();
    for (path, after) in [
        ("/data/existing", Some("abcd")),
        ("/data/new", Some("")),
        ("/data/existing", None),
        ("/data/absent", None),
        ("/data/parent", Some("00")),
        ("/data/existing/child", Some("00")),
        ("/data/inbox.jsonl/child", Some("00")),
        ("/data/runtime", Some("00")),
        ("/data/../bad", Some("00")),
        ("/data/new", Some("a")),
        ("/data/new", Some("AB")),
        ("/data/new", Some("é")),
        (crate::heard::PATH, Some("00")),
        (coglet_types::work_clock::PROJECTION_PATH, Some("00")),
    ] {
        let mut files = original.files().clone();
        if let Some(bytes) = after {
            files.insert(path.into(), bytes.into());
        } else {
            files.remove(path);
        }
        let full = Snapshot::new(files);
        let incremental = original.with_path(path, after);
        assert_eq!(incremental.is_ok(), full.is_ok(), "{path}/{after:?}");
        if let (Ok(incremental), Ok(full)) = (incremental, full) {
            assert_eq!(incremental, full);
            assert_eq!(incremental.tree_hash().unwrap(), full.tree_hash().unwrap());
            #[cfg(feature = "native-engine")]
            assert_eq!(incremental.decoded_fs().unwrap().export(), *full.files());
        }
        assert_eq!(original.tree_hash().unwrap(), hash);
    }
    let next = original.with_path("/data/new", Some("00")).unwrap();
    assert!(std::sync::Arc::ptr_eq(&original.3, &next.3));
    let inbox = original.with_path("/data/inbox.jsonl", Some("")).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&original.3, &inbox.3));
}
