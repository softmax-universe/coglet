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
    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        let offset = usize::try_from(offset).map_err(|_| HostError::InvalidArgument)?;
        Ok(self.files.get(path).map(|bytes| {
            bytes
                .get(offset..)
                .unwrap_or_default()
                .iter()
                .take(limit)
                .copied()
                .collect()
        }))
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

// Pixels-only deterministic game adapter. Backend sees a raster reference, not
// the internal player/flag state. Both live and replay feed emitted inputs into
// this same transition function; hashing the guest file alone is insufficient.
#[derive(Default, Debug, PartialEq, serde::Serialize)]
struct PixelGame {
    player: u8,
    ticks: u8,
}
impl PixelGame {
    fn capture(&self) -> Event {
        let mut pixels = [0u8; 5];
        pixels[4] = 2; // goal
        pixels[self.player as usize] = 1;
        event(
            "observe.frame",
            json!({"seq":self.ticks as u64+1,
            "frame_ref":format!("raster:{pixels:?}")}),
        )
    }
    fn apply(&mut self, actions: &[Value]) {
        for a in actions {
            if a["capability"] == "act.keyboard" && a["args"]["pressed"] == true {
                match a["args"]["input"].as_str().unwrap() {
                    "right" => self.player = (self.player + 1).min(4),
                    other => panic!("unexpected game control {other}"),
                }
                self.ticks += 1;
            }
        }
    }
    fn hash(&self) -> Vec<u8> {
        Sha256::digest(serde_json::to_vec(self).unwrap()).to_vec()
    }
}
#[derive(Default)]
struct MockBackend {
    calls: usize,
    forbidden: bool,
}
impl MockBackend {
    fn decide(&mut self, request: &Value) -> Event {
        assert!(!self.forbidden, "replay called backend");
        self.calls += 1;
        let raster = request["args"]["frames"][0]["frame_ref"].as_str().unwrap();
        assert!(raster.starts_with("raster:["));
        assert!(!raster.ends_with("1]"), "goal already reached");
        result(
            request,
            json!([{"input":{"device":"keyboard","name":"right"},"pressed":true}]),
            Value::Null,
        )
    }
}
#[test]
fn decision_plays_scripted_game_replays_same_hash() {
    let c = coglet();
    let mut h = TestHost::default();
    let mut game = PixelGame::default();
    let mut backend = MockBackend::default();
    let mut journal = vec![vec![goal(), game.capture()]];
    wake(&c, &mut h, 1, &journal[0]).unwrap();
    for n in 1..=4 {
        let request = requests(&h).last().unwrap().clone();
        let events = vec![backend.decide(&request)];
        let before = h.actions.len();
        wake(&c, &mut h, 2 * n, &events).unwrap();
        journal.push(events);
        game.apply(&h.actions[before..]);
        if n < 4 {
            let events = vec![game.capture()];
            wake(&c, &mut h, 2 * n + 1, &events).unwrap();
            journal.push(events);
        }
    }
    assert_eq!(game.player, 4);
    assert_eq!(game.ticks, 4);
    assert_eq!(backend.calls, 4);
    let mut replay = TestHost::default();
    let mut replay_game = PixelGame::default();
    let replay_backend = MockBackend {
        forbidden: true,
        ..Default::default()
    };
    // Store and decode the journal, not in-memory aliases to original events.
    let bytes = serde_json::to_vec(&journal).unwrap();
    let recorded: Vec<Vec<Event>> = serde_json::from_slice(&bytes).unwrap();
    for (i, events) in recorded.iter().enumerate() {
        if let Some(capture) = events.iter().find(|e| e.kind == "observe.frame") {
            assert_eq!(capture.payload, replay_game.capture().payload);
        }
        let before = replay.actions.len();
        wake(&c, &mut replay, i as u64 + 1, events).unwrap();
        replay_game.apply(&replay.actions[before..]);
    }
    assert_eq!(replay_backend.calls, 0);
    assert_eq!(game, replay_game);
    assert_eq!(game.hash(), replay_game.hash());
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
    assert_eq!(state(&h).latest.unwrap().revision(), 100);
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
fn reports_held_for_check_in_and_stuck_requests_bypass_mock_router() {
    let c = coglet();
    let mut h = TestHost::default();
    let req = start(&c, &mut h);
    let report = json!({"progress":"moving","stuck":false,"help":null});
    wake(&c, &mut h, 2, &[result(&req, json!([]), report.clone())]).unwrap();
    let reports: Vec<_> = h
        .actions
        .iter()
        .filter(|a| a["capability"] == "decision.report")
        .collect();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0]["args"], report);
    // Do not echo an attention call correlation: unsolicited reports must enter
    // the router's normal presence-hold path. This test proves SDK staging only,
    // not serving-router presence/check-in delivery (outside this crate's layer).
    assert_eq!(reports[0]["correlation_id"], reports[0]["id"]);
    assert!(
        h.actions
            .iter()
            .all(|a| a["capability"] != "attention.request")
    );
    wake(&c, &mut h, 3, &[frame(2)]).unwrap();
    let req = requests(&h).last().unwrap().clone();
    let report = json!({"progress":"looping","stuck":true,"help":"which way?"});
    wake(&c, &mut h, 4, &[result(&req, json!([]), report.clone())]).unwrap();
    let reports: Vec<_> = h
        .actions
        .iter()
        .filter(|a| a["capability"] == "decision.report")
        .collect();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[1]["args"], report);
    let attention: Vec<_> = h
        .actions
        .iter()
        .filter(|a| a["capability"] == "attention.request")
        .collect();
    assert_eq!(attention.len(), 1);
    assert_eq!(
        attention[0]["args"],
        json!({"urgency":"high","reason":"which way?"})
    );
    assert_ne!(attention[0]["id"], reports[1]["id"]);
    // Exercise the repository's independent presence transition oracle, rather
    // than reimplementing holds in this test. Only byte encoding is substituted:
    // these tiny records cannot approach the oracle's encoded-byte limit. This
    // is mock-router semantic proof, not native serving-router qualification.
    let mut child = std::process::Command::new("python3")
        .arg("-c")
        .arg(
            r#"
import sys, json, types
sys.path.insert(0, sys.argv[1])
common = types.ModuleType('test_common')
common.encode = lambda value: json.dumps(value, sort_keys=True).encode()
sys.modules['test_common'] = common
from presence_oracle import Presence
report, request = json.load(sys.stdin)
sender = report['coglet']
attention = 'coglet:' + 'e'*64
cogent = 'hub:' + 'f'*64
router = Presence(cogent, attention, [sender, attention])
def delivery(action):
    return dict(id=action['id'], sender=sender, event=dict(source=sender,
        kind=action['capability'], seq=1, logical_time=1, payload=action['args'],
        correlation_id=action['correlation_id']))
message = delivery(report)
assert router.message(sender, attention, message, 0) is None
assert router.delivered == []
params = dict(request['args'], cogent=cogent, coglet=sender)
forwarded = router.request(params, {'presence.request'}, sender, 0)
assert forwarded['target'] == attention
assert forwarded['params']['reason'] == 'which way?'
assert len(router.delivered) == 1
check_in = router.check_in(sender)
assert check_in['held'] == [message]
assert router.check_in(sender)['held'] == []
router.set(dict(cogent=cogent,base=0,add=[sender],remove=[]), {'presence.set'})
router.message(sender, attention, message, 1)
assert router.delivered[-1] == message
assert router.check_in(sender)['held'] == []
"#,
        )
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../spec/tests"))
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&[reports[1], attention[0]]).unwrap())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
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
    assert_eq!(s.pending.unwrap().frame.revision(), 3);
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

