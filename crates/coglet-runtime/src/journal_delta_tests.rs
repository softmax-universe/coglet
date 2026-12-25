use super::*;
use crate::cbor;
use crate::journal::DurableStore;
use serde_json::json;
use std::io::Write;

#[test]
fn delta_depth_includes_wal_envelope_and_falls_back_to_full_state() {
    let mut before = json!(0);
    let mut after = json!(1);
    for _ in 0..62 {
        before = json!({"nested":before});
        after = json!({"nested":after});
    }
    let pad = "a".repeat(MIN_DELTA);
    before = json!({"deep":before,"padding":pad});
    after = json!({"deep":after,"padding":pad});
    let (key, _) = encode(Some(&before), &after, MIN_DELTA, false).unwrap();
    assert_eq!(
        key, "state",
        "replacement wrapper exceeds enclosing frame depth"
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("depth.wal");
    let mut store = DurableStore::open(&path).unwrap();
    store.commit(&before, None).unwrap();
    store.commit(&after, None).unwrap();
    drop(store);
    assert_eq!(
        DurableStore::open_completed(&path).unwrap().state(),
        Some(&after)
    );
}

#[test]
fn a_record_too_deep_for_a_delta_is_stored_in_full() {
    let mut deep = json!(0);
    for _ in 0..62 {
        deep = json!({"nested":deep});
    }
    let state = json!({"runtime":{"files":{}}});
    let record = json!({"events":deep,"padding":"a".repeat(20_000)});
    assert!(super::super::snapshot::record_delta(&state, &record, true).is_err());
    let dir = tempfile::tempdir().unwrap();
    let mut store = DurableStore::open(&dir.path().join("deep.wal")).unwrap();
    store.min_delta = 16 * 1024;
    let (raw, _) = store
        .encode_commit(&state, Some(&record), &Default::default())
        .unwrap();
    let frame: Value = coglet_types::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(frame["journal"], record);
}

#[test]
fn delta_materialized_state_budget_is_not_bypassed_by_a_small_edit() {
    let before = json!({"large":"a".repeat(super::super::MAX_TRANSACTION)});
    assert!(
        encode(None, &before, MIN_DELTA, false)
            .unwrap_err()
            .contains("materialized")
    );
    let delta = json!({"tiny":[true]});
    assert!(apply(&before, &delta).unwrap_err().contains("materialized"));
}

#[test]
fn delta_database_exact_bytes_artifact_receipt_and_logs_survive_reopen() {
    use crate::{MockEngine, Runtime};
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let setup = cases.iter().find(|c| c["name"] == "log").unwrap()["steps"][0]["send"].clone();
    let mut runtime = Runtime::from_fixture(&setup).unwrap();
    let result = runtime
        .step(
            &setup["inputs"],
            &mut MockEngine::new(setup["guest_script"].clone()),
        )
        .unwrap();
    let ordinary = result["journal"].clone();
    let mut record = ordinary.clone();
    record["version"] = json!("1.1");
    record["db_before"] = json!(3);
    record["db_after"] = json!(3);
    record["db_schema_version"] = json!(1);
    record["db_catalog_hash"] = json!("a".repeat(64));
    record.as_object_mut().unwrap().remove("record_hash");
    record["record_hash"] = json!(crate::digest(&cbor(&record).unwrap()));
    let exact = cbor(&record).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.wal");
    let mut state = large_state();
    state["runtime"]["files"] = setup["initial_files"].clone();
    let mut store = DurableStore::open(&path).unwrap();
    store.commit(&state, None).unwrap();
    // Produce actual ordered /logs custody from a real runtime step.
    let runtime_state = serde_json::to_value(&runtime).unwrap();
    let entries = runtime_state["files"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(p, _)| p.starts_with("/logs/"))
        .map(|(p, b)| crate::log_stream::LogAppend {
            path: p.clone(),
            file_offset: 0,
            bytes: hex::decode(b.as_str().unwrap()).unwrap(),
        })
        .collect::<Vec<_>>();
    let delta = crate::log_stream::Delta::from_appends(&entries).unwrap();
    state["runtime"]["files"] = runtime_state["files"].clone();
    let artifacts = b"exact prepared publication";
    store
        .commit_database_receipt(&state, &exact, Some(crate::digest(artifacts)), &delta)
        .unwrap();
    let logs = store.log_read(0, 1 << 20).unwrap().to_vec();
    // Ordinary record alongside database history is independently retained.
    store.commit(&state, Some(&ordinary)).unwrap();
    let mut exported = Vec::new();
    store.export_journal(&mut exported).unwrap();
    drop(store);
    assert!(frames(&path)[1].get(STAGED_KEY).is_some());
    let reopened = DurableStore::open_completed(&path).unwrap();
    assert_eq!(reopened.state(), Some(&state));
    assert_eq!(
        reopened.database_record_bytes(0).as_deref(),
        Some(exact.as_slice())
    );
    assert_eq!(
        reopened.database_artifacts_hash(0),
        Some(crate::digest(artifacts).as_str())
    );
    assert_eq!(reopened.records()[1], ordinary);
    assert_eq!(reopened.log_read(0, 1 << 20).unwrap(), logs);
    let mut recovered_export = Vec::new();
    reopened.export_journal(&mut recovered_export).unwrap();
    assert_eq!(recovered_export, exported);
}

fn large_state() -> Value {
    // Three retained copies of a ~1 MiB installed artifact, as in ServiceState's
    // setup/runtime/managed basis. Noncompressible byte identity is irrelevant:
    // unchanged values are omitted, never compressed or regenerated.
    let code = "ab".repeat(1_016_314);
    json!({"runtime":{"files":{"/code/main.wasm":code},"time":0},
        "setup":{"initial_files":{"/code/main.wasm":code}},
        "managed":{"basis":{"/code/main.wasm":code}},
        "queue":[],"dispatches":{},"unresolved_attempt":null})
}

fn frames(path: &std::path::Path) -> Vec<Value> {
    let bytes = std::fs::read(path).unwrap();
    let mut cursor = bytes.as_slice();
    let mut frames = Vec::new();
    while !cursor.is_empty() {
        let n = u32::from_be_bytes(cursor[..4].try_into().unwrap()) as usize;
        frames.push(
            crate::journal::project(&coglet_types::decode_profile(&cursor[4..4 + n]).unwrap(), 0)
                .unwrap(),
        );
        cursor = &cursor[4 + n..];
    }
    frames
}

fn append_frame(path: &std::path::Path, mut frame: Value) {
    frame.as_object_mut().unwrap().remove("hash");
    frame["hash"] = json!(crate::digest(&cbor(&frame).unwrap()));
    let bytes = cbor(&frame).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .unwrap();
    file.write_all(&(bytes.len() as u32).to_be_bytes()).unwrap();
    file.write_all(&bytes).unwrap();
    file.sync_all().unwrap();
}

#[test]
fn delta_roundtrip_literal_keys_deletion_null_arrays_and_type_changes() {
    let cases = [
        (
            json!({"/a~b":{"x":1,"y":2},"gone":true}),
            json!({"/a~b":{"x":null,"new":[]},"z":{}}),
        ),
        (json!({"x":[1,2]}), json!({"x":[2,1]})),
        (json!({"x":1}), json!({"x":{"nested":null}})),
        (json!({"x":{}}), json!({"x":false})),
        (json!(null), json!([1, 2])),
        (json!([1, 2]), json!(null)),
    ];
    for (before, after) in cases {
        assert_eq!(apply(&before, &difference(&before, &after)).unwrap(), after);
    }
    for delta in [
        json!([]),
        json!([1, 2]),
        json!(null),
        json!({"missing":[]}),
        json!({"missing":{}}),
    ] {
        assert!(apply(&json!({}), &delta).is_err(), "{delta}");
    }
    assert!(apply(&json!(1), &json!({"a":[1]})).is_err());
}

#[test]
fn delta_wal_first_intent_shape_stays_below_eo1_headroom_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let mut store = DurableStore::open(&path).unwrap();
    let mut state = large_state();
    store.commit(&state, None).unwrap();
    let bootstrap_bytes = std::fs::metadata(&path).unwrap().len();
    // Includes admission, clock/surface metadata, unknown-attempt reservation,
    // dispatch and retirement. This is a storage-shape test, not device parity.
    for time in 1..=24 {
        state["runtime"]["time"] = json!(time);
        state["queue"] = json!([{"seq":time,"payload":{"input":"capture"}}]);
        state["unresolved_attempt"] = if time == 12 {
            json!({"input":"original"})
        } else {
            Value::Null
        };
        state["dispatches"] = json!({"original":{"envelope_hex":"0123","accepted":time > 12}});
        store.commit(&state, None).unwrap();
    }
    let total = std::fs::metadata(&path).unwrap().len();
    assert!(
        total < 93_948_437,
        "WAL {total} exceeds original free bytes"
    );
    assert!(
        total - bootstrap_bytes < 32_768,
        "unchanged artifact repeated"
    );
    let decoded = frames(&path);
    assert!(decoded[0].get("state").is_some());
    assert!(decoded[1..].iter().all(|f| f.get(STAGED_KEY).is_some()));
    drop(store);
    let mut reopened = DurableStore::open(&path).unwrap();
    assert_eq!(reopened.state(), Some(&state));
    // Prepared release uses the same delta path and rejects a stale basis.
    let release = reopened.prepare_release(state.clone()).unwrap();
    reopened.commit(&state, None).unwrap();
    assert!(
        reopened
            .append_release(release)
            .unwrap_err()
            .contains("stale")
    );
    let release = reopened.prepare_release(state.clone()).unwrap();
    reopened.append_release(release).unwrap();
    drop(reopened);
    assert_eq!(
        DurableStore::open_completed(&path).unwrap().state(),
        Some(&state)
    );
    println!(
        "bootstrap_bytes={bootstrap_bytes} first_intent_shape_wal_bytes={total} headroom_bytes=93948437"
    );
}

