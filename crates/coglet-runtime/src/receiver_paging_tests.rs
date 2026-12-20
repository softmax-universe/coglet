use super::*;

#[test]
fn committed_record_pages_reuse_exact_bytes_but_not_snapshot_metadata_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let setup = setup();
    let mut original = service(&path, &setup, 8);
    recovery::prepared(&mut original, &setup);
    let mut inputs = setup["inputs"].clone();
    inputs["events"] = json!([original.state.router.events().next().unwrap().clone()]);
    original.manage_executing = true;
    original
        .run_next(&inputs, &mut MockEngine::new(setup["guest_script"].clone()))
        .unwrap()
        .unwrap();
    let step = original.records()[0]["step"].as_u64().unwrap();
    let expected = serde_json::to_vec(&original.records()[0]).unwrap();
    let first = original.receiver_record_bytes(step).unwrap();
    let second = original.receiver_record_bytes(step).unwrap();
    assert!(
        std::sync::Arc::ptr_eq(&first, &second),
        "not a new serialization per page"
    );
    assert_eq!(*first, expected);
    let mut offset = 0;
    let mut assembled = Vec::new();
    loop {
        let page = original
            .receiver_read(&format!("@step/{step}"), offset, 17)
            .unwrap();
        assembled.extend_from_slice(page["text"].as_str().unwrap().as_bytes());
        offset = page["next_offset"].as_u64().unwrap();
        if page["eof"] == true {
            break;
        }
    }
    assert_eq!(assembled, expected);
    assert_eq!(
        original.receiver_read("@step/00", 0, 17).unwrap_err(),
        "permission_denied"
    );
    assert!(
        original
            .receiver_read(&format!("@step/{step}"), u64::MAX, 17)
            .is_err()
    );
    assert_eq!(
        original.receiver_record_bytes(step + 1).unwrap_err(),
        "not_found"
    );
    let mutation = write(&original, &setup, 70, "fresh snapshot metadata");
    original.receiver_admit(&mutation).unwrap();
    original
        .receiver_apply(mutation["correlation_id"].as_str().unwrap(), &|| Ok(()))
        .unwrap();
    let page = original
        .receiver_read(&format!("@step/{step}"), 0, 17)
        .unwrap();
    assert_eq!(
        page["snapshot_hash"],
        original.receiver_snapshot().files.tree_hash().unwrap()
    );
    assert!(std::sync::Arc::ptr_eq(
        &first,
        &original.receiver_record_bytes(step).unwrap()
    ));
    drop(original);
    let reopened = RuntimeService::open(&path, &setup, 8).unwrap();
    assert!(reopened.receiver_record_cache.lock().unwrap().is_none());
    assert_eq!(*reopened.receiver_record_bytes(step).unwrap(), expected);
}
