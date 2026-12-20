use coglet_fast_loop::decision_stream::*;
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_types::Value as Cbor;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const PATH: &str = "/data/decision.json";
fn source(c: char) -> String {
    format!("surface:{}", c.to_string().repeat(64))
}
fn coglet() -> DecisionModelCoglet {
    DecisionModelCoglet {
        config: Config {
            coglet: format!("coglet:{}", "c".repeat(64)),
            control_source: source('a'),
            observation_source: source('b'),
            backend_source: source('d'),
            state_path: PATH.into(),
            action_timeout_us: 100_000,
            allowed_inputs: [Input {
                device: Device::Keyboard,
                name: "right".into(),
            }]
            .into(),
            memory_every: 2,
        },
    }
}
fn event(kind: &str, payload: Value) -> Event {
    let sender = match kind {
        "observe.state" | "observe.frame" => 'b',
        "decide.result" => 'd',
        _ => 'a',
    };
    serde_json::from_value(json!({"source":source(sender), "kind":kind,
        "seq":0,"logical_time":0,"correlation_id":"0".repeat(32),"payload":payload}))
    .unwrap()
}
fn goal() -> Event {
    event(
        "decision.goal",
        json!({"instruction":"reach flag", "profile":"offline-state",
        "mode":"instant", "budget_ms":200}),
    )
}
fn observe(n: u64) -> Event {
    event(
        "observe.state",
        json!({"revision":n,"state":{"player":n-1,"flag":4,
        "ready":true,"optional":null,"items":[-2,"key"]}}),
    )
}
fn reply(request: &Value) -> Event {
    event(
        "decide.result",
        json!({"request_id":request["id"],
        "revision":request["args"]["revision"],
        "actions":[{"input":{"device":"keyboard","name":"right"},"pressed":true}],
        "thought":"toward flag","report":null}),
    )
}
#[derive(Clone, Debug, Default, PartialEq)]
struct TestHost {
    files: BTreeMap<String, Vec<u8>>,
    effects: Vec<Vec<u8>>,
    refused: Option<String>,
}
impl Host for TestHost {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(op, Operation::Emit, "no network/LLM imports");
        let a: Value = coglet_types::decode_typed("common::action", bytes).unwrap();
        if self.refused.as_deref() == a["capability"].as_str() {
            return 2;
        }
        self.effects.push(bytes.into());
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
fn wake(h: &mut TestHost, step: u64, events: &[Event]) -> Result<(), HostError> {
    // Reconstruct both helper and Context on every wake, with the ordinary
    // transactional runtime overlay. The only continuity is serialized storage.
    let mut overlay = h.clone();
    coglet().wake(
        &mut Context::new(&mut overlay, step, step * 1000, 42),
        events,
    )?;
    *h = overlay;
    Ok(())
}
fn actions(h: &TestHost, capability: &str) -> Vec<Value> {
    h.effects
        .iter()
        .map(|b| coglet_types::decode_typed("common::action", b).unwrap())
        .filter(|a: &Value| a["capability"] == capability)
        .collect()
}
fn state(h: &TestHost) -> State {
    serde_json::from_slice(&h.files[PATH]).unwrap()
}
fn start(h: &mut TestHost) -> Value {
    wake(h, 1, &[goal(), observe(1)]).unwrap();
    actions(h, "decide.step")[0].clone()
}

#[test]
fn structured_backend_receives_state_without_frames_restart_and_replay_equal() {
    let mut live = TestHost::default();
    let mut journal = vec![vec![goal(), observe(1)]];
    wake(&mut live, 1, &journal[0]).unwrap();
    let mut game_player = 0;
    // Mock backend consumes structured state directly, no pixel/reference path.
    for n in 1..=4 {
        let request = actions(&live, "decide.step").last().unwrap().clone();
        assert!(request["args"].get("frames").is_none());
        assert_eq!(request["args"]["revision"], n);
        assert_eq!(request["args"]["state"]["player"], game_player);
        assert_eq!(request["args"]["state"]["flag"], 4);
        let events = vec![reply(&request)];
        wake(&mut live, 2 * n, &events).unwrap();
        journal.push(events);
        game_player += 1;
        if n < 4 {
            let events = vec![observe(n + 1)];
            wake(&mut live, 2 * n + 1, &events).unwrap();
            journal.push(events);
        }
    }
    assert_eq!(game_player, 4);
    assert_eq!(actions(&live, "act.keyboard").len(), 4);
    assert_eq!(actions(&live, "memory.write").len(), 2);
    let bytes = serde_json::to_vec(&journal).unwrap();
    let recorded: Vec<Vec<Event>> = serde_json::from_slice(&bytes).unwrap();
    let mut replay = TestHost::default();
    // No backend calls: only recorded events; byte-for-byte effects and files.
    for (i, events) in recorded.iter().enumerate() {
        wake(&mut replay, i as u64 + 1, events).unwrap();
    }
    assert_eq!(live, replay);
}

#[test]
fn newest_state_invalidates_reply_in_every_batch_order_one_in_flight() {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut h = TestHost::default();
        let old = start(&mut h);
        let events = [reply(&old), observe(2), observe(3)];
        wake(&mut h, 2, &order.map(|i| events[i].clone())).unwrap();
        assert!(actions(&h, "act.keyboard").is_empty());
        let requests = actions(&h, "decide.step");
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1]["args"]["revision"], 3);
        // Rapid observations replace only the latest slot, never dispatch a queue.
        for n in 4..=100 {
            wake(&mut h, n, &[observe(n)]).unwrap();
        }
        assert_eq!(actions(&h, "decide.step").len(), 2);
        assert_eq!(state(&h).latest.unwrap().revision(), 100);
        wake(&mut h, 101, &[reply(&requests[1])]).unwrap();
        assert!(actions(&h, "act.keyboard").is_empty());
        assert_eq!(actions(&h, "decide.step")[2]["args"]["revision"], 100);
    }
}

