use super::*;
use serde_json::json;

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