// Drive real request/result wakes, retaining serialized events for replay.
fn thoughts(c: &DecisionModelCoglet, count: u64) -> (TestHost, Vec<Vec<Event>>) {
    let mut h = TestHost::default();
    let mut journal = vec![vec![goal(), frame(1)]];
    wake(c, &mut h, 1, &journal[0]).unwrap();
    for n in 1..=count {
        let request = requests(&h).last().unwrap().clone();
        let reply = thought_result(&request, n, json!([]), Value::Null);
        wake(c, &mut h, 2 * n, std::slice::from_ref(&reply)).unwrap();
        journal.push(vec![reply]);
        assert!(state(&h).notes.len() <= 15);
        if n < count {
            let events = vec![frame(n + 1)];
            wake(c, &mut h, 2 * n + 1, &events).unwrap();
            journal.push(events);
        }
    }
    (h, journal)
}
fn thought_result(request: &Value, n: u64, actions: Value, report: Value) -> Event {
    event(
        "decide.result",
        json!({"request_id":request["id"],
            "frame_ref":request["args"]["frames"][0]["frame_ref"],
            "actions":actions,"thought":format!("thought{n}"),"report":report}),
    )
}
fn memory_notes(h: &TestHost) -> Vec<String> {
    h.actions
        .iter()
        .filter(|a| a["capability"] == "memory.write")
        .flat_map(|a| {
            assert_eq!(a["args"].as_object().unwrap().len(), 1);
            let notes = a["args"]["notes"].as_array().unwrap();
            assert!(notes.len() <= 15);
            notes.iter().map(|n| n.as_str().unwrap().to_owned())
        })
        .collect()
}

