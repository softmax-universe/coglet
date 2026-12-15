use coglet_fast_loop::{Budget, hygiene::*};
use serde_json::{Value, json};

fn think() -> Think {
    Think::new(Budget::new(10_000_000))
}
fn snapshot(t: &Think) -> (u64, usize, usize, bool) {
    (t.used(), t.call_count(), t.history_bytes(), t.stopped())
}
fn refused(t: &mut Think, tool: &str, args: &Value, why: Refusal) {
    let before = snapshot(t);
    assert_eq!(t.admit_tool(tool, args), Err(why));
    assert_eq!(snapshot(t), before);
}

#[test]
fn identical_tool_refused() {
    let mut t = think();
    let a: Value = serde_json::from_str(r#"{"b":[1,{"z":true,"a":null}],"a":"x"}"#).unwrap();
    let b: Value = serde_json::from_str(r#"{ "a":"x", "b":[1,{"a":null,"z":true}]}"#).unwrap();
    t.admit_tool("read", &a).unwrap();
    refused(&mut t, "read", &b, Refusal::DuplicateTool);
    t.charge_thinking(12).unwrap();
    refused(&mut t, "read", &a, Refusal::DuplicateTool);
    // Only explicitly starting a new think forgets the admitted call.
    Think::new(Budget::new(1000))
        .admit_tool("read", &a)
        .unwrap();
}

#[test]
fn empty_recall_explicit() {
    let mut t = think();
    let r = t.recall::<Value>(&[]).unwrap();
    assert_eq!(r, Recall::FoundNothing);
    assert_eq!(r.message(), Some("Recall found nothing."));
    let values = [json!(null)];
    assert_eq!(t.recall(&values).unwrap(), Recall::Found(&values[..]));
    assert_eq!(t.used(), 3);
}

#[test]
fn thinking_budget_shared() {
    let mut budget = Budget::new(25);
    budget.charge(2).unwrap();
    let mut t = Think::new(budget);
    t.charge_thinking(3).unwrap();
    t.admit_tool("x", &json!(null)).unwrap(); // ten canonical bytes plus one
    assert_eq!(t.used(), 16);
    t.recall::<Value>(&[]).unwrap();
    t.charge_thinking(8).unwrap();
    assert_eq!(t.used(), 25);
    let before = snapshot(&t);
    assert_eq!(t.charge_thinking(1), Err(Refusal::Budget));
    assert_eq!(t.recall::<Value>(&[]), Err(Refusal::Budget));
    assert_eq!(t.check_reply("a"), Err(Refusal::Budget));
    refused(&mut t, "y", &json!(null), Refusal::Budget);
    assert_eq!(snapshot(&t), before);
}

#[test]
fn repeating_reply_stopped() {
    for text in ["go go go ", "prefix xyzxyzxyz suffix", "ééé", "aaa"] {
        let mut t = think();
        assert_eq!(t.check_reply(text), Ok(ReplyDecision::Stop), "{text}");
        assert!(t.stopped());
        let before = snapshot(&t);
        assert_eq!(t.check_reply("different"), Err(Refusal::Stopped));
        assert_eq!(t.charge_thinking(1), Err(Refusal::Stopped));
        assert_eq!(t.recall::<Value>(&[]), Err(Refusal::Stopped));
        refused(&mut t, "x", &json!(null), Refusal::Stopped);
        assert_eq!(snapshot(&t), before);
    }
    let mut t = think();
    for text in ["", "aa", "go go ", "Go go GO", "éé", "abc abc abd"] {
        assert_eq!(t.check_reply(text), Ok(ReplyDecision::Continue));
    }
    // A period larger than the documented short-run bound is not suppressed.
    let long = "abcdefghijklmnopqrstuvwxyz0123456789".repeat(3);
    assert_eq!(t.check_reply(&long), Ok(ReplyDecision::Continue));
    // Accumulated reply catches a run crossing chunk boundaries.
    assert_eq!(t.check_reply("xyxy"), Ok(ReplyDecision::Continue));
    assert_eq!(t.check_reply("xyxyxy"), Ok(ReplyDecision::Stop));
}

#[test]
fn distinct_call_not_suppressed() {
    let mut t = think();
    for (name, args) in [
        ("read", json!({"x":1})),
        ("Read", json!({"x":1})),
        ("read ", json!({"x":1})),
        ("read", json!({"x":"1"})),
        ("read", json!({"x":2})),
        ("read", json!({"x":null})),
        ("read", json!({})),
        ("read", json!([1, 2])),
        ("read", json!([2, 1])),
        ("read", json!({"x":"é"})),
        ("read", json!({"x":"e\u{301}"})),
    ] {
        t.admit_tool(name, &args).unwrap();
    }
    assert_eq!(t.call_count(), 11);
}

#[test]
fn replay_identical() {
    fn replay() -> (Vec<String>, (u64, usize, usize, bool)) {
        let mut t = think();
        let mut events = Vec::new();
        for n in [1, 2, 1, 3, 2] {
            events.push(format!("{:?}", t.admit_tool("tool", &json!({"n":n}))));
            events.push(format!("{:?}", t.recall::<u8>(&[])));
            t.charge_thinking(5).unwrap();
        }
        events.push(format!("{:?}", t.check_reply("done")));
        events.push(format!("{:?}", t.check_reply("done done done ")));
        (events, snapshot(&t))
    }
    assert_eq!(replay(), replay());
}

#[test]
fn refusal_bounds_are_atomic() {
    let mut t = think();
    refused(&mut t, "", &json!(null), Refusal::InvalidCall);
    refused(&mut t, "x", &json!(1.0), Refusal::InvalidCall);
    refused(
        &mut t,
        &"x".repeat(MAX_CALL_BYTES + 1),
        &json!(null),
        Refusal::Limit,
    );
    refused(
        &mut t,
        "x",
        &json!("x".repeat(MAX_CALL_BYTES)),
        Refusal::Limit,
    );
    // Raw bytes fit, but escaping expands beyond canonical byte cap.
    refused(
        &mut t,
        "x",
        &json!("\n".repeat(MAX_CALL_BYTES / 2)),
        Refusal::Limit,
    );
    refused(&mut t, "x", &json!(vec![0; MAX_NODES + 1]), Refusal::Limit);
    let mut deep = json!(null);
    for _ in 0..=MAX_DEPTH {
        deep = json!([deep]);
    }
    refused(&mut t, "x", &deep, Refusal::Limit);
    let before = snapshot(&t);
    assert_eq!(
        t.check_reply(&"x".repeat(MAX_REPLY_BYTES + 1)),
        Err(Refusal::Limit)
    );
    assert_eq!(t.recall(&vec![0; MAX_NODES + 1]), Err(Refusal::Limit));
    assert_eq!(snapshot(&t), before);
    // Exact canonical size boundary: ["x","..."] has 8 bytes overhead.
    t.admit_tool("x", &json!("z".repeat(MAX_CALL_BYTES - 8)))
        .unwrap();
    assert_eq!(t.history_bytes(), MAX_CALL_BYTES);
    for i in 1..8 {
        t.admit_tool(&i.to_string(), &json!("z".repeat(MAX_CALL_BYTES - 8)))
            .unwrap();
    }
    assert_eq!(t.history_bytes(), MAX_HISTORY_BYTES);
    refused(&mut t, "small", &json!(0), Refusal::Limit);
    refused(
        &mut t,
        "x",
        &json!("z".repeat(MAX_CALL_BYTES - 8)),
        Refusal::DuplicateTool,
    );
    let mut t = think();
    for i in 0..MAX_CALLS {
        t.admit_tool("x", &json!(i)).unwrap();
    }
    refused(&mut t, "x", &json!(MAX_CALLS), Refusal::Limit);
    refused(&mut t, "x", &json!(0), Refusal::DuplicateTool);
}
