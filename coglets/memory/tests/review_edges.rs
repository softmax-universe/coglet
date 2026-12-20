// Committed repair regressions ported from independent review; select review_.
include!("guest.rs");

#[test]
fn review_skipped_and_out_of_order_wakes_refuse_without_staging() {
    let mut h = host();
    let a = inbox(&mut h, 0, query());
    let b = inbox(&mut h, 1, query());
    let c = inbox(&mut h, 2, query());
    for batch in [
        vec![b.clone()],
        vec![b.clone(), a.clone()],
        vec![a.clone(), c],
    ] {
        let before = h.files.clone();
        assert!(wake(&mut Context::new(&mut h, 0, 0, 0), &batch).is_err());
        assert!(h.writes.is_empty());
        assert_eq!(h.files, before);
    }
    run(&mut h, &[a, b]).unwrap();
}

#[test]
fn review_duplicate_batch_and_retry_preserve_exact_output() {
    let mut h = host();
    let a = inbox(&mut h, 0, write(record("local", Origin::Local), None));
    let b = inbox(&mut h, 1, query());
    run(&mut h, &[a.clone(), a.clone(), b.clone(), b.clone()]).unwrap();
    let before = h.files.clone();
    run(&mut h, &[b, a]).unwrap();
    assert_eq!(h.files, before);
    let output: Value = serde_json::from_slice(&h.files[CANDIDATES]).unwrap();
    assert_eq!(output["replies"].as_array().unwrap().len(), 1);
}

