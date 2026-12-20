use coglet_surface_rust::think_hygiene::*;
use serde_json::{Value, json};

const FIXTURE: &str = include_str!("../../../tools/think-hygiene-swift/Fixtures/recorded.json");

fn refused<T: std::fmt::Debug>(got: Result<T, Refusal>, reason: Refusal) {
    assert_eq!(got.unwrap_err(), reason);
}

fn snapshot(t: &Think) -> (u64, usize, usize, bool) {
    (t.used(), t.call_count(), t.history_bytes(), t.is_stopped())
}

/// Replays the cross-language recording shared with the Swift replay tool and
/// compares each decision plus (usedWork, callCount, stopped) with the values the
/// Python, Go and Swift helpers produce for the same operations.
#[test]
fn shared_recording_matches_other_languages() {
    let doc: Value = serde_json::from_str(FIXTURE).unwrap();
    let mut think: Option<Think> = None;
    let mut rows = Vec::new();
    for op in doc["operations"].as_array().unwrap() {
        let decision = match op["op"].as_str().unwrap() {
            "newThink" => {
                think = Some(Think::new(op["workLimit"].as_u64().unwrap()));
                "newThink".to_string()
            }
            kind => {
                let t = think.as_mut().unwrap();
                let outcome = match kind {
                    "thinking" => t
                        .charge_thinking(op["units"].as_u64().unwrap())
                        .map(|_| "admitted"),
                    "tool" => t
                        .admit_tool(op["tool"].as_str().unwrap(), &op["arguments"])
                        .map(|_| "admitted"),
                    "recall" => {
                        let results = op["results"].as_array().unwrap();
                        t.recall(results).map(|r| {
                            if r.found_nothing() {
                                "foundNothing"
                            } else {
                                "found"
                            }
                        })
                    }
                    "reply" => {
                        t.check_reply(op["accumulated"].as_str().unwrap())
                            .map(|d| match d {
                                ReplyDecision::Continue => "proceed",
                                ReplyDecision::Stop => "stop",
                            })
                    }
                    other => panic!("unknown op {other}"),
                };
                match outcome {
                    Ok(label) => label.to_string(),
                    Err(r) => format!("refused:{}", r.reason()),
                }
            }
        };
        let t = think.as_ref().unwrap();
        rows.push((decision, t.used(), t.call_count(), t.is_stopped()));
    }
    let expected: [(&str, u64, usize, bool); 13] = [
        ("newThink", 0, 0, false),
        ("admitted", 10, 0, false),
        ("admitted", 58, 1, false),
        ("refused:duplicate_tool", 58, 1, false),
        ("foundNothing", 59, 1, false),
        ("proceed", 252, 1, false),
        ("proceed", 637, 1, false),
        ("stop", 2558, 1, true),
        ("refused:stopped", 2558, 1, true),
        ("refused:stopped", 2558, 1, true),
        ("newThink", 0, 0, false),
        ("found", 2, 0, false),
        ("refused:budget", 2, 0, false),
    ];
    let rows: Vec<_> = rows.iter().map(|r| (r.0.as_str(), r.1, r.2, r.3)).collect();
    assert_eq!(rows, expected);
}

#[test]
fn reordered_keys_are_duplicates_and_types_stay_distinct() {
    let mut t = Think::new(u64::MAX);
    t.admit_tool("move", &json!({"z": 2, "a": {"x": true, "y": null}}))
        .unwrap();
    let before = snapshot(&t);
    refused(
        t.admit_tool("move", &json!({"a": {"y": null, "x": true}, "z": 2})),
        Refusal::DuplicateTool,
    );
    assert_eq!(snapshot(&t), before);
    refused(
        t.admit_tool_json("move", " { \"a\" : {\"y\":null,\"x\":true}, \"z\":2 } "),
        Refusal::DuplicateTool,
    );
    for args in [
        json!(null),
        json!(false),
        json!(0),
        json!("0"),
        json!([1, 2]),
        json!([2, 1]),
        json!("é"),
        json!("e\u{301}"),
        json!({"é": null}),
        json!({"e\u{301}": null}),
    ] {
        t.admit_tool("t", &args).unwrap();
    }
    t.admit_tool("é", &json!(null)).unwrap();
    t.admit_tool("e\u{301}", &json!(null)).unwrap();
    assert_eq!(t.call_count(), 13);
    refused(t.admit_tool_json("t", "0"), Refusal::DuplicateTool);
    refused(t.admit_tool_json("t", "-0"), Refusal::DuplicateTool);
    // Escape spelling and whitespace do not distinguish identical JSON.
    refused(
        t.admit_tool_json("t", "\"\\u00e9\""),
        Refusal::DuplicateTool,
    );
    // Same tool name with different tuple split stays distinct from a merged string.
    let mut u = Think::new(u64::MAX);
    u.admit_tool("a", &json!("b")).unwrap();
    u.admit_tool("ab", &json!("")).unwrap();
}

