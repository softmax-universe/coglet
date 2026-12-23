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

#[test]
fn a_record_is_factored_exactly_as_the_difference_to_its_basis() {
    let code = "ab".repeat(1024);
    let state = json!({"runtime":{"files":{"/code/bin/step.wasm":code,"/data/inbox.jsonl":"00","/data/state":"01"}}});
    let files = &state["runtime"]["files"];
    let mut other = files.clone();
    other["/data/state"] = json!("02");
    other["/data/new"] = json!("03");
    let boundary =
        json!([{"path":"/data/inbox.jsonl","before":"00".repeat(99),"after":"00".repeat(100)}]);
    for record in [
        json!({"input_files":files,"output_files":files,"boundary":[],"step":1}),
        json!({"input_files":other,"output_files":files,"boundary":boundary,"failure":null}),
        json!({"input_files":{},"output_files":other}),
        json!({"input_files":null,"step":2}),
        json!({}),
    ] {
        let mut packed = record.clone();
        if let Some(changes) = packed.get_mut("boundary") {
            boundary_fields(changes, files, false).unwrap();
        }
        let basis = super::super::snapshot::record_basis(&state);
        let expected = compact_difference(&basis, &packed);
        assert_eq!(
            super::super::snapshot::record_delta(&state, &record).unwrap(),
            crate::profile_value(&expected, 1).unwrap()
        );
        assert_eq!(apply_compact(&basis, &expected).unwrap(), packed);
    }
}

#[test]
fn nested_changes_name_only_what_differs() {
    let before = json!({"a":{"same":{"x":1},"gone":{},"n":[{"k":1},{"k":2}]},"b":{}});
    let after = json!({"a":{"same":{"x":1},"n":[{"k":1},{"k":3}]},"b":{"new":{}}});
    let delta = compact_difference(&before, &after);
    assert_eq!(
        delta,
        json!({"a":{"gone":[],"n":["array",2,{"1":{"k":[3]}}]},"b":{"new":[{}]}})
    );
    assert_eq!(apply_compact(&before, &delta).unwrap(), after);
    assert_eq!(compact_difference(&after, &after), json!({}));
    assert_eq!(compact_change(&after, &after), None);
    assert_eq!(compact_change(&json!({}), &json!([])), Some(json!([[]])));
}
