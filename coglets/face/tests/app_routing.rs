//! Scripted timelines for opt-in app routing (`/code/face/apps.json`).
use ciborium::Value;
use coglet_face::{INBOX_PATH, STATE_PATH, wake};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, LlmRequest, Operation};
use std::collections::BTreeMap;

#[derive(Default, Clone)]
struct Memory {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Action>,
    requests: Vec<LlmRequest>,
}
impl Host for Memory {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        match op {
            Operation::Emit => self.actions.push(
                coglet_types::decode("action", bytes)
                    .unwrap()
                    .deserialized()
                    .unwrap(),
            ),
            Operation::Llm => self
                .requests
                .push(coglet_types::decode_typed("abi::llm-request", bytes).unwrap()),
            _ => panic!("unexpected host call"),
        }
        0
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).cloned())
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(path.into(), bytes.into());
        Ok(())
    }
}
fn gateway() -> String {
    format!("hub:{}", "a".repeat(64))
}
fn installed() -> Memory {
    let mut h = Memory::default();
    let config = serde_json::json!({
        "apps": ["browser", "notes"],
        "model": "decide-mock",
        "llm_sender": gateway(),
        "min_confidence_millionths": 800_000,
    });
    h.files.insert(
        "/code/face/apps.json".into(),
        serde_json::to_vec(&config).unwrap(),
    );
    h
}
fn event(kind: &str, seq: u64, utterance: u64, text: &str) -> Event {
    Event {
        source: format!("surface:{}", "b".repeat(64)),
        kind: kind.into(),
        seq,
        logical_time: 100,
        payload: BTreeMap::from([
            ("utterance".into(), Value::Text(format!("{utterance:032x}"))),
            (
                "revision".into(),
                Value::Integer(u64::from(kind == "speech.end").into()),
            ),
            ("text".into(), Value::Text(text.into())),
        ]),
        correlation_id: "d".repeat(32),
    }
}
fn turn(n: u64) -> Vec<Event> {
    vec![
        event("speech.start", 2 * n, n, ""),
        event("speech.end", 2 * n + 1, n, "open the reading list"),
    ]
}
fn run(host: &mut Memory, step: u64, events: &[Event]) {
    let mut overlay = host.clone();
    wake(&mut Context::new(&mut overlay, step, 100, 42), events).unwrap();
    *host = overlay;
}
/// Append one gateway reply to the inbox and return its host wake.
fn deliver(h: &mut Memory, sender: &str, request: &LlmRequest, result: serde_json::Value) -> Event {
    let inbox = h.files.entry(INBOX_PATH.into()).or_default();
    let index = inbox.iter().filter(|b| **b == b'\n').count() as u64;
    let mut payload = result;
    payload["request_id"] = request.id.clone().into();
    let row = serde_json::json!({
        "index": index, "id": format!("{index:032x}"), "sender": sender,
        "event": {"source": sender, "kind": "llm.reply", "seq": index, "logical_time": 50,
            "payload": payload, "correlation_id": request.correlation_id}
    });
    inbox.extend(serde_json::to_vec(&row).unwrap());
    inbox.push(b'\n');
    Event {
        source: coglet_face::ID.into(),
        kind: "runtime.inbox".into(),
        seq: index,
        logical_time: 100,
        payload: BTreeMap::from([("index".into(), Value::Integer(index.into()))]),
        correlation_id: request.correlation_id.clone(),
    }
}
fn answer(choice: &str, confidence: u64) -> serde_json::Value {
    serde_json::json!({"status": "succeeded",
        "output": {"choice": choice, "confidence": confidence}})
}
fn failure() -> serde_json::Value {
    serde_json::json!({"status": "failed", "error":
        {"code": "unavailable", "message": "timeout", "retryable": true}})
}