#[test]
fn memory_every_above_window_persists_every_thought() {
    for every in [16, 20, u32::MAX] {
        let mut c = coglet();
        c.config.memory_every = every;
        let (h, _) = thoughts(&c, 61);
        let persisted = memory_notes(&h);
        // Only the newest tail may still be outstanding. No evicted note may
        // rely on the in-memory window as its sole copy.
        for n in 1..=46 {
            assert!(
                persisted.contains(&format!("thought{n}")),
                "K={every}, n={n}"
            );
        }
        let s = state(&h);
        assert_eq!(
            s.notes,
            (47..=61).map(|n| format!("thought{n}")).collect::<Vec<_>>()
        );
        for n in 1..=61 {
            let note = format!("thought{n}");
            assert!(persisted.contains(&note) || s.notes.contains(&note));
        }
    }
}

#[test]
fn zero_disabled() {
    let mut c = coglet();
    c.config.memory_every = 0;
    let (h, _) = thoughts(&c, 61);
    assert!(memory_notes(&h).is_empty());
    assert_eq!(state(&h).notes.len(), 15);
    assert_eq!(state(&h).thoughts_since_write, 61);
}

#[test]
fn refusal_rolls_back_wake() {
    for every in [16, 20, u32::MAX] {
        let mut c = coglet();
        c.config.memory_every = every;
        let (mut h, _) = thoughts(&c, 15);
        wake(&c, &mut h, 31, &[frame(16)]).unwrap();
        let request = requests(&h).last().unwrap().clone();
        let reply = thought_result(
            &request,
            16,
            press_all(),
            json!({"progress":"moving","stuck":false,"help":null}),
        );
        for refused in ["memory.write", "decision.report"] {
            h.refused = Some(refused.into());
            let before = h.clone();
            assert_eq!(
                wake(&c, &mut h, 32, std::slice::from_ref(&reply)),
                Err(HostError::PermissionDenied)
            );
            assert_eq!(h, before, "K={every}, refused={refused}");
        }
        h.refused = None;
        wake(&c, &mut h, 32, std::slice::from_ref(&reply)).unwrap();
        assert!(memory_notes(&h).contains(&"thought1".to_owned()));
        assert_eq!(state(&h).thoughts_since_write, 1);
        assert_eq!(state(&h).held.len(), 3);
        let before = h.clone();
        wake(&c, &mut h, 32, &[reply]).unwrap();
        assert_eq!(h, before); // Duplicate result cannot write again.
    }
}