#[test]
fn forged_source_request_revision_and_cross_kind_replies_cannot_stage_inputs() {
    let mut h = TestHost::default();
    let req = start(&mut h);
    let mut foreign_observation = observe(99);
    foreign_observation.source = source('e');
    wake(&mut h, 2, &[foreign_observation]).unwrap();
    assert_eq!(state(&h).last_seq, Some(1));
    let mut candidates = vec![];
    let mut foreign = reply(&req);
    foreign.source = source('e');
    candidates.push(foreign);
    for (key, value) in [
        ("revision", json!(2)),
        ("request_id", json!("f".repeat(32))),
        ("frame_ref", json!("pixel:1")),
    ] {
        let mut forged = reply(&req);
        forged
            .payload
            .insert(key.into(), coglet_fast_loop::json_to_cbor(&value).unwrap());
        candidates.push(forged);
    }
    let mut missing = reply(&req);
    missing.payload.remove("revision");
    candidates.push(missing);
    for (i, candidate) in candidates.into_iter().enumerate() {
        wake(&mut h, i as u64 + 3, &[candidate]).unwrap();
        assert!(actions(&h, "act.keyboard").is_empty());
        assert_eq!(state(&h).pending.unwrap().request_id, req["id"]);
    }
    wake(&mut h, 20, &[reply(&req)]).unwrap();
    assert_eq!(actions(&h, "act.keyboard").len(), 1);
    let before = h.clone();
    wake(&mut h, 20, &[reply(&req)]).unwrap();
    assert_eq!(h, before);
}

