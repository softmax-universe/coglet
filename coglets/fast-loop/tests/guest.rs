//! Host-side policy tests for the shadow-turn guest (component proof only: the compiled
//! wasm guest is exercised by `crates/coglet-runtime/tests/shadow_turn.rs`).
use coglet_fast_loop::State;
use coglet_fast_loop_guest::{GuestConfig, Reply, shadow_loop};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_memory::Record;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const COGLET: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const ROUTER: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const STRANGER: &str = "hub:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const UTTERANCE: &str = "0123456789abcdef0123456789abcdef";
const STATE: &str = "/data/fast-loop.json";

fn config() -> GuestConfig {
    serde_json::from_value(json!({"coglet":COGLET,"router":ROUTER,"route":"small",
        "permitted_devices":["device-a"]}))
    .unwrap()
}
fn memory() -> Vec<Record> {
    vec![
        Record {
            id: "m1".into(),
            text: "synthetic note: the probe garden gate sticks".into(),
        },
        Record {
            id: "m2".into(),
            text: "unrelated".into(),
        },
    ]
}
fn turn(device: &str, speaker_device: &str, speaker_utterance: &str, text: &str) -> Value {
    json!({"client_turn_id":"turn-1","utterance":UTTERANCE,"device_id":device,
        "speaker":{"reference":"ref-1","person_id":"person-1","utterance":speaker_utterance,
            "device_id":speaker_device},
        "heard_user":{"text":text,"end_ms":10,"alignment":[]},"heard_reply":null,
        "timing":{"clock_epoch":UTTERANCE,"mono_start_us":1,"mono_end_us":2,
            "wall_start_ms":3,"wall_end_ms":4}})
}

#[derive(Default)]
struct Sim {
    files: BTreeMap<String, Vec<u8>>,
    llm: Vec<Vec<u8>>,
    emits: usize,
}
impl Host for Sim {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        match op {
            Operation::Llm => self.llm.push(bytes.to_vec()),
            Operation::Emit => self.emits += 1,
            _ => {}
        }
        0
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).cloned())
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(path.into(), bytes.to_vec());
        Ok(())
    }
}
fn line(index: u64, kind: &str, sender: &str, payload: Value) -> Vec<u8> {
    let event = json!({"source":sender,"kind":kind,"seq":index + 1,"logical_time":1,
        "payload":payload,"correlation_id":UTTERANCE});
    let row = json!({"event":event,"id":format!("{:032x}", 0x3000 + index),"index":index,"sender":sender});
    let mut out = serde_json::to_vec(&row).unwrap();
    out.push(b'\n');
    out
}
fn wake_event(index: u64) -> Event {
    let value = json!({"source":COGLET,"kind":"runtime.inbox","seq":index + 100,"logical_time":1,
        "payload":{"index":index,"id":format!("{:032x}", 0x3000 + index)},
        "correlation_id":format!("{:032x}", 0x3000 + index)});
    coglet_types::decode_typed::<Event>(
        "common::event",
        &coglet_types::encode_typed("common::event", &value).unwrap(),
    )
    .unwrap()
}
fn step(sim: &mut Sim, index: u64) {
    let fl = shadow_loop(config(), memory());
    let mut host = Sim {
        files: sim.files.clone(),
        ..Sim::default()
    };
    let mut ctx = Context::new(&mut host, index, 1, 9);
    fl.wake(&mut ctx, &[wake_event(index)]).unwrap();
    sim.files = host.files;
    sim.llm.extend(host.llm);
    sim.emits += host.emits;
}
fn state(sim: &Sim) -> State<Reply> {
    serde_json::from_slice(&sim.files[STATE]).unwrap()
}
fn deliver(sim: &mut Sim, lines: Vec<Vec<u8>>) {
    sim.files.insert("/data/inbox.jsonl".into(), lines.concat());
}

