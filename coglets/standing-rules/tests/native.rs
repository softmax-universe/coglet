use coglet_fast_loop::watches::Step;
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_standing_rules::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const ID: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const HUB: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const CORR: &str = "00000000000000000000000000000001";
fn installed() -> Value {
    json!({"coglet":ID,"observer":HUB,"writer":HUB,"gateway":HUB,"route":"fixture",
        "observation_kind":"fixture.state","actions":["fixture.stop","fixture.plan"],
        "writable_verbs":["watch","unwatch","law","unlaw"],
        "watches":[{"name":"edge","expr":{"op":"Read","pointer":"/edge"},"every":1,"epsilon":0}],
        "laws":[{"name":"stop","watch":{"op":"Read","pointer":"/danger"},
            "program":[{"verb":"Act","capability":"fixture.stop","args":{}}],"times":2,"rearm":2,"until":null}]})
}
#[derive(Default)]
struct Sim {
    files: BTreeMap<String, Vec<u8>>,
    calls: Vec<(Operation, Value)>,
    step: u64,
}
impl Host for Sim {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        let schema = match op {
            Operation::Emit => "common::action",
            Operation::Llm => "abi::llm-request",
            Operation::Log => "abi::log-entry",
            _ => panic!(),
        };
        self.calls
            .push((op, coglet_types::decode_typed(schema, bytes).unwrap()));
        0
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).cloned())
    }
    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).map(|bytes| {
            bytes
                .iter()
                .skip(offset as usize)
                .take(limit)
                .copied()
                .collect()
        }))
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(path.into(), bytes.to_vec());
        Ok(())
    }
}
fn event(kind: &str, source: &str, payload: Value) -> Event {
    coglet_types::decode_typed("common::event", &coglet_types::encode("common::event", &coglet_fast_loop::json_to_cbor(&json!({
        "source":source,"kind":kind,"seq":1,"logical_time":1,"correlation_id":CORR,"payload":payload
    })).unwrap()).unwrap()).unwrap()
}
impl Sim {
    fn new(config: Value) -> Self {
        Self {
            files: BTreeMap::from([(INSTALL.into(), serde_json::to_vec(&config).unwrap())]),
            ..Self::default()
        }
    }
    fn wake(&mut self, events: &[Event]) -> Result<(), HostError> {
        let before = self.files.clone();
        let calls = self.calls.len();
        self.step += 1;
        let step = self.step;
        let result = wake(&mut Context::new(self, step, step, 42), events);
        if result.is_err() {
            self.files = before;
            self.calls.truncate(calls);
        }
        result
    }
    fn tick(&mut self, danger: bool, edge: bool) {
        self.wake(&[event(
            "fixture.state",
            HUB,
            json!({"danger":danger,"edge":edge}),
        )])
        .unwrap();
    }
    fn count(&self, op: Operation) -> usize {
        self.calls.iter().filter(|(kind, _)| *kind == op).count()
    }
    fn change(&mut self, sender: &str, payload: Value) {
        let bytes = self.files.entry(INBOX.into()).or_default();
        let index = bytes.iter().filter(|byte| **byte == b'\n').count();
        let id = format!("{:032x}", index + 10);
        bytes.extend(serde_json::to_vec(&json!({"index":index,"id":id,"sender":sender,
            "event":{"source":sender,"kind":CHANGE,"seq":1,"logical_time":1,"correlation_id":CORR,"payload":payload}})).unwrap());
        bytes.push(b'\n');
        self.wake(&[event("runtime.inbox", ID, json!({"index":index,"id":id}))])
            .unwrap();
    }
}
fn reply(sim: &mut Sim, output: Value) {
    let request = sim
        .calls
        .iter()
        .find(|(op, _)| *op == Operation::Llm)
        .unwrap()
        .1
        .clone();
    let id = "0000000000000000000000000000000a";
    let row = json!({"index":0,"id":id,"sender":HUB,"event":{"source":HUB,"kind":"llm.reply","seq":1,"logical_time":1,"correlation_id":request["correlation_id"],"payload":{"request_id":request["id"],"status":"succeeded","output":output}}});
    let mut bytes = serde_json::to_vec(&row).unwrap();
    bytes.push(b'\n');
    sim.files.insert(INBOX.into(), bytes);
    sim.wake(&[event("runtime.inbox", ID, json!({"index":0,"id":id}))])
        .unwrap();
    sim.tick(false, true);
}
#[test]
fn watch_text_reply_executes_only_installed_action() {
    for wrapped in [false, true] {
        let mut sim = Sim::new(installed());
        sim.tick(false, true);
        let step = json!({"verb":"Act","capability":"fixture.plan","args":{"part":3}});
        let output = if wrapped {
            json!({"text":step.to_string(),"input_tokens":1,"output_tokens":1})
        } else {
            step
        };
        reply(&mut sim, output);
        assert_eq!(sim.count(Operation::Emit), 1);
        assert!(sim.calls.iter().any(|(op, v)| *op == Operation::Emit
            && v["capability"] == "fixture.plan"
            && v["args"]["part"] == 3));
        sim.tick(false, true);
        assert_eq!(sim.count(Operation::Emit), 1);
    }
}
#[test]
fn malformed_or_uninstalled_text_plan_emits_no_action() {
    for text in [
        "not JSON".to_string(),
        "{}".into(),
        "[]".into(),
        "```json\n{}\n```".into(),
        " ".repeat(8193),
        json!({"verb":"Act","capability":"invented.grant","args":{}}).to_string(),
        json!({"verb":"Unlaw","name":"stop"}).to_string(),
        json!({"verb":"Act","capability":"fixture.plan","args":{"x":"x".repeat(4097)}}).to_string(),
        json!({"verb":"Act","capability":"fixture.plan","args":{},"extra":true}).to_string(),
    ] {
        let mut sim = Sim::new(installed());
        sim.tick(false, true);
        reply(&mut sim, json!({"text":text}));
        assert_eq!(sim.count(Operation::Emit), 0);
        let state: Value = serde_json::from_slice(&sim.files[STATE]).unwrap();
        assert_eq!(state["stats"]["plans_rejected"], 1);
    }
}
#[test]
fn pinned_law_emits_without_llm_and_blocks_plan_action() {
    let mut sim = Sim::new(installed());
    let mut state = coglet_fast_loop::State::<Step>::default();
    state.plan = Some(
        serde_json::from_value(json!({"verb":"Act","capability":"fixture.plan","args":{}}))
            .unwrap(),
    );
    sim.files
        .insert(STATE.into(), serde_json::to_vec(&state).unwrap());
    sim.tick(true, true);
    assert_eq!(sim.count(Operation::Llm), 0);
    assert_eq!(sim.count(Operation::Emit), 1);
    assert_eq!(
        sim.calls
            .iter()
            .find(|(op, _)| *op == Operation::Emit)
            .unwrap()
            .1["capability"],
        "fixture.stop"
    );
    sim.tick(false, false);
    assert!(
        sim.calls
            .iter()
            .any(|(op, value)| *op == Operation::Emit && value["capability"] == "fixture.plan")
    );
}
#[test]
fn watch_edge_stages_once_with_recorded_reason() {
    let mut sim = Sim::new(installed());
    for edge in [false, true, true, true] {
        sim.tick(false, edge);
    }
    assert_eq!(sim.count(Operation::Llm), 1);
    let request = &sim
        .calls
        .iter()
        .find(|(op, _)| *op == Operation::Llm)
        .unwrap()
        .1;
    assert_eq!(request["capability"], "llm.complete");
    assert!(
        request["input"]["prompt"]
            .as_str()
            .unwrap()
            .contains("watch:edge")
    );
    assert!(sim.calls.iter().any(|(op, value)| *op == Operation::Log
        && value["fields"]["reason"] == "watch:edge"
        && value["fields"]["request_id"] == request["id"]));
}
#[test]
fn inbox_cannot_remove_or_shadow_pinned_rule() {
    let config = installed();
    let mut sim = Sim::new(config.clone());
    for payload in [
        json!({"verb":"Unlaw","name":"stop"}),
        json!({"verb":"Law","law":config["laws"][0]}),
        json!({"verb":"Unwatch","name":"edge"}),
        json!({"verb":"Watch","watch":config["watches"][0]}),
        json!({"verb":"Watch","watch":{"name":"stop","expr":{"op":"Literal","value":false},"every":1,"epsilon":0}}),
    ] {
        sim.change(HUB, payload);
    }
    sim.tick(true, true);
    assert_eq!(sim.count(Operation::Emit), 1);
    let state: Value = serde_json::from_slice(&sim.files[RULE_STATE]).unwrap();
    assert_eq!(state["watches"], json!({}));
    assert_eq!(state["laws"], json!({}));
}
#[test]
fn times_rearm_and_pending_program_survive_fresh_instances() {
    let mut config = installed();
    config["laws"][0]["program"] = json!([{"verb":"Act","capability":"fixture.stop","args":{"part":1}}, {"verb":"Act","capability":"fixture.stop","args":{"part":2}}]);
    let mut sim = Sim::new(config);
    for danger in [
        true, false, true, false, false, true, true, false, false, true,
    ] {
        sim.tick(danger, false);
        let files = sim.files.clone();
        sim = Sim {
            files,
            calls: sim.calls,
            step: sim.step,
        };
    }
    assert_eq!(sim.count(Operation::Emit), 4);
    let parts: Vec<_> = sim
        .calls
        .iter()
        .filter(|(op, _)| *op == Operation::Emit)
        .map(|(_, value)| value["args"]["part"].clone())
        .collect();
    assert_eq!(parts, vec![json!(1), json!(2), json!(1), json!(2)]);
}
#[test]
fn writable_steps_require_installed_sender_verb_and_action_binding() {
    let mut sim = Sim::new(installed());
    let watch = json!({"verb":"Watch","watch":{"name":"new","expr":{"op":"Literal","value":true},"every":1,"epsilon":0}});
    sim.change(ID, watch.clone());
    assert_eq!(
        serde_json::from_slice::<Value>(&sim.files[RULE_STATE]).unwrap()["watches"],
        json!({})
    );
    sim.change(HUB, watch);
    let mut law = installed()["laws"][0].clone();
    law["name"] = json!("bad");
    law["program"][0]["capability"] = json!("invented.grant");
    sim.change(HUB, json!({"verb":"Law","law":law}));
    sim.change(
        HUB,
        json!({"verb":"Act","capability":"fixture.stop","args":{}}),
    );
    assert_eq!(sim.count(Operation::Emit), 0);
    let state: Value = serde_json::from_slice(&sim.files[RULE_STATE]).unwrap();
    assert!(state["watches"]["new"].is_object());
    assert_eq!(state["laws"], json!({}));
    let driver: Installed = serde_json::from_value(installed()).unwrap();
    use coglet_fast_loop::Controller;
    assert!(
        driver
            .driver()
            .controller
            .parse_plan(&json!({"verb":"Act","capability":"invented.grant","args":{}}))
            .is_none()
    );
}
#[test]
fn oversized_install_and_forged_wake_fail_closed() {
    let mut sim = Sim::new(installed());
    assert_eq!(
        sim.wake(&[event("runtime.inbox", HUB, json!({"index":0,"id":CORR}))]),
        Err(HostError::PermissionDenied)
    );
    sim.files.insert(INSTALL.into(), vec![b' '; 65537]);
    assert_eq!(sim.wake(&[]), Err(HostError::ResourceExhausted));
    assert!(sim.calls.is_empty());
}