#[test]
fn review_closed_binding_and_noncanonical_rows_refuse() {
    for mutation in ["id", "sender", "index", "extra", "whitespace"] {
        let mut h = host();
        let e = inbox(&mut h, 0, query());
        let mut row: Value = serde_json::from_slice(&h.files["/data/inbox.jsonl"]).unwrap();
        match mutation {
            "id" => row["id"] = json!("ffffffffffffffffffffffffffffffff"),
            "sender" => {
                row["sender"] =
                    json!("coglet:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
            }
            "index" => row["index"] = json!(1),
            "extra" => row["surprise"] = json!(true),
            _ => {}
        }
        let mut bytes = serde_json::to_vec(&row).unwrap();
        if mutation == "whitespace" {
            bytes.insert(0, b' ');
        }
        bytes.push(b'\n');
        h.files.insert("/data/inbox.jsonl".into(), bytes);
        assert!(
            wake(&mut Context::new(&mut h, 0, 0, 0), &[e]).is_err(),
            "{mutation}"
        );
        assert!(h.writes.is_empty());
    }
}

#[test]
fn review_batch_and_command_bounds_refuse() {
    let mut h = host();
    let e = inbox(&mut h, 0, query());
    assert!(wake(&mut Context::new(&mut h, 0, 0, 0), &vec![e; 17]).is_err());
    assert!(h.writes.is_empty());
    let mut h = host();
    let e = inbox(
        &mut h,
        0,
        json!({"version":1,"command":{"op":"query","text":"a".repeat(17000),"limit":1}}),
    );
    assert!(wake(&mut Context::new(&mut h, 0, 0, 0), &[e]).is_err());
    assert!(h.writes.is_empty());
}

#[test]
fn review_missing_state_with_retained_candidates_must_refuse() {
    let mut h = host();
    let e = inbox(&mut h, 0, write(record("local", Origin::Local), None));
    run(&mut h, std::slice::from_ref(&e)).unwrap();
    h.files.remove(STATE);
    let before = h.files.clone();
    let mut manage = e;
    manage.kind = "runtime.manage_step".into();
    let result = run(&mut h, &[manage]);
    assert!(
        result.is_err(),
        "partial state accepted: restored seed, reset cursor, lost local record; new state={}",
        String::from_utf8_lossy(&h.files[STATE])
    );
    assert_eq!(before, h.files);
}

#[test]
fn review_missing_candidates_duplicate_must_refuse() {
    let mut h = host();
    let e = inbox(&mut h, 0, query());
    run(&mut h, std::slice::from_ref(&e)).unwrap();
    h.files.remove(CANDIDATES);
    assert!(
        run(&mut h, &[e]).is_err(),
        "incomplete committed pair accepted as successful no-op"
    );
}

#[test]
fn review_corrupt_candidates_duplicate_must_refuse() {
    let mut h = host();
    let e = inbox(&mut h, 0, query());
    run(&mut h, std::slice::from_ref(&e)).unwrap();
    h.files.insert(CANDIDATES.into(), b"not-json".to_vec());
    assert!(
        run(&mut h, &[e]).is_err(),
        "corrupt candidate artifact survives successful retry"
    );
}

#[test]
fn review_cursor_past_retained_inbox_must_refuse() {
    let mut h = host();
    let e = inbox(&mut h, 0, query());
    run(&mut h, std::slice::from_ref(&e)).unwrap();
    let state = String::from_utf8(h.files[STATE].clone()).unwrap();
    let candidates = String::from_utf8(h.files[CANDIDATES].clone()).unwrap();
    let candidates =
        candidates.replacen("\"next_index\":1", "\"next_index\":18446744073709551615", 1);
    let old_binding =
        serde_json::to_string(&String::from_utf8(h.files[CANDIDATES].clone()).unwrap()).unwrap();
    let new_binding = serde_json::to_string(&candidates).unwrap();
    let state = state
        .replacen("\"next_index\":1", "\"next_index\":18446744073709551615", 1)
        .replace(&old_binding, &new_binding);
    h.files.insert(STATE.into(), state.into_bytes());
    h.files.insert(CANDIDATES.into(), candidates.into_bytes());
    let before = h.files.clone();
    let mut manage = e.clone();
    manage.kind = "runtime.manage_step".into();
    assert!(run(&mut h, &[manage]).is_err());
    assert_eq!(before, h.files);
    assert!(
        run(&mut h, &[e]).is_err(),
        "impossible cursor silently swallows all wakes"
    );
}

#[test]
fn review_paired_candidate_schema_binding_and_bounds_refuse() {
    for mutation in [
        "extra",
        "nested_extra",
        "too_many",
        "revision",
        "order",
        "noncanonical",
        "oversized",
        "stale",
    ] {
        let mut h = host();
        let e = inbox(&mut h, 0, query());
        run(&mut h, std::slice::from_ref(&e)).unwrap();
        let old = String::from_utf8(h.files[CANDIDATES].clone()).unwrap();
        let mut value: Value = serde_json::from_str(&old).unwrap();
        match mutation {
            "extra" => value["extra"] = json!(true),
            "nested_extra" => value["replies"][0]["candidates"][0]["extra"] = json!(true),
            "too_many" => value["replies"] = json!(vec![value["replies"][0].clone(); 17]),
            "revision" => value["replies"][0]["candidates"][0]["revision"] = json!(0),
            "order" => {
                value["replies"][0]["candidates"] =
                    json!([{"id":"z","revision":1},{"id":"a","revision":1}])
            }
            "stale" => value["next_index"] = json!(0),
            _ => {}
        }
        // Preserve struct field order from the real output for semantic cases.
        let mut new = match mutation {
            "revision" => old.replace("\"revision\":1", "\"revision\":0"),
            "stale" => old.replace("\"next_index\":1", "\"next_index\":0"),
            _ => serde_json::to_string(&value).unwrap(),
        };
        if mutation == "noncanonical" {
            new.insert(0, ' ');
        }
        if mutation == "oversized" {
            new = " ".repeat(65537);
        }
        let state = String::from_utf8(h.files[STATE].clone()).unwrap();
        let state = state.replace(
            &serde_json::to_string(&old).unwrap(),
            &serde_json::to_string(&new).unwrap(),
        );
        h.files.insert(STATE.into(), state.into_bytes());
        h.files.insert(CANDIDATES.into(), new.into_bytes());
        let before = h.files.clone();
        assert!(run(&mut h, &[e]).is_err(), "{mutation}");
        assert_eq!(h.files, before, "{mutation}");
    }
}

#[test]
fn review_fresh_manage_initializes_and_healthy_manage_preserves_pair() {
    let mut h = host();
    let e = Event {
        kind: "runtime.manage_step".into(),
        ..inbox(&mut h, 0, query())
    };
    run(&mut h, std::slice::from_ref(&e)).unwrap();
    let before = h.files.clone();
    run(&mut h, &[e]).unwrap();
    assert_eq!(h.files, before);
}