#[test]
fn refusal_leaves_budget_history_and_inputs_unchanged() {
    let mut t = Think::new(100);
    let args = json!({"b": [1, 2], "a": "x"});
    let copy = args.clone();
    t.admit_tool("dup", &args).unwrap();
    let state = snapshot(&t);
    refused(t.admit_tool("dup", &args), Refusal::DuplicateTool);
    assert_eq!(args, copy);
    refused(t.admit_tool("", &json!(null)), Refusal::InvalidCall);
    refused(
        t.admit_tool(&"x".repeat(4097), &json!(null)),
        Refusal::Limit,
    );
    refused(t.admit_tool("t", &json!(1.5)), Refusal::InvalidCall);
    refused(t.admit_tool("t", &json!(1.0)), Refusal::InvalidCall);
    refused(t.charge_thinking(101), Refusal::Budget);
    refused(t.check_reply("abcabcabc"), Refusal::Budget);
    refused(t.recall(&vec![0; 513]), Refusal::Limit);
    refused(t.check_reply(&"a".repeat(4097)), Refusal::Limit);
    assert_eq!(snapshot(&t), state);
    assert!(state.0 > 0 && state.0 < 100);
    // Exhaustion also refuses a fresh tool without reserving its history.
    t.charge_thinking(t.remaining()).unwrap();
    refused(t.admit_tool("fresh", &json!(null)), Refusal::Budget);
    assert_eq!(
        (t.used(), t.call_count(), t.history_bytes()),
        (100, 1, state.2)
    );
}

#[test]
fn budget_is_shared_and_charges_match_other_languages() {
    let mut t = Think::new(10);
    t.charge_thinking(4).unwrap();
    assert_eq!(
        t.recall::<u8>(&[]).unwrap().message(),
        Some("Recall found nothing.")
    );
    t.charge_thinking(5).unwrap();
    refused(t.charge_thinking(1), Refusal::Budget);
    refused(t.admit_tool("t", &json!(null)), Refusal::Budget);
    assert_eq!((t.used(), t.call_count(), t.history_bytes()), (10, 0, 0));
    // Tool charge is canonical [tool,args] bytes + 1.
    let mut t = Think::new(u64::MAX);
    t.admit_tool("t", &json!(null)).unwrap();
    assert_eq!((t.used(), t.history_bytes()), (11, 10)); // ["t",null]
    // Reply charge is bytes * 96 + 1.
    t.check_reply("ab").unwrap();
    assert_eq!(t.used(), 11 + 2 * 96 + 1);
    let mut max = Think::new(u64::MAX);
    max.charge_thinking(u64::MAX).unwrap();
    refused(max.charge_thinking(1), Refusal::Budget);
}

#[test]
fn empty_recall_is_explicit_and_results_stay_caller_owned() {
    let mut t = Think::new(4);
    let empty: [String; 0] = [];
    let got = t.recall(&empty).unwrap();
    assert!(got.found_nothing());
    assert_eq!(got.message(), Some("Recall found nothing."));
    let items = vec!["one".to_string(), "two".to_string()];
    let found = t.recall(&items).unwrap();
    assert_eq!(found.results, &items[..]);
    assert_eq!(found.message(), None);
    assert_eq!(t.used(), 4);
    refused(t.recall(&empty), Refusal::Budget);
    assert_eq!(items.len(), 2);
}

