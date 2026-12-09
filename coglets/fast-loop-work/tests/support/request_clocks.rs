//! Request-bound projection mode; synthetic ABI Host, not native authorization.
use super::*;
use coglet_fast_loop_work::{PROJECTION_PATH, RequestClock, RequestClocks};
fn install(s: &mut Sim, table: &RequestClocks) {
    // Canonical JSON Value encoding matches the runtime boundary projection.
    put(s, PROJECTION_PATH, &serde_json::to_value(table).unwrap());
}
fn bound(event: &Event, mapping: ClockMapping) -> RequestClock {
    RequestClock {
        body: serde_json::to_value(event).unwrap()["payload"].clone(),
        correlation: event.correlation_id.clone(),
        mapping,
    }
}
fn event(id: u64, origin: u64, kind: &str) -> Event {
    let mut e = assign(id);
    e.payload.insert("deadline".into(), (origin + 100).into());
    e.payload.insert("kind".into(), kind.into());
    e
}
#[test]
fn request_bound_successive_requests_keep_original_tuple_and_independent_mapping() {
    for (origin, local) in [
        (378_159_776_647, 105_118_250_710),
        (105_118_250_710, 378_159_776_647),
    ] {
        let mut s = sim();
        let a = event(1, origin, "remember");
        let mut table = RequestClocks::default();
        table
            .requests
            .insert(format!("{:032x}", 1), bound(&a, mapping(origin, local)));
        install(&mut s, &table);
        run(&mut s, 1, local, std::slice::from_ref(&a)).unwrap();
        assert_eq!(s.actions.len(), 1);
        for k in [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
        ] {
            assert_eq!(
                s.actions[0]["args"][k],
                serde_json::to_value(&a).unwrap()["payload"][k]
            );
        }
        assert_eq!(s.actions[0]["deadline"], local + 100);
        assert_eq!(s.actions[0]["correlation_id"], a.correlation_id);
        // A is expired; B receives a DIFFERENT native-domain mapping. A's old
        // row must not globally poison B, nor may B lend A a fresh deadline.
        let b = event(2, origin + 200, "recall");
        let mut m = mapping(origin + 200, local + 200);
        m.peer_epoch = "4".repeat(32);
        table.requests.insert(format!("{:032x}", 2), bound(&b, m));
        install(&mut s, &table);
        run(&mut s, 2, local + 200, &[a, b]).unwrap();
        assert_eq!(s.actions.len(), 2);
        assert_eq!(s.actions[1]["args"]["deadline"], origin + 300);
        assert_eq!(s.actions[1]["deadline"], local + 300);
        assert!(
            s.actions[1]["args"]["summary"]
                .as_str()
                .unwrap()
                .contains("what is the answer?")
        );
    }
}
#[test]
fn bound_projection_cannot_fallback_or_rebind_original_body_or_correlation() {
    let e = event(1, 1, "remember");
    let good = bound(&e, mapping(1, 1));
    for field in [
        "request",
        "owner",
        "executor",
        "turn",
        "call",
        "epoch",
        "deadline",
        "kind",
        "text",
        "correlation",
        "missing",
        "malformed",
    ] {
        let mut s = sim();
        let mut p = serde_json::to_value(&good).unwrap();
        if field == "correlation" {
            p[field] = json!("f".repeat(32));
        } else if !matches!(field, "missing" | "malformed") {
            p["body"][field] = match field {
                "epoch" => json!(2),
                "deadline" => json!(102),
                "kind" => json!("recall"),
                "text" => json!("changed"),
                _ => json!("f".repeat(32)),
            };
        }
        let raw = if field == "missing" {
            json!({"requests":{}})
        } else {
            json!({"requests":{format!("{:032x}",1):p}})
        };
        if field == "malformed" {
            s.files
                .insert(PROJECTION_PATH.into(), b"malformed".to_vec());
        } else {
            put(&mut s, PROJECTION_PATH, &raw);
        }
        run(&mut s, 1, 1, std::slice::from_ref(&e)).unwrap();
        assert!(s.actions.is_empty(), "{field}");
        assert!(
            !s.files
                .contains_key(coglet_fast_loop_work::MEMORY_STATE_PATH),
            "{field}"
        );
        // Legacy global mapping is valid, but even a later absent table cannot
        // revert the sticky mode or turn a refused delivery into execution.
        s.files.remove(PROJECTION_PATH);
        run(&mut s, 2, 2, &[event(2, 1, "remember"), e.clone()]).unwrap();
        assert!(s.actions.is_empty(), "{field}");
        assert!(
            !s.files
                .contains_key(coglet_fast_loop_work::MEMORY_STATE_PATH)
        );
    }
}
#[test]
fn bound_pending_reply_survives_unrelated_append_but_not_own_row_change_or_expiry() {
    for case in 0..5 {
        let mut s = sim();
        let a = event(1, 1, "ask");
        let b = event(2, 1, "remember");
        let mut table = RequestClocks::default();
        table
            .requests
            .insert(format!("{:032x}", 1), bound(&a, mapping(1, 1)));
        install(&mut s, &table);
        run(&mut s, 1, 1, &[a]).unwrap();
        assert_eq!(s.llms.len(), 1);
        assert_eq!(s.timers[0]["at"], 101);
        table
            .requests
            .insert(format!("{:032x}", 2), bound(&b, mapping(1, 1)));
        if case == 1 {
            table
                .requests
                .get_mut(&format!("{:032x}", 1))
                .unwrap()
                .mapping
                .peer_epoch = "4".repeat(32);
        }
        if case == 2 {
            table.requests.remove(&format!("{:032x}", 1));
        }
        install(&mut s, &table);
        if case == 3 {
            s.files.remove(PROJECTION_PATH);
        }
        let id = s.llms[0]["id"].as_str().unwrap().to_owned();
        let reply = inbox(
            &mut s,
            GATEWAY,
            &id,
            "succeeded",
            json!({"text":"bound answer"}),
        );
        run(&mut s, 2, if case == 4 { 101 } else { 2 }, &[reply]).unwrap();
        assert_eq!(s.actions.len(), usize::from(case == 0), "{case}");
        let st: Value = serde_json::from_slice(&s.files[STATE_PATH]).unwrap();
        assert!(st["pending"].is_null());
    }
}
