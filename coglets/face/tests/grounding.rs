//! Public Face guest application payload roundtrips. No provider, body or L8 changes.
use coglet_face::{
    ID, INBOX_PATH, STATE_PATH,
    projection::{CONFIG, SNAPSHOT},
    wake,
};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;
const APP: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ROUTER: &str = "hub:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SPEECH: &str = "surface:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const REQUEST: &str = "11111111111111111111111111111111";
const OTHER: &str = "22222222222222222222222222222222";
#[derive(Clone, Default)]
struct Memory {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Action>,
}
impl Host for Memory {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(
            op,
            Operation::Emit,
            "no model, read, timer or execution call"
        );
        let a: Action = coglet_types::decode("action", bytes)
            .unwrap()
            .deserialized()
            .unwrap();
        assert!(matches!(
            a.capability.as_str(),
            "face.hud" | "face.deck" | "face.chat" | "speech.speak_chunk"
        ));
        self.actions.push(a);
        0
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).cloned())
    }
    fn read_file_range(
        &mut self,
        p: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).map(|b| {
            let at = (offset as usize).min(b.len());
            b[at..at.saturating_add(limit).min(b.len())].to_vec()
        }))
    }
    fn write_file(&mut self, p: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), bytes.into());
        Ok(())
    }
}
fn setup(voice: &str) -> Memory {
    let mut m = Memory::default();
    m.files.insert(CONFIG.into(), serde_json::to_vec(&json!({"mission_source":APP,"router_source":ROUTER,"speech_source":SPEECH,"voice":voice})).unwrap());
    m
}
fn event(source: &str, kind: &str, seq: u64, payload: Value) -> Event {
    serde_json::from_value(json!({"source":source,"kind":kind,"seq":seq,"logical_time":1,"correlation_id":REQUEST,"payload":payload})).unwrap()
}
fn focus(seq: u64, mission: &str, request: &str) -> Event {
    event(
        ROUTER,
        "face.focus",
        seq,
        json!({"mission":mission,"intent":"Deliver the package","audience":"user","request":request}),
    )
}
fn report(seq: u64, mission: &str, grounding: Value) -> Event {
    let mut p = json!({"mission":mission,"intent":"deliver","status":"working","progress":{"done":0,"total":1,"unit":"items","phase":"ready"},"question":null});
    if !grounding.is_null() {
        p["grounding"] = grounding;
    }
    event(APP, "intent.report", seq, p)
}
fn slot(state: &str, kind: &str, candidates: Value) -> Value {
    json!({"state":state,"request":REQUEST,"slot":{"slot_name":"destination","expected_type":kind,"required":true,"candidates":candidates}})
}
fn answer(value: Value) -> Value {
    json!({"state":"grounded","request":REQUEST,"answer":{"slot_name":"destination","value":value}})
}
fn run(m: &mut Memory, step: u64, events: &[Event]) -> Vec<Action> {
    let mut staged = m.clone();
    let at = staged.actions.len();
    wake(&mut Context::new(&mut staged, step, step, 42), events).unwrap();
    let out = staged.actions[at..].to_vec();
    *m = staged;
    out
}
fn snapshot(m: &Memory) -> Value {
    serde_json::from_slice(&m.files[SNAPSHOT]).unwrap()
}
fn args(a: &Action) -> Value {
    serde_json::to_value(&a.args).unwrap()
}
fn chat(actions: &[Action]) -> Vec<String> {
    actions
        .iter()
        .filter(|a| a.capability == "face.chat")
        .map(|a| args(a)["text"].as_str().unwrap().into())
        .collect()
}
fn status(m: &Memory) -> String {
    snapshot(m)["deck"]["inspectors"][1]["status"]
        .as_str()
        .unwrap()
        .into()
}
// A reference App supplies typed evidence, not a model or guessed speech parser.
fn inbox(m: &mut Memory, events: &[Event]) -> Event {
    let at = m
        .files
        .get(INBOX_PATH)
        .map_or(0, |v| v.iter().filter(|b| **b == b'\n').count());
    let rows = m.files.entry(INBOX_PATH.into()).or_default();
    for (i, e) in events.iter().enumerate() {
        rows.extend(
            format!(
                "{}\n",
                json!({"index":at+i,"id":format!("{:032x}",at+i),"sender":e.source,"event":e})
            )
            .as_bytes(),
        );
    }
    event(
        ID,
        "runtime.inbox",
        at as u64 + 1,
        json!({"index":at+events.len()-1,"id":REQUEST}),
    )
}
#[test]
fn grounded_fast_path_and_fixed_schema_have_zero_clarification_or_model_turns() {
    for g in [json!({"state":"grounded","request":REQUEST}), Value::Null] {
        let mut m = setup("off");
        let mut f = focus(1, "delivery", REQUEST);
        if g.is_null() {
            f.payload.remove("request");
        }
        let e = inbox(&mut m, &[f, report(1, "delivery", g)]);
        let a = run(&mut m, 1, &[e]);
        assert_eq!(status(&m), "working");
        assert_eq!(chat(&a), ["Working on: Deliver the package."]);
        assert!(run(&mut m, 2, &[]).is_empty());
    }
}
#[test]
fn missing_and_ambiguous_roundtrip_ask_once_and_require_explicit_typed_answer() {
    for (g, value, expected) in [
        (
            slot("missing", "integer", json!([])),
            json!(42),
            "What is the destination? Please provide an integer.",
        ),
        (
            slot("ambiguous", "text", json!(["North", "South"])),
            json!("South"),
            "Which destination: \"North\", \"South\"?",
        ),
        (
            slot("missing", "boolean", json!([])),
            json!(false),
            "What is the destination? Please provide true or false.",
        ),
    ] {
        let mut m = setup("off");
        let e = inbox(
            &mut m,
            &[
                focus(1, "delivery", REQUEST),
                report(1, "delivery", g.clone()),
            ],
        );
        let a = run(&mut m, 1, &[e]);
        assert_eq!(status(&m), "needs_help");
        assert_eq!(chat(&a), [expected]);
        assert_eq!(snapshot(&m)["deck"]["grounding"], g);
        assert!(run(&mut m, 2, &[report(2, "delivery", g)]).is_empty());
        let e = inbox(&mut m, &[report(3, "delivery", answer(value))]);
        let a = run(&mut m, 3, &[e]);
        assert_eq!(status(&m), "working");
        assert_eq!(chat(&a), ["Working on: Deliver the package."]);
        assert!(run(&mut m, 4, &[]).is_empty());
    }
}
#[test]
fn stale_mismatched_untyped_and_unoffered_answers_never_resume_pending_request() {
    let mut m = setup("off");
    run(
        &mut m,
        1,
        &[
            focus(1, "delivery", REQUEST),
            report(
                1,
                "delivery",
                slot("ambiguous", "text", json!(["North", "South"])),
            ),
        ],
    );
    let before = snapshot(&m);
    let mut bad_slot = answer(json!("North"));
    bad_slot["answer"]["slot_name"] = json!("other");
    let mut bad_request = answer(json!("North"));
    bad_request["request"] = json!(OTHER);
    for (i, g) in [
        Value::Null,
        json!({"state":"grounded","request":REQUEST}),
        answer(json!("East")),
        answer(json!(1)),
        bad_slot,
        bad_request,
    ]
    .into_iter()
    .enumerate()
    {
        assert!(run(&mut m, i as u64 + 2, &[report(i as u64 + 2, "delivery", g)]).is_empty());
        assert_eq!(snapshot(&m), before);
    }
    // Same mission label but new request is a new focus. An old answer cannot
    // answer the new question, even with a higher producer sequence.
    run(&mut m, 10, &[focus(2, "delivery", OTHER)]);
    let mut new = slot("missing", "text", json!([]));
    new["request"] = json!(OTHER);
    run(&mut m, 11, &[report(11, "delivery", new)]);
    let before = snapshot(&m);
    assert!(
        run(
            &mut m,
            12,
            &[report(12, "delivery", answer(json!("North")))]
        )
        .is_empty()
    );
    assert_eq!(snapshot(&m), before);
    run(&mut m, 13, &[focus(3, "changed", OTHER)]);
    assert!(
        run(
            &mut m,
            14,
            &[report(14, "delivery", answer(json!("North")))]
        )
        .is_empty()
    );
    assert_eq!(status(&m), "idle");
}
#[test]
fn malformed_excessive_and_unknown_slot_inputs_are_rejected_without_projection() {
    let base = slot("ambiguous", "text", json!(["North", "South"]));
    let mut cases = Vec::new();
    for (key, value) in [
        ("expected_type", json!("object")),
        ("slot_name", json!("x".repeat(33))),
        ("slot_name", json!("bad\nname")),
        ("slot_name", json!("api_key_abcdef0123456789")),
        ("slot_name", json!("___")),
        ("required", json!(false)),
        ("candidates", json!(["same", "same"])),
        ("candidates", json!(["one"])),
        ("candidates", json!(vec!["a"; 9])),
        ("candidates", json!([1, 2])),
        ("candidates", json!(["a", "b".repeat(65)])),
        ("candidates", json!(["a", "<script>"])),
        ("candidates", json!(["a", "/private/path"])),
        ("candidates", json!(["a", "browser.execute"])),
        ("candidates", json!(["a", "hidden_token"])),
        ("candidates", json!(["a", "bad\nlabel"])),
    ] {
        let mut g = base.clone();
        g["slot"][key] = value;
        cases.push(g);
    }
    let mut unknown = base.clone();
    unknown["slot"]["extra"] = json!(true);
    cases.push(unknown);
    let mut many = base.clone();
    many["slots"] = json!([many["slot"].clone()]);
    cases.push(many);
    cases.push(slot("missing", "text", json!(["North"])));
    cases.push(json!({"state":"unknown","request":REQUEST}));
    cases.push(answer(json!({"nested":"object"})));
    for g in cases {
        let mut m = setup("off");
        run(&mut m, 1, &[focus(1, "delivery", REQUEST)]);
        let before = snapshot(&m);
        assert!(
            run(&mut m, 2, &[report(1, "delivery", g.clone())]).is_empty(),
            "accepted {g}"
        );
        assert_eq!(snapshot(&m), before);
    }
}
#[test]
fn grounded_discards_producer_question_and_cannot_reopen_a_slot() {
    for pending in [false, true] {
        let mut m = setup("off");
        run(&mut m, 1, &[focus(1, "delivery", REQUEST)]);
        let g = if pending {
            run(
                &mut m,
                2,
                &[report(1, "delivery", slot("missing", "text", json!([])))],
            );
            answer(json!("North"))
        } else {
            json!({"state":"grounded","request":REQUEST})
        };
        let mut r = report(2, "delivery", g.clone());
        r.payload.insert(
            "question".into(),
            serde_json::from_value(json!("/etc/passwd secret_token")).unwrap(),
        );
        assert_eq!(
            chat(&run(&mut m, 3, &[r])),
            ["Working on: Deliver the package."]
        );
        let stored: Value = serde_json::from_slice(&m.files[STATE_PATH]).unwrap();
        assert!(stored["projection"]["report"]["question"].is_null());
        let mut r = report(3, "delivery", g);
        r.payload.insert(
            "question".into(),
            serde_json::from_value(json!("different injected prose")).unwrap(),
        );
        assert!(run(&mut m, 4, &[r]).is_empty());
        let before = snapshot(&m);
        assert!(
            run(
                &mut m,
                5,
                &[report(4, "delivery", slot("missing", "text", json!([])))]
            )
            .is_empty()
        );
        assert_eq!(snapshot(&m), before);
    }
}
#[test]
fn speech_barge_in_and_background_status_cannot_answer_or_steal_focus() {
    let mut m = setup("full_duplex");
    let a = run(
        &mut m,
        1,
        &[
            focus(1, "delivery", REQUEST),
            report(
                1,
                "delivery",
                slot("ambiguous", "text", json!(["North", "South"])),
            ),
        ],
    );
    let voice = a
        .iter()
        .find(|a| a.capability == "speech.speak_chunk")
        .unwrap();
    assert_eq!(args(voice)["text"], chat(&a)[0]);
    let pending: Value = serde_json::from_slice(&m.files[STATE_PATH]).unwrap();
    let before = snapshot(&m);
    assert!(
        run(
            &mut m,
            2,
            &[event(SPEECH, "speech.barge_in", 1, json!({"mode":"stop"}))]
        )
        .is_empty()
    );
    let after: Value = serde_json::from_slice(&m.files[STATE_PATH]).unwrap();
    assert_eq!(
        pending["projection"]["report"],
        after["projection"]["report"]
    );
    let events = [
        report(2, "background", answer(json!("North"))),
        event(
            ROUTER,
            "feature.update",
            2,
            json!({"to":ID,"request":"background","state":"building","summary":"Private background"}),
        ),
    ];
    let a = run(&mut m, 3, &events);
    assert!(chat(&a).is_empty());
    assert!(!a.iter().any(|a| a.capability == "speech.speak_chunk"));
    assert_eq!(snapshot(&m)["hud"], before["hud"]);
    assert_eq!(status(&m), "needs_help");
    assert!(
        snapshot(&m)["deck"]["strip"]
            .as_str()
            .unwrap()
            .contains("Factory: building")
    );
}