#[test]
fn replay_matches() {
    for every in [16, 20, u32::MAX] {
        let mut c = coglet();
        c.config.memory_every = every;
        let (live, journal) = thoughts(&c, 61);
        let bytes = serde_json::to_vec(&journal).unwrap();
        let recorded: Vec<Vec<Event>> = serde_json::from_slice(&bytes).unwrap();
        let mut replay = TestHost::default();
        for (i, events) in recorded.iter().enumerate() {
            wake(&c, &mut replay, i as u64 + 1, events).unwrap();
        }
        assert!(!memory_notes(&live).is_empty());
        assert_eq!(live, replay);
    }
}

fn acts(h: &TestHost) -> Vec<Value> {
    h.actions
        .iter()
        .filter(|a| a["capability"].as_str().unwrap().starts_with("act."))
        .cloned()
        .collect()
}

// Backend slower than the frame cadence: replies that land after a newer frame
// are discarded; any act.* that is staged names the newest frame at that wake.
#[test]
fn slow_backend_actions_always_name_newest_frame() {
    let c = coglet();
    let mut h = TestHost::default();
    let mut newest = 1;
    let mut step = 1;
    let mut req = start(&c, &mut h);
    let mut acted = 0;
    for cycle in 0..6u64 {
        // Odd cycles: the backend is slow, three frames arrive before its reply.
        let slow = cycle % 2 == 1;
        if slow {
            for _ in 0..3 {
                newest += 1;
                step += 1;
                wake(&c, &mut h, step, &[frame(newest)]).unwrap();
            }
        }
        let before = acts(&h).len();
        let held_before = state(&h).held;
        step += 1;
        wake(&c, &mut h, step, &[result(&req, press_all(), Value::Null)]).unwrap();
        let staged = &acts(&h)[before..];
        if slow {
            // Stale reply: no input staged, nothing held, still one in flight.
            assert!(staged.is_empty(), "stale reply acted in cycle {cycle}");
            assert_eq!(state(&h).held, held_before);
            assert_eq!(state(&h).pending.unwrap().frame.revision(), newest);
        } else {
            acted += 1;
            assert_eq!(staged.len(), 3);
            for a in staged {
                assert_eq!(a["args"]["frame_ref"], format!("pixel:{newest}"));
            }
        }
        // Exactly one request is ever outstanding, and it names the newest frame.
        let last = requests(&h).last().unwrap().clone();
        if slow {
            assert_eq!(last["args"]["frames"][0]["seq"], newest);
            req = last;
        } else {
            newest += 1;
            step += 1;
            wake(&c, &mut h, step, &[frame(newest)]).unwrap();
            req = requests(&h).last().unwrap().clone();
            assert_eq!(req["args"]["frames"][0]["seq"], newest);
        }
    }
    assert_eq!(acted, 3);
    // Every staged input refers to a frame that was the newest when it was staged.
    for a in acts(&h) {
        let n = a["args"]["frame_ref"]
            .as_str()
            .unwrap()
            .trim_start_matches("pixel:")
            .parse::<u64>()
            .unwrap();
        assert!(n <= newest);
    }
    assert!(state(&h).dropped_frames >= 9);
}