#[test]
fn repeated_streaming_reply_latches_stop() {
    let mut t = Think::new(100_000);
    let mut text = String::new();
    let mut decisions = Vec::new();
    for chunk in ["prefix go", "go", "go"] {
        text.push_str(chunk);
        decisions.push(t.check_reply(&text).unwrap());
    }
    assert_eq!(
        decisions,
        [
            ReplyDecision::Continue,
            ReplyDecision::Continue,
            ReplyDecision::Stop
        ]
    );
    assert!(t.is_stopped());
    let used = t.used();
    refused(t.check_reply("fresh reply"), Refusal::Stopped);
    refused(t.admit_tool("t", &json!(null)), Refusal::Stopped);
    refused(t.admit_tool_json("t", "null"), Refusal::Stopped);
    refused(t.recall::<u8>(&[]), Refusal::Stopped);
    refused(t.charge_thinking(0), Refusal::Stopped);
    assert_eq!((t.used(), t.call_count()), (used, 0));
    // Only a new think starts over.
    let mut fresh = Think::new(100_000);
    assert!(!fresh.is_stopped());
    fresh.admit_tool("t", &json!(null)).unwrap();
}

#[test]
fn reply_unicode_and_run_boundaries() {
    let mut t = Think::new(u64::MAX);
    assert_eq!(t.check_reply("éé").unwrap(), ReplyDecision::Continue);
    assert_eq!(t.check_reply("ééé").unwrap(), ReplyDecision::Stop);
    let long: String = "abcdefghijklmnopqrstuvwxyz0123456789".repeat(3);
    assert_eq!(
        Think::new(u64::MAX).check_reply(&long).unwrap(),
        ReplyDecision::Continue
    );
    assert_eq!(
        Think::new(u64::MAX).check_reply("").unwrap(),
        ReplyDecision::Continue
    );
    assert_eq!(
        Think::new(u64::MAX).check_reply("ababab").unwrap(),
        ReplyDecision::Stop
    );
    // 32-byte run triggers; 33-byte run does not.
    assert_eq!(
        Think::new(u64::MAX)
            .check_reply(&"a".repeat(32).repeat(3))
            .unwrap(),
        ReplyDecision::Stop
    );
    let wide = "abcdefghijklmnopqrstuvwxyz0123456789".to_string();
    assert_eq!(
        Think::new(u64::MAX)
            .check_reply(&format!("{wide}{wide}{wide}!"))
            .unwrap(),
        ReplyDecision::Continue
    );
    // Whole scalars only: the shared lead byte of two scalars is not a run.
    assert_eq!(
        Think::new(u64::MAX).check_reply("éèéèéè").unwrap(),
        ReplyDecision::Stop
    );
    assert_eq!(
        Think::new(u64::MAX)
            .check_reply("é\u{e8}\u{e9}\u{e8}")
            .unwrap(),
        ReplyDecision::Continue
    );
}

#[test]
fn raw_json_ambiguity_is_refused() {
    for text in [
        "1.0",
        "1e0",
        "1E+2",
        "-0.0",
        "0.5",
        "-0e0",
        "01",
        "+1",
        "--1",
        "-",
        "NaN",
        "Infinity",
        "-Infinity",
        "18446744073709551616",
        "-9223372036854775809",
        &"9".repeat(200),
        "{\"a\":1,\"a\":2}",
        "{\"a\":{\"x\":1,\"x\":2}}",
        "{\"a\":1,\"\\u0061\":2}",
        "{",
        "[1,]",
        "{\"a\":1,}",
        "true false",
        "",
        "\"\\udfff\"",
        "\"\\ud800\"",
        "\"\\ud800\\u0041\"",
        "\"\\x\"",
        "\"a\nb\"",
        "{1:2}",
        "tru",
    ] {
        let mut t = Think::new(u64::MAX);
        refused(t.admit_tool_json("x", text), Refusal::InvalidCall);
        assert_eq!((t.used(), t.call_count()), (0, 0), "{text}");
    }
    let mut t = Think::new(u64::MAX);
    for ok in [
        "-9223372036854775808",
        "18446744073709551615",
        "0",
        "[]",
        "{}",
        "\"\\ud83d\\ude00\"",
        "[1,{\"k\":[null,true,false]}]",
    ] {
        t.admit_tool_json("x", ok).unwrap();
    }
    assert_eq!(t.call_count(), 7);
    // Surrogate-pair escape equals the literal scalar.
    refused(t.admit_tool("x", &json!("😀")), Refusal::DuplicateTool);
    // Integer -0 is the integer 0.
    let mut z = Think::new(u64::MAX);
    z.admit_tool_json("x", "-0").unwrap();
    refused(z.admit_tool("x", &json!(0)), Refusal::DuplicateTool);
}