#[test]
fn manifest_example_and_ungranted_verb_and_replay() {
    let manifest: Value = serde_json::from_str(include_str!("../manifest.json")).unwrap();
    coglet_types::encode(
        "abi::manifest",
        &coglet_fast_loop::json_to_cbor(&manifest).unwrap(),
    )
    .unwrap();
    let mut config: Value =
        serde_json::from_str(include_str!("../installed.example.json")).unwrap();
    config["writable_verbs"] = json!([]);
    let mut sim = Sim::new(config);
    sim.change(HUB, json!({"verb":"Watch","watch":{"name":"new","expr":{"op":"Literal","value":true},"every":1,"epsilon":0}}));
    assert_eq!(
        serde_json::from_slice::<Value>(&sim.files[RULE_STATE]).unwrap()["watches"],
        json!({})
    );
    let count = sim.calls.len();
    sim.wake(&[event(
        "runtime.inbox",
        ID,
        json!({"index":0,"id":"0000000000000000000000000000000a"}),
    )])
    .unwrap();
    assert_eq!(sim.calls.len(), count);
    sim.tick(true, false);
    assert_eq!(sim.count(Operation::Emit), 1);
}

#[test]
fn persisted_law_cannot_retain_removed_action_binding() {
    let mut sim = Sim::new(installed());
    let mut law = installed()["laws"][0].clone();
    law["name"] = json!("writable");
    sim.change(HUB, json!({"verb":"Law","law":law}));
    let mut config = installed();
    config["actions"] = json!(["fixture.plan"]);
    config["laws"] = json!([]);
    sim.files
        .insert(INSTALL.into(), serde_json::to_vec(&config).unwrap());
    assert_eq!(
        sim.wake(&[event(
            "fixture.state",
            HUB,
            json!({"danger":true,"edge":true})
        )]),
        Err(HostError::PermissionDenied)
    );
    assert_eq!(sim.count(Operation::Emit), 0);
}

