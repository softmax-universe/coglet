include!("guest.rs");

fn influenced(episode: u64, text: &str, limit: usize) -> Value {
    json!({"version":1,"command":{"op":"influence_query","episode":episode,"text":text,"limit":limit}})
}
fn outcome(episode: u64, id: &str, revision: u64, score: i32) -> Value {
    json!({"version":1,"command":{"op":"influence_feedback","episode":episode,"id":id,"revision":revision,"score_permille":score}})
}
fn submit(h: &mut Overlay, command: Value) {
    let n = h
        .files
        .get("/data/inbox.jsonl")
        .map_or(0, |b| b.iter().filter(|&&c| c == b'\n').count() as u64);
    let e = inbox(h, n, command);
    run(h, &[e]).unwrap();
}
fn snapshot(h: &Overlay) -> Value {
    serde_json::from_slice(&h.files[STATE]).unwrap()
}
fn influence_bytes(h: &Overlay) -> String {
    snapshot(h)["influence"].as_str().unwrap().into()
}
fn ranked(h: &Overlay) -> Value {
    serde_json::from_slice::<Value>(&h.files[CANDIDATES]).unwrap()["influence"][0]["candidates"]
        .clone()
}
fn two_records() -> Overlay {
    let mut h = host();
    submit(&mut h, write(record("local", Origin::Local), None));
    h
}
fn refused_unchanged(h: &Overlay, command: Value) {
    let mut h = h.clone();
    let n = snapshot(&h)["next_index"].as_u64().unwrap();
    let e = inbox(&mut h, n, command);
    let before = h.files.clone();
    h.writes.clear();
    // Refusal is validated before even the first staged write.
    assert!(wake(&mut Context::new(&mut h, 0, 0, 0), &[e]).is_err());
    assert!(h.writes.is_empty());
    assert_eq!(h.files, before);
}
#[test]
fn influence_guest_fifty_outcomes_demote_without_text_mutation_and_restart() {
    let mut h = two_records();
    let original_index = snapshot(&h)["index"].clone();
    assert!(snapshot(&h).get("influence").is_none());
    for episode in 1..=50 {
        submit(&mut h, influenced(episode, "blue moon", 8));
        submit(&mut h, outcome(episode, "imported", 1, -1000));
        // Fresh host and Context reconstructed solely from persisted files.
        h = Overlay {
            files: h.files.clone(),
            ..Default::default()
        };
    }
    submit(&mut h, influenced(51, "blue moon", 8));
    assert_eq!(
        ranked(&h),
        json!([
            {"id":"local","revision":1,"weight_ppm":0},
            {"id":"imported","revision":1,"weight_ppm":-925925}
        ])
    );
    assert_eq!(snapshot(&h)["index"], original_index);
    let restored =
        coglet_memory::influence::Ledger::decode(influence_bytes(&h).as_bytes()).unwrap();
    assert_eq!(restored.weight_ppm("imported", 1), -925925);
    // Ordinary query is still ID-ordered and has exactly its original shape.
    submit(&mut h, query());
    let out: Value = serde_json::from_slice(&h.files[CANDIDATES]).unwrap();
    assert!(out.get("influence").is_none());
    assert_eq!(
        out["replies"][0]["candidates"],
        json!([{"id":"imported","revision":1},{"id":"local","revision":1}])
    );
    assert_eq!(snapshot(&h)["index"], original_index);
}
#[test]
fn influence_guest_feedback_exact_binding_replay_and_batch_refusal_are_atomic() {
    let mut h = two_records();
    submit(&mut h, influenced(1, "blue", 1)); // only imported is served
    for cmd in [
        outcome(2, "imported", 1, 1),
        outcome(1, "local", 1, 1),
        outcome(1, "absent", 1, 1),
        outcome(1, "imported", 2, 1),
        outcome(1, "imported", 1, 1001),
        influenced(1, "blue", 8),
        influenced(0, "blue", 8),
        json!({"version":1,"command":{"op":"influence_query","episode":2,"text":"blue","limit":8,"candidates":[{"id":"injected","revision":1}]}}),
    ] {
        refused_unchanged(&h, cmd);
    }
    submit(&mut h, outcome(1, "imported", 1, -1000));
    refused_unchanged(&h, outcome(1, "imported", 1, -1000));
    refused_unchanged(&h, outcome(1, "imported", 1, 1000));
    let n = snapshot(&h)["next_index"].as_u64().unwrap();
    let a = inbox(&mut h, n, influenced(2, "blue", 8));
    let b = inbox(&mut h, n + 1, outcome(2, "absent", 1, 1));
    h.writes.clear();
    let before = h.files.clone();
    assert!(wake(&mut Context::new(&mut h, 0, 0, 0), &[a, b]).is_err());
    assert!(h.writes.is_empty());
    assert_eq!(before, h.files);
}
#[test]
fn influence_guest_only_current_index_candidates_and_current_revisions() {
    let mut h = two_records();
    submit(&mut h, influenced(1, "blue", 8));
    submit(&mut h, outcome(1, "local", 1, 1000));
    submit(&mut h, influenced(2, "blue", 1));
    // Positive weight cannot inject local beyond Index::query's already-limited set.
    assert_eq!(
        ranked(&h),
        json!([{"id":"imported","revision":1,"weight_ppm":0}])
    );
    submit(&mut h, influenced(3, "nonmatching", 8));
    assert_eq!(ranked(&h), json!([]));
    refused_unchanged(&h, outcome(3, "local", 1, 1000));
    let mut r = record("local", Origin::Local);
    r.revision = 2;
    submit(&mut h, write(r, Some(1)));
    refused_unchanged(&h, outcome(1, "local", 1, 1000));
    submit(&mut h, influenced(4, "blue", 8));
    assert_eq!(
        ranked(&h)[1],
        json!({"id":"local","revision":2,"weight_ppm":0})
    );
}
#[test]
fn influence_guest_bounded_history_eviction_and_duplicate_wake() {
    let mut h = host();
    submit(&mut h, influenced(1, "blue", 8));
    submit(&mut h, outcome(1, "imported", 1, -1000));
    for episode in 2..=270 {
        submit(&mut h, influenced(episode, "blue", 8));
    }
    let bytes = influence_bytes(&h);
    let l = coglet_memory::influence::Ledger::decode(bytes.as_bytes()).unwrap();
    assert_eq!(
        l.retained_episodes(),
        coglet_memory::influence::MAX_EPISODES
    );
    assert_eq!(l.tracked_records(), 1);
    assert!(bytes.len() < coglet_memory::influence::MAX_LEDGER_BYTES);
    assert!(h.files[STATE].len() < coglet_memory_guest::MAX_STATE_BYTES);
    assert!(l.evicted_through() >= 1);
    assert_eq!(l.weight_ppm("imported", 1), -200000);
    refused_unchanged(&h, outcome(1, "imported", 1, -1000));
    refused_unchanged(&h, influenced(1, "blue", 8));
    let e: Event = serde_json::from_value(json!({"source":SOURCE,"seq":0,"logical_time":0,"kind":"runtime.inbox","payload":{"index":0,"id":format!("{:032x}",0)},"correlation_id":format!("{:032x}",0)})).unwrap();
    let before = h.files.clone();
    run(&mut h, &[e]).unwrap();
    assert_eq!(h.files, before);
}
#[test]
fn influence_guest_failed_output_rolls_back_and_corrupt_ledger_refuses() {
    let mut h = two_records();
    submit(&mut h, influenced(1, "blue", 8));
    let n = snapshot(&h)["next_index"].as_u64().unwrap();
    let e = inbox(&mut h, n, outcome(1, "local", 1, 1000));
    let before = h.files.clone();
    h.fail_output = true;
    assert!(run(&mut h, std::slice::from_ref(&e)).is_err());
    assert_eq!(h.files, before);
    h.fail_output = false;
    run(&mut h, &[e]).unwrap();
    // Preserve outer canonical field order but corrupt inner canonical ledger.
    let bytes = String::from_utf8(h.files[STATE].clone()).unwrap();
    let bad = bytes.replace("\\\"last_episode\\\":1", "\\\"last_episode\\\":0");
    assert_ne!(bytes, bad);
    h.files.insert(STATE.into(), bad.into_bytes());
    let n = snapshot(&h)["next_index"].as_u64().unwrap();
    let e = inbox(&mut h, n, query());
    assert!(run(&mut h, &[e]).is_err());
}
