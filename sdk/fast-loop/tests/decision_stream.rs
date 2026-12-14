use coglet_fast_loop::decision_stream::*;
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const PATH: &str = "/data/decision.json";
fn source(prefix: &str, c: &str) -> String {
    format!("{prefix}:{}", c.repeat(64))
}
fn input(device: Device, name: &str) -> Input {
    Input {
        device,
        name: name.into(),
    }
}
fn coglet() -> DecisionModelCoglet {
    DecisionModelCoglet {
        config: Config {
            coglet: source("coglet", "c"),
            control_source: source("surface", "a"),
            observation_source: source("surface", "b"),
            backend_source: source("surface", "d"),
            state_path: PATH.into(),
            action_timeout_us: 100_000,
            allowed_inputs: [
                input(Device::Keyboard, "right"),
                input(Device::Pointer, "left"),
                input(Device::Controller, "a"),
            ]
            .into(),
            memory_every: 2,
        },
    }
}
fn event(kind: &str, payload: Value) -> Event {
    let c = if kind == "observe.frame" {
        "b"
    } else if kind == "decide.result" {
        "d"
    } else {
        "a"
    };
    serde_json::from_value(json!({"source":source("surface", c),"kind":kind,
        "seq":0,"logical_time":0,"correlation_id":"0".repeat(32),"payload":payload}))
    .unwrap()
}
fn goal() -> Event {
    event(
        "decision.goal",
        json!({"instruction":"reach the flag",
    "profile":"offline-game","mode":"instant","budget_ms":200}),
    )
}
fn frame(n: u64) -> Event {
    event(
        "observe.frame",
        json!({"seq":n,"frame_ref":format!("pixel:{n}")}),
    )
}
fn result(request: &Value, actions: Value, report: Value) -> Event {
    event(
        "decide.result",
        json!({"request_id":request["id"],
        "frame_ref":request["args"]["frames"][0]["frame_ref"],
        "actions":actions,"thought":"toward flag","report":report}),
    )
}
fn press_all() -> Value {
    json!([
    {"input":{"device":"keyboard","name":"right"},"pressed":true},
    {"input":{"device":"pointer","name":"left"},"pressed":true},
    {"input":{"device":"controller","name":"a"},"pressed":true}])
}
#[derive(Default, Clone, Debug, PartialEq)]
struct TestHost {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Value>,
    refused: Option<String>,
    now: u64,
}
impl Host for TestHost {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(op, Operation::Emit); // Never call LLM/network imports.
        let a: Value = coglet_types::decode_typed("common::action", bytes).unwrap();
        assert!(a["deadline"].as_u64().unwrap() > self.now, "expired intent");
        if self.refused.as_deref() == a["capability"].as_str() {
            return 2;
        }
        self.actions.push(a);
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
// Model the runtime's ordinary per-wake transactional effect/filesystem overlay.
fn wake(
    c: &DecisionModelCoglet,
    h: &mut TestHost,
    step: u64,
    events: &[Event],
) -> Result<(), HostError> {
    let mut overlay = h.clone();
    overlay.now = step * 1000;
    c.wake(
        &mut Context::new(&mut overlay, step, step * 1000, 42),
        events,
    )?;
    *h = overlay;
    Ok(())
}
fn state(h: &TestHost) -> State {
    serde_json::from_slice(&h.files[PATH]).unwrap()
}
fn requests(h: &TestHost) -> Vec<Value> {
    h.actions
        .iter()
        .filter(|a| a["capability"] == "decide.step")
        .cloned()
        .collect()
}
fn start(c: &DecisionModelCoglet, h: &mut TestHost) -> Value {
    wake(c, h, 1, &[goal(), frame(1)]).unwrap();
    requests(h)[0].clone()
}

#[test]
fn decision_plays_scripted_game_replays_same_hash() {
    let c = coglet();
    let mut h = TestHost::default();
    let mut journal = vec![vec![goal(), frame(1)]];
    wake(&c, &mut h, 1, &journal[0]).unwrap();
    let mut backend_calls = 0;
    // Pixels-only mock: its entire observation is the opaque captured-frame ref.
    // The game advances solely when a recorded input action is applied.
    let mut x = 0;
    for n in 1..=4 {
        let request = requests(&h).last().unwrap().clone();
        assert_eq!(
            request["args"]["frames"][0]["frame_ref"],
            format!("pixel:{n}")
        );
        backend_calls += 1;
        let reply = result(
            &request,
            json!([{"input":{"device":"keyboard","name":"right"},"pressed":true}]),
            Value::Null,
        );
        let events = vec![reply];
        let before = h.actions.len();
        wake(&c, &mut h, 2 * n, &events).unwrap();
        journal.push(events);
        x += h.actions[before..]
            .iter()
            .filter(|a| a["capability"] == "act.keyboard")
            .count();
        if n < 4 {
            let events = vec![frame(n + 1)];
            wake(&c, &mut h, 2 * n + 1, &events).unwrap();
            journal.push(events);
        }
    }
    assert_eq!(x, 4);
    assert_eq!(backend_calls, 4);
    let mut replay = TestHost::default();
    for (i, events) in journal.iter().enumerate() {
        wake(&c, &mut replay, i as u64 + 1, events).unwrap();
    }
    // Replay has no backend object/callback: the journal supplies replies.
    assert_eq!(h, replay);
    assert_eq!(
        Sha256::digest(&h.files[PATH]),
        Sha256::digest(&replay.files[PATH])
    );
    assert_eq!(
        h.actions
            .iter()
            .filter(|a| a["capability"] == "memory.write")
            .count(),
        2
    );
}

#[test]
fn stale_frames_dropped_never_queued() {
    let c = coglet();
    let mut h = TestHost::default();
    let req = start(&c, &mut h);
    for n in 2..=100 {
        wake(&c, &mut h, n, &[frame(n)]).unwrap();
    }
    assert_eq!(requests(&h).len(), 1);
    assert_eq!(state(&h).latest.unwrap().seq, 100);
    wake(&c, &mut h, 101, &[result(&req, press_all(), Value::Null)]).unwrap();
    assert!(state(&h).held.is_empty());
    assert_eq!(requests(&h).len(), 2);
    let newest = requests(&h)[1].clone();
    assert_eq!(newest["args"]["frames"][0]["seq"], 100);
    assert!(
        h.actions
            .iter()
            .all(|a| !a["capability"].as_str().unwrap().starts_with("act."))
    );
    wake(
        &c,
        &mut h,
        102,
        &[result(&newest, press_all(), Value::Null)],
    )
    .unwrap();
    assert_eq!(state(&h).held.len(), 3);
    assert_eq!(state(&h).dropped_frames, 99);
    // Duplicate/old captures cannot become a future request.
    wake(&c, &mut h, 103, &[frame(99), frame(100)]).unwrap();
    assert_eq!(requests(&h).len(), 2);
}

#[test]
fn decision_stop_releases_held_inputs() {
    for kind in ["decision.stop", "decision.kill"] {
        let c = coglet();
        let mut h = TestHost::default();
        let req = start(&c, &mut h);
        wake(&c, &mut h, 2, &[result(&req, press_all(), Value::Null)]).unwrap();
        wake(&c, &mut h, 3, &[frame(2)]).unwrap();
        let pending = requests(&h)[1].clone();
        let before = h.actions.len();
        wake(
            &c,
            &mut h,
            4,
            &[
                result(&pending, press_all(), Value::Null),
                goal(),
                event(kind, json!({})),
            ],
        )
        .unwrap();
        assert_eq!(h.actions.len() - before, 3);
        assert!(
            h.actions[before..]
                .iter()
                .all(|a| a["args"]["pressed"] == false)
        );
        let s = state(&h);
        assert!(s.held.is_empty() && s.goal.is_none() && s.pending.is_none());
        wake(
            &c,
            &mut h,
            5,
            &[result(&pending, press_all(), Value::Null), frame(3)],
        )
        .unwrap();
        assert_eq!(h.actions.len() - before, 3);
    }
}

#[test]
fn report_routing_leaves_absent_holds_to_router() {
    let c = coglet();
    let mut h = TestHost::default();
    let req = start(&c, &mut h);
    let report = json!({"progress":"looping","stuck":true,"help":"which way?"});
    wake(&c, &mut h, 2, &[result(&req, json!([]), report)]).unwrap();
    // ADR-0036 semantics in the mock router: absent unsolicited reports are
    // held; attention.request bypasses. The SDK must not locally drain/hold.
    let mut held = Vec::new();
    let mut delivered = Vec::new();
    for a in &h.actions {
        match a["capability"].as_str().unwrap() {
            "decision.report" => held.push(a.clone()),
            "attention.request" => delivered.push(a.clone()),
            _ => (),
        }
    }
    assert_eq!(held.len(), 1);
    assert_eq!(delivered.len(), 1);
    assert_eq!(held[0]["args"]["stuck"], true);
    let check_in = json!({"held":held});
    assert_eq!(check_in["held"][0]["args"]["progress"], "looping");
    // Presence is deliberately not an SDK switch: a present router delivers
    // this same report as-is, with no model or action-policy change.
    delivered.push(check_in["held"][0].clone());
    assert_eq!(delivered.len(), 2);
}

#[test]
fn newest_frame_in_same_batch_invalidates_older_reply() {
    let c = coglet();
    let mut h = TestHost::default();
    let req = start(&c, &mut h);
    wake(
        &c,
        &mut h,
        2,
        &[result(&req, press_all(), Value::Null), frame(2), frame(3)],
    )
    .unwrap();
    assert!(state(&h).held.is_empty());
    assert_eq!(requests(&h)[1]["args"]["frames"][0]["seq"], 3);
}

#[test]
fn sources_policy_deadline_and_refusals_fail_closed() {
    let c = coglet();
    let mut h = TestHost::default();
    let req = start(&c, &mut h);
    let mut foreign = result(&req, press_all(), Value::Null);
    foreign.source = source("surface", "e");
    wake(&c, &mut h, 2, &[foreign]).unwrap();
    assert!(state(&h).pending.is_some());
    let bad = result(
        &req,
        json!([{"input":{"device":"keyboard","name":"alt-f4"},"pressed":true}]),
        Value::Null,
    );
    wake(&c, &mut h, 3, &[bad]).unwrap();
    assert!(state(&h).held.is_empty());
    wake(&c, &mut h, 4, &[frame(2)]).unwrap();
    let req = requests(&h).last().unwrap().clone();
    h.refused = Some("act.pointer".into());
    let before = h.clone();
    assert_eq!(
        wake(&c, &mut h, 5, &[result(&req, press_all(), Value::Null)]),
        Err(HostError::PermissionDenied)
    );
    assert_eq!(h, before);
    h.refused = None;
    wake(&c, &mut h, 300, &[result(&req, press_all(), Value::Null)]).unwrap();
    assert!(state(&h).held.is_empty());
    assert!(state(&h).pending.is_none());
}

#[test]
fn goal_reset_releases_and_ignores_previous_episode_reply() {
    let c = coglet();
    let mut h = TestHost::default();
    let req = start(&c, &mut h);
    wake(&c, &mut h, 2, &[result(&req, press_all(), Value::Null)]).unwrap();
    wake(&c, &mut h, 3, &[frame(2)]).unwrap();
    let old = requests(&h)[1].clone();
    wake(
        &c,
        &mut h,
        4,
        &[goal(), result(&old, press_all(), Value::Null), frame(3)],
    )
    .unwrap();
    let s = state(&h);
    assert!(s.held.is_empty());
    assert!(s.notes.is_empty());
    assert_eq!(s.pending.unwrap().frame.seq, 3);
}
#[test]
fn exact_deadline_expires_and_stop_refusal_retains_held_for_retry() {
    let c = coglet();
    let mut h = TestHost::default();
    let req = start(&c, &mut h);
    wake(&c, &mut h, 201, &[result(&req, press_all(), Value::Null)]).unwrap();
    assert!(state(&h).held.is_empty());
    assert!(state(&h).pending.is_none());
    wake(&c, &mut h, 202, &[frame(2)]).unwrap();
    let req = requests(&h).last().unwrap().clone();
    wake(&c, &mut h, 203, &[result(&req, press_all(), Value::Null)]).unwrap();
    h.refused = Some("act.pointer".into());
    let before = h.clone();
    assert_eq!(
        wake(&c, &mut h, 204, &[event("decision.stop", json!({}))]),
        Err(HostError::PermissionDenied)
    );
    assert_eq!(h, before);
    assert_eq!(state(&h).held.len(), 3);
    h.refused = None;
    wake(&c, &mut h, 205, &[event("decision.stop", json!({}))]).unwrap();
    assert!(state(&h).held.is_empty());
}
