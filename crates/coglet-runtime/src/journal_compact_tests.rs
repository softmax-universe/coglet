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
    assert!(matches!(
        packed(&before, Basis::Files),
        std::borrow::Cow::Borrowed(_)
    ));
    let mut after = before.clone();
    after["runtime"]["step"] = json!(1);
    let (key, encoded) = encode(Some(&before), &after, MIN_DELTA, false).unwrap();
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

/// The state after each of `n` admissions of one batch, and the changes of all.
fn a_batch(n: usize) -> (Vec<Value>, Value) {
    let inbox = "/data/inbox.jsonl";
    let mut text = "ab".repeat(1024);
    let mut state = json!({"runtime":{"files":{inbox:text},"unresolved_attempt":null},
        "staged_boundary":null});
    let (mut states, mut changes) = (vec![state.clone()], Vec::new());
    for i in 0..n {
        let before = text.clone();
        text += &format!("{i:04x}").repeat(256);
        changes.push(json!({"path":inbox,"before":before,"after":text}));
        state["staged_boundary"] = json!({"changes":changes,"runtime":{"files":{inbox:text},
            "unresolved_attempt":null}});
        states.push(state.clone());
    }
    (states, json!(changes))
}

#[test]
fn a_batch_of_admissions_takes_what_it_admits_once_per_change() {
    let (states, changes) = a_batch(100);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("batch.wal");
    let mut store = super::super::DurableStore::open(&path).unwrap();
    store.min_delta = 1024;
    store.chain = true;
    let mut sizes = Vec::new();
    for state in &states {
        store.commit(state, None).unwrap();
        sizes.push(std::fs::metadata(&path).unwrap().len());
    }
    drop(store);
    let taken: Vec<u64> = sizes.windows(2).map(|s| s[1] - s[0]).collect();
    // Each admits 1 KiB, and the inbox has 102 KiB in the end.
    assert!(taken.iter().all(|t| *t < 3 * 1024), "{taken:?}");
    let store = super::super::DurableStore::open_completed(&path).unwrap();
    assert_eq!(store.state(), states.last());

    let files = &states[0]["runtime"]["files"];
    let record = json!({"input_files":files,"output_files":files,"boundary":changes});
    let (key, delta) = super::super::snapshot::record_delta(&states[0], &record, true).unwrap();
    assert_eq!(key, super::super::snapshot::CHAINED_KEY);
    assert!(coglet_types::encode_profile(&delta).unwrap().len() < 100 * 2 * 1024);
}

#[test]
fn boundary_changes_come_back_from_either_basis() {
    let (states, _) = a_batch(3);
    let files = json!({"/a":"ab".repeat(100),"/b":"cd".repeat(100)});
    let grown = format!("{}ef", "ab".repeat(100));
    let changes = json!([
        {"path":"/a","before":"ab".repeat(100),"after":grown},
        {"path":"/b","before":"cd".repeat(100),"after":null},
        {"path":"/a","before":grown,"after":format!("{grown}01")},
        {"path":"/new","before":null,"after":"00"},
        {"path":"/b","after":"cd".repeat(101)},
        {"path":"/new","before":"00"},
        {"path":"/a","before":format!("{grown}01"),"after":"23"},
        {"step":1},
    ]);
    for against in [Basis::Files, Basis::Chain] {
        let mut packed = changes.clone();
        boundary_fields(&mut packed, &files, false, against).unwrap();
        assert_ne!(packed, changes);
        boundary_fields(&mut packed, &files, true, against).unwrap();
        assert_eq!(packed, changes);
        let mut state = states[0].clone();
        for next in &states[1..] {
            let delta = compact_difference(
                &super::packed(&state, against),
                &super::packed(next, against),
            );
            state = apply_staged(&state, &delta, against).unwrap();
            assert_eq!(state, *next);
        }
    }
}

#[test]
fn a_single_change_is_written_as_before() {
    let (states, changes) = a_batch(1);
    let (key, _) = encode(Some(&states[0]), &states[1], 1024, true).unwrap();
    assert_eq!(key, STAGED_KEY);
    let files = &states[0]["runtime"]["files"];
    let record = json!({"input_files":files,"output_files":files,"boundary":changes});
    let (key, _) = super::super::snapshot::record_delta(&states[0], &record, true).unwrap();
    assert_eq!(key, super::super::snapshot::KEY);

    // So are several, unless the host says that all who read them can.
    let (states, changes) = a_batch(3);
    let record = json!({"input_files":files,"output_files":files,"boundary":changes});
    for (chain, keys) in [
        (false, (STAGED_KEY, super::super::snapshot::KEY)),
        (true, (CHAINED_KEY, super::super::snapshot::CHAINED_KEY)),
    ] {
        let (state, _) = encode(Some(&states[2]), &states[3], 1024, chain).unwrap();
        let (step, _) = super::super::snapshot::record_delta(&states[0], &record, chain).unwrap();
        assert_eq!((state, step), keys);
    }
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
            boundary_fields(changes, files, false, Basis::Files).unwrap();
        }
        let basis = super::super::snapshot::record_basis(&state);
        let expected = compact_difference(&basis, &packed);
        assert_eq!(
            super::super::snapshot::record_delta(&state, &record, true).unwrap(),
            (
                super::super::snapshot::KEY,
                crate::profile_value(&expected, 1).unwrap()
            )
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