#[test]
fn delta_wal_torn_tail_and_pending_admission_preserve_original_basis() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let first = large_state();
    let mut next = first.clone();
    next["unresolved_attempt"] = json!({"original":"fenced"});
    let mut store = DurableStore::open(&path).unwrap();
    store.commit(&first, None).unwrap();
    store.commit(&next, None).unwrap();
    drop(store);
    let complete = std::fs::read(&path).unwrap();
    let last = frames(&path).pop().unwrap();
    let bytes = cbor(&last).unwrap();
    // Every possible cut through an actual delta frame, including its header.
    for cut in 1..bytes.len() + 4 {
        let mut torn = complete.clone();
        let mut tail = (bytes.len() as u32).to_be_bytes().to_vec();
        tail.extend_from_slice(&bytes);
        torn.extend_from_slice(&tail[..cut]);
        std::fs::write(&path, &torn).unwrap();
        assert!(DurableStore::open_completed(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), torn);
        let mut pending = DurableStore::open_pending(&path, false).unwrap();
        assert_eq!(pending.initial_state(), Some(&first));
        assert_eq!(pending.state(), Some(&next));
        assert!(pending.commit(&next, None).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), torn);
        pending.finish_recovery().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), complete);
    }
}

#[test]
fn delta_wal_rejects_forged_chain_missing_basis_and_malformed_delta_without_repair() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let first = large_state();
    let mut store = DurableStore::open(&path).unwrap();
    store.commit(&first, None).unwrap();
    drop(store);
    let original = std::fs::read(&path).unwrap();
    let previous = frames(&path)[0]["hash"].clone();
    for delta in [json!([]), json!({"absent":[]}), json!({"absent":{}})] {
        std::fs::write(&path, &original).unwrap();
        append_frame(
            &path,
            json!({KEY:delta,"journal":null,"previous":previous,
            "log_stream_version":crate::log_stream::VERSION}),
        );
        let before = std::fs::read(&path).unwrap();
        assert!(DurableStore::open(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
    std::fs::write(&path, []).unwrap();
    append_frame(
        &path,
        json!({KEY:{},"journal":null,"previous":null,
        "log_stream_version":crate::log_stream::VERSION}),
    );
    assert!(
        DurableStore::open(&path)
            .err()
            .unwrap()
            .contains("predecessor")
    );
    std::fs::write(&path, &original).unwrap();
    append_frame(
        &path,
        json!({KEY:{},"journal":null,"previous":"wrong",
        "log_stream_version":crate::log_stream::VERSION}),
    );
    assert!(
        DurableStore::open(&path)
            .err()
            .unwrap()
            .contains("checksum/chain")
    );
}

#[test]
fn delta_wal_accepts_legacy_prefix_and_full_fallback_after_delta() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let state = large_state();
    // Genuine pre-marker frame (not a new frame with a null marker).
    append_frame(&path, json!({"state":state,"journal":null,"previous":null}));
    let prefix = std::fs::read(&path).unwrap();
    let mut store = DurableStore::open(&path).unwrap();
    store.commit(&state, None).unwrap();
    store.commit(&json!({"small":true}), None).unwrap();
    drop(store);
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[..prefix.len()], prefix);
    let decoded = frames(&path);
    assert!(decoded[1].get(STAGED_KEY).is_some());
    assert_eq!(decoded[2]["state"], json!({"small":true}));
    assert_eq!(
        DurableStore::open_completed(&path).unwrap().state(),
        Some(&json!({"small":true}))
    );
}
