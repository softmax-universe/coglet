//! Fileless custody exercises the same busy history as checkpoint recovery.
use super::checkpoint::tests::*;
use super::*;
use std::sync::Arc;

fn open_memory(bytes: Option<Arc<[u8]>>, setup: &Value) -> RuntimeService {
    RuntimeService::open_disposable(bytes, setup, 128, catalog()).unwrap()
}
fn bytes(s: &RuntimeService) -> Vec<u8> {
    let mut bytes = Vec::new();
    s.export_store_frames(&mut bytes).unwrap();
    bytes
}

#[test]
fn cloned_setup_preserves_wire_bytes_and_is_copy_on_write() {
    let setup = fixture();
    let runtime = Runtime::from_fixture(&setup).unwrap();
    let mut cloned = runtime.clone();
    assert!(Arc::ptr_eq(&runtime.initial_setup, &cloned.initial_setup));
    let before = serde_json::to_value(&runtime).unwrap();
    assert_eq!(before["initial_setup"], *runtime.initial_setup);
    Arc::make_mut(&mut cloned.initial_setup)["initial_files"]["/data/cow"] = json!("ab");
    assert!(
        runtime.initial_setup["initial_files"]
            .get("/data/cow")
            .is_none()
    );
    assert_eq!(serde_json::to_value(&runtime).unwrap(), before);
    #[cfg(feature = "native-engine")]
    {
        let service = open_memory(None, &setup);
        assert!(Arc::ptr_eq(
            &service.configured_setup,
            &service.state.runtime.initial_setup,
        ));
    }
}

#[test]
fn disposable_busy_history_exact_adoption_checkpoint_and_rewind() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let mut durable = busy(&path);
    let original = std::fs::read(&path).unwrap();
    let mut memory = open_memory(Some(original.clone().into()), &fixture());
    assert_eq!(
        bytes(&memory),
        original,
        "adoption must not bootstrap again"
    );
    assert_eq!(memory.records(), durable.records());
    let mut abi_memory = Vec::new();
    let mut abi_durable = Vec::new();
    memory.store.export_journal(&mut abi_memory).unwrap();
    durable.store.export_journal(&mut abi_durable).unwrap();
    assert_eq!(abi_memory, abi_durable);
    assert_eq!(memory.queued(), durable.queued());
    assert!(memory.take_dispatches(3000).unwrap().is_empty());
    assert_eq!(finish(&mut memory, "1"), finish(&mut durable, "1"));
    assert_eq!(bytes(&memory), std::fs::read(&path).unwrap());
    let checkpoint = memory.checkpoint(Default::default()).unwrap();
    let mut compact = open_memory(None, &checkpoint);
    let cp_bytes = bytes(&compact);
    let reopened = open_memory(Some(cp_bytes.clone().into()), &checkpoint);
    assert_eq!(bytes(&reopened), cp_bytes);
    assert!(reopened.records().is_empty());
    observe(&mut compact, 9);
    step(&mut compact, "3", 9500, json!([])).unwrap();
    // Rewind discards the whole volatile attempt, using the host's last prefix.
    let mut rewind = open_memory(Some(original.clone().into()), &fixture());
    let mut replay = open_memory(Some(original.into()), &fixture());
    assert_eq!(finish(&mut rewind, "1"), finish(&mut replay, "1"));
    let retained = memory.store.state().unwrap().clone();
    let frames = memory.take_store_frames().unwrap();
    assert!(!frames.is_empty());
    assert!(bytes(&memory).is_empty());
    assert_eq!(memory.store.state(), Some(&retained));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn disposable_bootstrap_matches_durable_and_refuses_torn_forged_or_wrong_setup() {
    let setup = fixture();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let durable = open(&path, &setup).unwrap();
    let mut memory = open_memory(None, &setup);
    let bootstrap = bytes(&memory);
    assert_eq!(bootstrap, std::fs::read(&path).unwrap());
    assert_eq!(memory.store.state(), durable.store.state());
    for n in [0, 1, bootstrap.len() - 1] {
        assert!(DurableStore::adopt_disposable(bootstrap[..n].to_vec().into()).is_err());
    }
    let mut forged = bootstrap.clone();
    *forged.last_mut().unwrap() ^= 1;
    assert!(DurableStore::adopt_disposable(forged.into()).is_err());
    let mut wrong = setup.clone();
    wrong["initial_files"]["/data/wrong"] = json!("ab");
    assert!(
        RuntimeService::open_disposable(Some(bootstrap.into()), &wrong, 128, catalog()).is_err()
    );
    // Abort an attempt and retain/export it just like a durable runtime.
    observe(&mut memory, 0);
    let mut script = setup["guest_script"].clone();
    script["termination"] = json!("aborted");
    script["failure"] = json!({"kind":"guest_return","error":{"code":"invalid_argument","message":"nonzero handle","retryable":false}});
    let result = memory.run_next(&setup["inputs"], &mut MockEngine::new(script));
    assert_eq!(result.unwrap().unwrap()["journal"]["status"], "aborted");
    let exported = bytes(&memory);
    let restored = open_memory(Some(exported.clone().into()), &setup);
    assert_eq!(bytes(&restored), exported);
    assert_eq!(restored.records(), memory.records());
}