fn state_value(value: Cbor) -> Event {
    let mut e = observe(2);
    e.payload.insert(
        "state".into(),
        Cbor::Map(vec![(Cbor::Text("value".into()), value)]),
    );
    e
}
#[test]
fn deep_oversized_and_nonprofile_observations_fail_before_effects() {
    let mut deep = Cbor::Null;
    for _ in 0..MAX_STATE_DEPTH {
        deep = Cbor::Array(vec![deep]);
    }
    let mut invalid = vec![
        deep,
        Cbor::Text("x".repeat(4097)),
        Cbor::Array(vec![Cbor::Null; MAX_STATE_NODES]),
        Cbor::Array(vec![Cbor::Text("x".repeat(4096)); 4]),
        Cbor::Float(1.0),
        Cbor::Bytes(vec![1]),
        Cbor::Tag(1, Box::new(Cbor::Null)),
        Cbor::Map(vec![(Cbor::Integer(1.into()), Cbor::Null)]),
        Cbor::Map(vec![
            (Cbor::Text("k".into()), Cbor::Null),
            (Cbor::Text("k".into()), Cbor::Bool(true)),
        ]),
    ];
    // Unknown envelope fields, non-map/empty state and invalid revisions also fail.
    let mut events: Vec<_> = invalid.drain(..).map(state_value).collect();
    for value in [Cbor::Null, Cbor::Array(vec![]), Cbor::Map(vec![])] {
        let mut e = observe(2);
        e.payload.insert("state".into(), value);
        events.push(e);
    }
    let mut extra = observe(2);
    extra
        .payload
        .insert("source".into(), Cbor::Text(source('b')));
    events.push(extra);
    for value in [
        Cbor::Integer((-1).into()),
        Cbor::Float(2.0),
        Cbor::Text("2".into()),
    ] {
        let mut e = observe(2);
        e.payload.insert("revision".into(), value);
        events.push(e);
    }
    for bad in events {
        let mut h = TestHost::default();
        let req = start(&mut h);
        let before = h.clone();
        assert_eq!(
            wake(&mut h, 2, &[reply(&req), bad]),
            Err(HostError::InvalidArgument)
        );
        assert_eq!(h, before);
    }
}

#[test]
fn profile_bounds_accept_near_limits_and_integer_extremes() {
    let mut h = TestHost::default();
    let mut deep = Cbor::Null;
    for _ in 0..MAX_STATE_DEPTH - 2 {
        deep = Cbor::Array(vec![deep]);
    }
    let e = state_value(Cbor::Array(vec![
        deep,
        Cbor::Integer(i64::MIN.into()),
        Cbor::Integer(u64::MAX.into()),
        Cbor::Text("x".repeat(4096)),
    ]));
    wake(&mut h, 1, &[goal(), e]).unwrap();
    assert_eq!(actions(&h, "decide.step").len(), 1);
}

#[test]
fn exact_node_byte_and_depth_limits_are_enforced() {
    // Envelope revision + state map + key + value array = four nodes.
    for extra in [0, 1] {
        let mut h = TestHost::default();
        let e = state_value(Cbor::Array(vec![Cbor::Null; MAX_STATE_NODES - 4 + extra]));
        let result = wake(&mut h, 1, &[goal(), e]);
        assert_eq!(result.is_ok(), extra == 0);
    }
    // Envelope keys cost 31 bytes; revision/state/key/array cost 41;
    // four text headers cost 36. The strings fill the remaining byte budget.
    for extra in [0, 1] {
        let mut h = TestHost::default();
        let remaining = MAX_STATE_BYTES - 108 + extra;
        let e = state_value(Cbor::Array(vec![
            Cbor::Text("x".repeat(4096)),
            Cbor::Text("x".repeat(4096)),
            Cbor::Text("x".repeat(4096)),
            Cbor::Text("x".repeat(remaining - 3 * 4096)),
        ]));
        assert_eq!(wake(&mut h, 1, &[goal(), e]).is_ok(), extra == 0);
    }
    // State map is depth zero, value is depth one.
    for extra in [0, 1] {
        let mut value = Cbor::Null;
        for _ in 0..MAX_STATE_DEPTH - 1 + extra {
            value = Cbor::Array(vec![value]);
        }
        let mut h = TestHost::default();
        assert_eq!(
            wake(&mut h, 1, &[goal(), state_value(value)]).is_ok(),
            extra == 0
        );
    }
}