#[test]
fn speech_end_routes_confident_choice_asks_otherwise_and_replays_without_adapter() {
    let question = "Which app should handle that: browser, notes?";
    let script = [
        (answer("notes", 800_000), Some("notes")),
        (answer("browser", 799_999), None),
        (answer("mail", 1_000_000), None),
        (answer("notes", 1_000_001), None),
        (failure(), None),
        (
            serde_json::json!({"status": "succeeded", "output": {"text": "notes"}}),
            None,
        ),
    ];
    let mut live = installed();
    let mut timeline = Vec::new();
    let mut step = 0;
    for (n, (result, routed)) in script.into_iter().enumerate() {
        let n = n as u64 + 1;
        let events = turn(n);
        step += 1;
        run(&mut live, step, &events);
        timeline.push((step, events, live.files.get(INBOX_PATH).cloned()));
        // One Choice over the offered apps, and no echo or route before the answer.
        assert_eq!(live.requests.len() as u64, n);
        assert_eq!(live.actions.len() as u64, n - 1);
        let request = live.requests.last().unwrap().clone();
        assert_eq!(request.capability, "llm.complete");
        assert_eq!(request.input["kind"].as_text(), Some("decide.choice"));
        assert_eq!(
            request.input["options"],
            Value::Array(vec![
                Value::Text("browser".into()),
                Value::Text("notes".into())
            ])
        );

        let events = vec![deliver(&mut live, &gateway(), &request, result)];
        step += 1;
        run(&mut live, step, &events);
        timeline.push((step, events, live.files.get(INBOX_PATH).cloned()));
        let action = live.actions.last().unwrap();
        assert_eq!(action.correlation_id, "d".repeat(32));
        match routed {
            Some(app) => {
                assert_eq!(action.capability, "face.route");
                assert_eq!(action.args["app"].as_text(), Some(app));
                assert_eq!(
                    action.args["utterance"].as_text(),
                    Some(format!("{n:032x}").as_str())
                );
            }
            None => {
                assert_eq!(action.capability, "speech.speak_chunk");
                assert_eq!(action.args["text"].as_text(), Some(question));
            }
        }
        assert!(!String::from_utf8_lossy(&live.files[STATE_PATH]).contains("reading list"));
    }
    assert_eq!(live.actions.len(), 6);

    // Replay the recorded events and inbox bytes; no reply is requested from an adapter.
    let mut replay = installed();
    for (step, events, inbox) in timeline {
        if let Some(inbox) = inbox {
            replay.files.insert(INBOX_PATH.into(), inbox);
        }
        run(&mut replay, step, &events);
    }
    // Byte-equal filesystems have equal state hashes.
    assert_eq!(replay.files, live.files);
    assert_eq!(
        format!("{:?}", replay.actions),
        format!("{:?}", live.actions)
    );
    assert_eq!(
        format!("{:?}", replay.requests),
        format!("{:?}", live.requests)
    );
}

#[test]
fn foreign_superseded_and_duplicate_replies_route_nowhere() {
    let mut h = installed();
    run(&mut h, 1, &turn(1));
    let first = h.requests[0].clone();
    let other = format!("hub:{}", "c".repeat(64));
    let wake = deliver(&mut h, &other, &first, answer("notes", 900_000));
    run(&mut h, 2, &[wake]);
    assert!(h.actions.is_empty());
    // The next utterance supersedes the first question, even in the same wake.
    let mut events = vec![deliver(
        &mut h,
        &gateway(),
        &first,
        answer("notes", 900_000),
    )];
    events.extend(turn(2));
    run(&mut h, 3, &events);
    assert!(h.actions.is_empty());
    let second = h.requests[1].clone();
    let wake = deliver(&mut h, &gateway(), &second, answer("browser", 900_000));
    run(&mut h, 4, &[wake]);
    let wake = deliver(&mut h, &gateway(), &second, answer("browser", 900_000));
    run(&mut h, 5, &[wake]);
    assert_eq!(h.actions.len(), 1);
    // Barge-in also drops the question.
    run(&mut h, 6, &turn(3));
    run(&mut h, 7, &[event("speech.barge_in", 8, 3, "")]);
    let third = h.requests[2].clone();
    let wake = deliver(&mut h, &gateway(), &third, answer("notes", 900_000));
    run(&mut h, 8, &[wake]);
    assert_eq!(h.actions.len(), 1);
}

#[test]
fn without_apps_config_the_face_echoes_and_asks_no_model() {
    let mut h = Memory::default();
    run(&mut h, 1, &turn(1));
    assert!(h.requests.is_empty());
    assert_eq!(h.actions.len(), 1);
    assert_eq!(
        h.actions[0].args["text"].as_text(),
        Some("open the reading list")
    );
    assert!(!String::from_utf8_lossy(&h.files[STATE_PATH]).contains("asks"));
}

#[test]
fn malformed_config_fails_closed_and_opt_in_manifest_validates() {
    let mut h = installed();
    h.files.insert(
        "/code/face/apps.json".into(),
        br#"{"apps":["notes"]}"#.to_vec(),
    );
    let mut context = Context::new(&mut h, 1, 100, 42);
    assert_eq!(
        wake(&mut context, &turn(1)),
        Err(HostError::InvalidArgument)
    );
    assert!(h.requests.is_empty() && h.actions.is_empty());
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../apps-manifest.json")).unwrap();
    coglet_types::encode_typed("abi::manifest", &manifest).unwrap();
}
