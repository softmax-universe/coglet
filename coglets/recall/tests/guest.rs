mod support;
use coglet_memory::recall::{DAY_MS, Store};
use coglet_recall::{MAX_BATCH, MAX_JOURNAL, STATE};
use serde_json::json;
use support::*;
fn reconstructed(h: &Local) -> Store {
    let s = state(h);
    let mut store = Store::new(s.install.config().unwrap()).unwrap();
    for op in &s.history {
        store.apply(op).unwrap();
    }
    assert_eq!(store.digest(), s.digest);
    store
}
#[test]
fn remember_recall_and_forget_persist_across_fresh_instances() {
    let mut h = host();
    for (command, time) in [
        (remember("episode", false), 0),
        (recall(), 0),
        (json!({"op":"forget_faded"}), 1000 * DAY_MS),
    ] {
        let e = append(&mut h, command, time);
        run(&mut h, &[e]).unwrap();
    }
    assert!(reconstructed(&h).is_empty());
    assert_eq!(state(&h).next_index, 3);
    assert_eq!(
        serde_json::to_value(&state(&h).replies).unwrap()[0]["reply"]["dropped"],
        1
    );
}
#[test]
fn recorded_embedding_replays_with_adapter_offline() {
    let mut h = host();
    let mut q = recall();
    q["text"] = json!("");
    q["embedding"] = json!("query");
    for command in [
        remember("episode", true),
        json!({"op":"embed","key":"episode","vector":[10,0]}),
        json!({"op":"embed","key":"query","vector":[10,0]}),
        q,
    ] {
        let e = append(&mut h, command, 0);
        run(&mut h, &[e]).unwrap();
    }
    assert_eq!(reconstructed(&h).get("episode").unwrap().uses, 1);
    let before = h.files[STATE].clone();
    let e = append(&mut h, recall(), 0);
    run(&mut h, &[e]).unwrap();
    assert_ne!(before, h.files[STATE]);
}
#[test]
fn caller_cannot_forge_witness_or_writer() {
    for field in ["writer", "witnesses", "known_by", "now_ms"] {
        let mut h = host();
        let mut c = remember("episode", true);
        c[field] = json!("forged");
        let e = append(&mut h, c, 0);
        assert!(run(&mut h, &[e]).is_err());
        assert!(!h.files.contains_key(STATE));
    }
    let mut h = host();
    let e = append(&mut h, remember("episode", true), 0);
    run(&mut h, &[e]).unwrap();
    let s = reconstructed(&h);
    let m = s.get("episode").unwrap();
    assert_eq!(m.writer, "synthetic-writer");
    assert_eq!(m.known_by.len(), 2);
    assert!(m.known_by.contains("synthetic-reader"));
}
#[test]
fn duplicate_inbox_does_not_touch_stability_twice() {
    let mut h = host();
    let e = append(&mut h, remember("episode", true), 0);
    run(&mut h, &[e]).unwrap();
    let e = append(&mut h, recall(), DAY_MS);
    run(&mut h, std::slice::from_ref(&e)).unwrap();
    let before = h.files.clone();
    let writes = h.writes;
    run(&mut h, &[e]).unwrap();
    assert_eq!(before, h.files);
    assert_eq!(writes, h.writes);
    assert_eq!(reconstructed(&h).get("episode").unwrap().uses, 1);
}
#[test]
fn oversized_or_invalid_batch_rolls_back_cursor_history_and_reply() {
    let mut h = host();
    let e = append(&mut h, remember("episode", true), 0);
    run(&mut h, &[e]).unwrap();
    let e = append(&mut h, recall(), 0);
    let bad = append(&mut h, json!({"op":"unknown"}), 0);
    let before = h.files.clone();
    assert!(run(&mut h, &[e.clone(), bad]).is_err());
    assert_eq!(before, h.files);
    assert!(run(&mut h, &vec![e.clone(); MAX_BATCH + 1]).is_err());
    assert_eq!(before, h.files);
    h.fail_write = true;
    assert!(run(&mut h, &[e]).is_err());
    assert_eq!(before, h.files);
}
#[test]
fn journal_exhaustion_never_truncates_history() {
    let mut h = host();
    for _ in 0..MAX_JOURNAL {
        let e = append(&mut h, json!({"op":"forget_faded"}), 0);
        run(&mut h, &[e]).unwrap();
    }
    let e = append(&mut h, json!({"op":"forget_faded"}), 0);
    let before = h.files.clone();
    assert!(run(&mut h, &[e]).is_err());
    assert_eq!(before, h.files);
    assert_eq!(state(&h).history.len(), MAX_JOURNAL);
}