#[test]
fn turn_queries_memory_requests_one_completion_and_keeps_the_reply_as_shadow_data() {
    let mut sim = Sim::default();
    let first = line(
        0,
        "babybear.transcript_turn",
        ROUTER,
        turn(
            "device-a",
            "device-a",
            UTTERANCE,
            "Why does the garden gate stick?",
        ),
    );
    deliver(&mut sim, vec![first.clone()]);
    step(&mut sim, 0);
    assert_eq!(sim.llm.len(), 1);
    let request: Value = coglet_types::decode_typed("abi::llm-request", &sim.llm[0]).unwrap();
    let prompt = request["input"]["prompt"].as_str().unwrap();
    assert!(prompt.contains("memory: synthetic note: the probe garden gate sticks"));
    assert!(!prompt.contains("unrelated"));
    assert_eq!(request["correlation_id"], UTTERANCE);
    assert_eq!(request["capability"], "llm.complete");
    assert_eq!(request["model"], "small");

    let id = state(&sim).pending.unwrap().request_id;
    let reply = line(
        1,
        "llm.reply",
        ROUTER,
        json!({"request_id":id,"status":"succeeded",
            "output":{"text":"{\"text\":\"Try oiling it.\",\"expression\":\"happy\"}"}}),
    );
    deliver(&mut sim, vec![first, reply]);
    step(&mut sim, 1);
    let state = state(&sim);
    assert_eq!(
        state.plan,
        Some(Reply {
            text: "Try oiling it.".into(),
            expression: "happy".into()
        })
    );
    assert_eq!(sim.emits, 0, "shadow never emits an action");
    assert_eq!(sim.llm.len(), 1);
}

#[test]
fn unknown_authority_fails_closed_without_a_provider_request() {
    let cases = [
        (
            "unpermitted device",
            ROUTER,
            turn("device-b", "device-b", UTTERANCE, "hello there"),
        ),
        (
            "speaker bound to another device",
            ROUTER,
            turn("device-a", "device-b", UTTERANCE, "hello there"),
        ),
        (
            "speaker bound to another utterance",
            ROUTER,
            turn("device-a", "device-a", &"f".repeat(32), "hello there"),
        ),
        (
            "empty heard text",
            ROUTER,
            turn("device-a", "device-a", UTTERANCE, ""),
        ),
        (
            "unpinned sender",
            STRANGER,
            turn("device-a", "device-a", UTTERANCE, "hello there"),
        ),
    ];
    for (name, sender, payload) in cases {
        let mut sim = Sim::default();
        deliver(
            &mut sim,
            vec![line(0, "babybear.transcript_turn", sender, payload)],
        );
        step(&mut sim, 0);
        assert!(sim.llm.is_empty(), "{name}: no provider request");
        let stats = state(&sim).stats;
        assert_eq!(stats.ticks, 0, "{name}");
        assert_eq!(stats.plan_requests, 0, "{name}");
    }
}

#[test]
fn reply_outside_the_closed_shape_is_rejected_not_trusted() {
    for bad in [
        "not json",
        "{\"text\":\"\",\"expression\":\"happy\"}",
        "{\"text\":\"x\",\"expression\":\"furious\"}",
        "{\"text\":\"x\",\"expression\":\"happy\",\"extra\":1}",
    ] {
        let mut sim = Sim::default();
        let first = line(
            0,
            "babybear.transcript_turn",
            ROUTER,
            turn("device-a", "device-a", UTTERANCE, "hello there"),
        );
        deliver(&mut sim, vec![first.clone()]);
        step(&mut sim, 0);
        let id = state(&sim).pending.unwrap().request_id;
        let reply = line(
            1,
            "llm.reply",
            ROUTER,
            json!({"request_id":id,"status":"succeeded","output":{"text":bad}}),
        );
        deliver(&mut sim, vec![first, reply]);
        step(&mut sim, 1);
        let state = state(&sim);
        assert!(state.plan.is_none(), "{bad}");
        assert_eq!(state.stats.plans_rejected, 1, "{bad}");
    }
}