#[test]
fn integer_boundaries_are_exact() {
    let mut t = Think::new(u64::MAX);
    t.admit_tool_json("n", "9007199254740993").unwrap();
    t.admit_tool_json("n", "9007199254740992").unwrap();
    refused(
        t.admit_tool_json("n", "9007199254740993"),
        Refusal::DuplicateTool,
    );
    t.admit_tool("n", &json!(u64::MAX)).unwrap();
    t.admit_tool("n", &json!(i64::MIN)).unwrap();
    refused(
        t.admit_tool_json("n", "18446744073709551615"),
        Refusal::DuplicateTool,
    );
}

#[test]
fn over_bound_inputs_refuse_without_state_change() {
    let nest = |n: usize| format!("{}null{}", "[".repeat(n), "]".repeat(n));
    let nulls = |n: usize| vec!["null"; n].join(",");
    let mut t = Think::new(u64::MAX);
    // Depth: argument root is depth zero, so 16 nested arrays are the maximum.
    t.admit_tool_json("d", &nest(16)).unwrap();
    refused(t.admit_tool_json("d", &nest(17)), Refusal::Limit);
    refused(t.admit_tool_json("d", &nest(1500)), Refusal::Limit);
    // Nodes: containers count, so 511 children + the array is the maximum.
    t.admit_tool_json("n", &format!("[{}]", nulls(511)))
        .unwrap();
    refused(
        t.admit_tool_json("n", &format!("[{}]", nulls(512))),
        Refusal::Limit,
    );
    // String and call bytes: canonical tuple `["x","<s>"]` costs 8 extra bytes.
    t.admit_tool_json("x", &format!("\"{}\"", "x".repeat(4088)))
        .unwrap();
    let before = snapshot(&t);
    refused(
        t.admit_tool_json("x", &format!("\"{}\"", "z".repeat(4089))),
        Refusal::Limit,
    );
    refused(
        t.admit_tool_json("x", &format!("\"{}\"", "y".repeat(4090))),
        Refusal::Limit,
    );
    refused(t.admit_tool_json("x", &" ".repeat(4097)), Refusal::Limit);
    refused(
        t.admit_tool("x", &Value::String("é".repeat(2049))),
        Refusal::Limit,
    );
    assert_eq!(snapshot(&t), before);
    // A caller Value nested past the bound refuses without recursing unboundedly.
    let mut deep = json!(null);
    for _ in 0..10_000 {
        deep = Value::Array(vec![deep]);
    }
    refused(t.admit_tool("deep", &deep), Refusal::Limit);
    std::mem::forget(deep);
    assert_eq!(snapshot(&t), before);
    // Recall and reply bounds.
    refused(t.recall(&vec![0u8; 513]), Refusal::Limit);
    t.recall(&vec![0u8; 512]).unwrap();
    refused(t.check_reply(&"x".repeat(4097)), Refusal::Limit);
    assert_eq!(
        t.check_reply(&"x".repeat(4096)).unwrap(),
        ReplyDecision::Stop
    );
}

#[test]
fn call_count_and_history_never_evict() {
    let mut t = Think::new(u64::MAX);
    for n in 0..MAX_CALLS {
        t.admit_tool("t", &json!(n)).unwrap();
    }
    let state = snapshot(&t);
    refused(t.admit_tool("new", &json!(null)), Refusal::Limit);
    refused(t.admit_tool("t", &json!(0)), Refusal::DuplicateTool);
    assert_eq!(snapshot(&t), state);
    let mut big = Think::new(u64::MAX);
    for n in 0..8 {
        big.admit_tool(&n.to_string(), &json!("x".repeat(4000)))
            .unwrap();
    }
    let state = snapshot(&big);
    refused(
        big.admit_tool("9", &json!("x".repeat(4000))),
        Refusal::Limit,
    );
    assert_eq!(snapshot(&big), state);
    assert_eq!(big.call_count(), 8);
    assert!(big.history_bytes() <= MAX_HISTORY_BYTES);
}