#[test]
fn malformed_inbox_and_foreign_observation_never_stage_effects() {
    let mut sim = Sim::new(installed());
    sim.wake(&[event(
        "fixture.state",
        ID,
        json!({"danger":true,"edge":true}),
    )])
    .unwrap();
    assert_eq!(sim.count(Operation::Emit), 0);
    assert_eq!(sim.count(Operation::Llm), 0);
    let id = "0000000000000000000000000000000a";
    let row = json!({"index":0,"id":id,"sender":HUB,"event":{"source":ID,"kind":CHANGE,"seq":1,"logical_time":1,"correlation_id":CORR,"payload":{"verb":"Unlaw","name":"stop"}}});
    let mut bytes = serde_json::to_vec(&row).unwrap();
    bytes.push(b'\n');
    sim.files.insert(INBOX.into(), bytes);
    assert_eq!(
        sim.wake(&[event("runtime.inbox", ID, json!({"index":0,"id":id}))]),
        Err(HostError::InvalidArgument)
    );
    sim.files.insert(INBOX.into(), vec![b' '; 1024 * 1024 + 1]);
    assert_eq!(
        sim.wake(&[event("runtime.inbox", ID, json!({"index":0,"id":id}))]),
        Err(HostError::ResourceExhausted)
    );
    assert!(sim.calls.is_empty());
}
