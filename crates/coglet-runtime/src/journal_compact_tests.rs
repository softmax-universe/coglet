use super::*;
use serde_json::json;

#[test]
fn compact_splices_roundtrip_unicode_append_truncate_and_type_changes() {
    let prefix = "😀é".repeat(100);
    for (old, new) in [
        (format!("{prefix}old尾"), format!("{prefix}new尾")),
        (prefix.clone(), format!("{prefix}appended")),
        (format!("{prefix}truncated"), prefix.clone()),
        (format!("old{prefix}"), format!("new{prefix}")),
    ] {
        let before = json!({"text":old});
        let after = json!({"text":new});
        let delta = compact_difference(&before, &after);
        assert_eq!(apply_compact(&before, &delta).unwrap(), after);
    }
    for delta in [
        json!([1, 0, ""]),
        json!([0, 99999, ""]),
        json!([-1, 0, ""]),
        json!([0, 0, 1]),
    ] {
        assert!(apply_compact(&json!("😀"), &delta).is_err());
    }
}

#[test]
fn ordinary_state_packing_borrows_and_roundtrips_without_copying_payloads() {
    let before = json!({"runtime":{"files":{"/code/bin/step.wasm":"ab".repeat(1024*1024)},"step":0,"unresolved_attempt":null},"staged_boundary":null});
    assert!(matches!(packed(&before), std::borrow::Cow::Borrowed(_)));
    let mut after = before.clone();
    after["runtime"]["step"] = json!(1);
    let (key, encoded) = encode(Some(&before), &after, MIN_DELTA).unwrap();
    assert_eq!(key, STAGED_KEY);
    assert!(coglet_types::encode_profile(&encoded).unwrap().len() < 1024);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("borrowed.wal");
    let mut store = super::super::DurableStore::open(&path).unwrap();
    store.commit(&before, None).unwrap();
    store.commit(&after, None).unwrap();
    drop(store);
    assert_eq!(
        super::super::DurableStore::open(&path).unwrap().state(),
        Some(&after)
    );
}

#[test]
fn staged_code_update_and_removal_survive_v2_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let mut state = json!({"runtime":{"files":{"/code/bin/step.wasm":"ab".repeat(1024*1024)}},"staged_boundary":null});
    let mut store = super::super::DurableStore::open(&path).unwrap();
    store.commit(&state, None).unwrap();
    state["staged_boundary"] = json!({"runtime":state["runtime"]});
    state["staged_boundary"]["runtime"]["files"]["/code/bin/step.wasm"] =
        json!("cd".repeat(1024 * 1024));
    store.commit(&state, None).unwrap();
    drop(store);
    let mut store = super::super::DurableStore::open(&path).unwrap();
    assert_eq!(store.state(), Some(&state));
    state["runtime"] = state["staged_boundary"]["runtime"].take();
    state["staged_boundary"] = Value::Null;
    store.commit(&state, None).unwrap();
    state["runtime"]["files"]
        .as_object_mut()
        .unwrap()
        .remove("/code/bin/step.wasm");
    store.commit(&state, None).unwrap();
    drop(store);
    assert_eq!(
        super::super::DurableStore::open_completed(&path)
            .unwrap()
            .state(),
        Some(&state)
    );
}