#[test]
fn newer_pixel_observation_invalidates_structured_reply() {
    for reverse in [false, true] {
        let mut h = TestHost::default();
        let request = start(&mut h);
        let frame = event("observe.frame", json!({"seq":2,"frame_ref":"pixel:2"}));
        let mut events = vec![reply(&request), frame];
        if reverse {
            events.reverse();
        }
        wake(&mut h, 2, &events).unwrap();
        assert!(actions(&h, "act.keyboard").is_empty());
        assert_eq!(actions(&h, "decide.step")[1]["args"]["frames"][0]["seq"], 2);
    }
}

#[test]
fn deadline_goal_reset_and_stop_dominate_structured_inputs() {
    let mut h = TestHost::default();
    let req = start(&mut h);
    wake(&mut h, 201, &[reply(&req)]).unwrap(); // exact deadline
    assert!(actions(&h, "act.keyboard").is_empty());
    assert!(state(&h).pending.is_none());
    wake(&mut h, 202, &[observe(2)]).unwrap();
    let req = actions(&h, "decide.step")[1].clone();
    wake(&mut h, 203, &[reply(&req)]).unwrap();
    assert_eq!(state(&h).held.len(), 1);
    wake(&mut h, 204, &[observe(3)]).unwrap();
    let req = actions(&h, "decide.step")[2].clone();
    h.refused = Some("act.keyboard".into());
    let before = h.clone();
    assert_eq!(
        wake(&mut h, 205, &[event("decision.stop", json!({}))]),
        Err(HostError::PermissionDenied)
    );
    assert_eq!(h, before);
    h.refused = None;
    // Malformed observations cannot prevent trusted stop/release dominance.
    wake(
        &mut h,
        205,
        &[
            reply(&req),
            goal(),
            state_value(Cbor::Float(1.0)),
            event("decision.stop", json!({})),
        ],
    )
    .unwrap();
    let s = state(&h);
    assert!(s.held.is_empty() && s.goal.is_none() && s.pending.is_none() && s.latest.is_none());
    let released = actions(&h, "act.keyboard");
    assert_eq!(released.len(), 2);
    assert_eq!(released[1]["args"]["pressed"], false);
    let count = h.effects.len();
    wake(&mut h, 206, &[reply(&req), observe(4)]).unwrap();
    assert_eq!(h.effects.len(), count);
    wake(&mut h, 207, &[goal(), observe(5), reply(&req)]).unwrap();
    assert_eq!(actions(&h, "act.keyboard").len(), 2);
}

#[test]
fn frame_and_state_share_revision_and_old_pixel_state_files_still_load() {
    let mut h = TestHost::default();
    let frame = event("observe.frame", json!({"seq":1,"frame_ref":"pixel:1"}));
    wake(&mut h, 1, &[goal(), frame]).unwrap();
    let old = actions(&h, "decide.step")[0].clone();
    // Untagged Observation keeps the original persisted Frame representation.
    let persisted: Value = serde_json::from_slice(&h.files[PATH]).unwrap();
    assert_eq!(persisted["latest"], json!({"seq":1,"frame_ref":"pixel:1"}));
    let pixel_reply = event(
        "decide.result",
        json!({"request_id":old["id"],"frame_ref":"pixel:1",
        "actions":[{"input":{"device":"keyboard","name":"right"},"pressed":true}],
        "thought":null,"report":null}),
    );
    wake(&mut h, 2, &[pixel_reply, observe(2)]).unwrap();
    assert!(actions(&h, "act.keyboard").is_empty());
    assert_eq!(actions(&h, "decide.step")[1]["args"]["revision"], 2);
}