// Inputs pressed across several steps are all released by one stop wake; a stop
// from any non-control source is ignored; a second stop is a no-op.
#[test]
fn stop_releases_inputs_held_across_steps_in_one_wake() {
    let c = coglet();
    let mut h = TestHost::default();
    let req = start(&c, &mut h);
    let one =
        |name: &str, device: &str| json!([{"input":{"device":device,"name":name},"pressed":true}]);
    wake(
        &c,
        &mut h,
        2,
        &[result(&req, one("right", "keyboard"), Value::Null)],
    )
    .unwrap();
    wake(&c, &mut h, 3, &[frame(2)]).unwrap();
    let req = requests(&h).last().unwrap().clone();
    wake(
        &c,
        &mut h,
        4,
        &[result(&req, one("a", "controller"), Value::Null)],
    )
    .unwrap();
    wake(&c, &mut h, 5, &[frame(3)]).unwrap();
    let req = requests(&h).last().unwrap().clone();
    wake(
        &c,
        &mut h,
        6,
        &[result(&req, one("left", "pointer"), Value::Null)],
    )
    .unwrap();
    assert_eq!(state(&h).held.len(), 3);

    // A forged stop (observation/backend source) releases nothing.
    let mut forged = event("decision.stop", json!({}));
    forged.source = source("surface", "b");
    let before = h.actions.len();
    wake(&c, &mut h, 7, &[forged]).unwrap();
    assert_eq!(h.actions.len(), before);
    assert_eq!(state(&h).held.len(), 3);

    // One trusted stop wake releases every held input, nothing else.
    wake(&c, &mut h, 8, &[event("decision.stop", json!({}))]).unwrap();
    let released = &h.actions[before..];
    assert_eq!(released.len(), 3);
    assert!(released.iter().all(|a| a["args"]["pressed"] == false));
    let mut caps: Vec<_> = released
        .iter()
        .map(|a| a["capability"].as_str().unwrap())
        .collect();
    caps.sort();
    assert_eq!(caps, ["act.controller", "act.keyboard", "act.pointer"]);
    assert!(state(&h).held.is_empty());

    // Idempotent: a repeated stop and later frames stage no further input.
    let after = h.actions.len();
    wake(
        &c,
        &mut h,
        9,
        &[event("decision.stop", json!({})), frame(4)],
    )
    .unwrap();
    assert_eq!(h.actions.len(), after);
}

// Absent-coglet escalation matrix: every report is staged to the router (which
// owns presence holds); only stuck or help additionally stages attention.request.
#[test]
fn absent_coglet_reports_stage_and_only_stuck_or_help_escalate() {
    let cases = [
        (false, None, None),
        (true, None, Some("no progress")),
        (false, Some("which door?"), Some("which door?")),
        (true, Some("which door?"), Some("which door?")),
    ];
    let c = coglet();
    let mut h = TestHost::default();
    let mut req = start(&c, &mut h);
    let mut attention_seen = 0;
    for (i, (stuck, help, reason)) in cases.iter().enumerate() {
        let n = i as u64;
        let report = json!({"progress":"no progress","stuck":stuck,"help":help});
        let before = h.actions.len();
        wake(
            &c,
            &mut h,
            2 * n + 2,
            &[result(&req, json!([]), report.clone())],
        )
        .unwrap();
        let staged = &h.actions[before..];
        let reports: Vec<_> = staged
            .iter()
            .filter(|a| a["capability"] == "decision.report")
            .collect();
        let attention: Vec<_> = staged
            .iter()
            .filter(|a| a["capability"] == "attention.request")
            .collect();
        assert_eq!(reports.len(), 1, "case {i}");
        assert_eq!(reports[0]["args"], report);
        match reason {
            None => assert!(attention.is_empty(), "case {i} escalated"),
            Some(reason) => {
                attention_seen += 1;
                assert_eq!(attention.len(), 1, "case {i}");
                assert_eq!(
                    attention[0]["args"],
                    json!({"urgency":"high","reason":reason})
                );
                // Escalation is a separate action: the report keeps its own id
                // and stays eligible for the router's hold.
                assert_ne!(attention[0]["id"], reports[0]["id"]);
                assert_ne!(attention[0]["correlation_id"], reports[0]["correlation_id"]);
            }
        }
        wake(&c, &mut h, 2 * n + 3, &[frame(n + 2)]).unwrap();
        req = requests(&h).last().unwrap().clone();
    }
    assert_eq!(attention_seen, 3);
    // A malformed report stages neither a report nor an escalation.
    let before = h.actions.len();
    let bad = json!({"progress":"","stuck":true,"help":"x"});
    wake(&c, &mut h, 20, &[result(&req, json!([]), bad)]).unwrap();
    assert_eq!(h.actions.len(), before);
}
