use super::*;
use serde_json::json;

#[test]
fn factored_record_budget_rejection_preserves_reopenable_wal() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let case = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "no-effects")
        .unwrap();
    let template = case["steps"][1]["expect"]["journal"].clone();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let mut store = DurableStore::open(&path).unwrap();
    // Each snapshot fits in the state budget; their pair crosses the record
    // budget. Exercise both sides and ensure rejection appends no bytes.
    for (bytes, accepted) in [
        (MAX_TRANSACTION / 2 - 8192, true),
        (MAX_TRANSACTION / 2 + 8192, false),
    ] {
        let files = json!({"/code/bin/step.wasm":"ab".repeat(bytes / 2)});
        let state = json!({"runtime":{"files":files}});
        let mut record = template.clone();
        record["input_files"] = files.clone();
        record["output_files"] = files;
        record.as_object_mut().unwrap().remove("record_hash");
        record["record_hash"] = json!(digest(&cbor(&record).unwrap()));
        store.commit(&state, None).unwrap();
        let before = std::fs::metadata(&path).unwrap().len();
        let result = store.commit(&state, Some(&record));
        if accepted {
            result.unwrap();
        } else {
            assert!(result.unwrap_err().contains("materialized WAL record"));
            assert_eq!(std::fs::metadata(&path).unwrap().len(), before);
        }
        drop(store);
        store = DurableStore::open(&path).unwrap();
        assert_eq!(store.state(), Some(&state));
        assert_eq!(store.records().len(), 1);
    }
}

#[test]
fn staged_runtime_250_steps_do_not_repeat_installed_code() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let code = "ab".repeat(3 * 1024 * 1024);
    let mut state = json!({"runtime":{"files":{"/code/bin/step.wasm":code},"time":0},
        "staged_boundary":null});
    let mut store = DurableStore::open(&path).unwrap();
    store.commit(&state, None).unwrap();
    let mut early = std::time::Duration::ZERO;
    let mut late = early;
    for step in 0..250 {
        let start = std::time::Instant::now();
        state["staged_boundary"] = json!({"changes":[{"step":step}],"runtime":state["runtime"]});
        state["staged_boundary"]["runtime"]["time"] = json!(step + 1);
        store.commit(&state, None).unwrap();
        state["runtime"] = state["staged_boundary"]["runtime"].take();
        state["staged_boundary"] = Value::Null;
        store.commit(&state, None).unwrap();
        let elapsed = start.elapsed();
        if step < 50 {
            early += elapsed;
        }
        if step >= 200 {
            late += elapsed;
        }
        let bytes = std::fs::metadata(&path).unwrap().len();
        assert!(
            bytes < 20 * 1024 * 1024,
            "step {step}: WAL grew to {bytes} bytes"
        );
    }
    // Broad noise allowance; detect growth with history, not machine speed.
    assert!(
        late < early * 4 + std::time::Duration::from_millis(100),
        "early={early:?} late={late:?}"
    );
    let bytes = std::fs::metadata(&path).unwrap().len();
    drop(store);
    assert_eq!(
        DurableStore::open_completed(&path).unwrap().state(),
        Some(&state)
    );
    println!("250 steps / 501 frames: {bytes} bytes; first50={early:?} last50={late:?}");
}
