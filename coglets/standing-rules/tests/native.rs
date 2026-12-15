use coglet_fast_loop::Budget;
use coglet_fast_loop::watches::{EvalError, Kernels, Step};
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
fn spatial_install() -> Value {
    let mut config = installed();
    config["kernels"] = json!(["distanceSquared", "isNear", "isApproaching"]);
    config["watches"] = json!([]);
    config["laws"][0]["watch"] = json!({"op":"Call","name":"isNear","args":[
        {"op":"Read","pointer":"/a"},{"op":"Read","pointer":"/b"},
        {"op":"Literal","value":5}]});
    config["laws"][0]["times"] = json!(1);
    config
}
#[test]
fn installed_nearness_law_emits_with_zero_llm_calls() {
    let mut sim = Sim::new(spatial_install());
    sim.observe(json!({"a":[0,0,0],"b":[3,4,0]}));
    sim.observe(json!({"a":[0,0,0],"b":[3,4,0]}));
    assert_eq!(sim.count(Operation::Emit), 1);
    assert_eq!(sim.count(Operation::Llm), 0);
}
fn approach_install() -> Value {
    let mut c = spatial_install();
    c["laws"] = json!([]);
    c["watches"] = json!([{"name":"approach","every":1,"epsilon":0,
        "expr":{"op":"Call","name":"isApproaching","args":[
            {"op":"Read","pointer":"/a"},{"op":"Read","pointer":"/b"},
            {"op":"Read","pointer":"/old_a"},{"op":"Read","pointer":"/old_b"}]}}]);
    c
}
#[test]
fn approach_watch_fires_once_from_recorded_observations() {
    let mut sim = Sim::new(approach_install());
    for x in [10, 9, 8, 7] {
        sim.observe(json!({"a":[0,0,0],"b":[x,0,0],"old_a":[0,0,0],"old_b":[10,0,0]}));
    }
    assert_eq!(sim.count(Operation::Llm), 1);
    assert_eq!(sim.count(Operation::Emit), 0);
    assert!(
        sim.calls
            .iter()
            .any(|(op, v)| *op == Operation::Log && v.to_string().contains("watch:approach"))
    );
}
#[test]
fn uninstalled_relation_fails_closed() {
    for names in [json!([]), json!(["distanceSquared"])] {
        let mut c = spatial_install();
        c["kernels"] = names;
        let k: Installed = serde_json::from_value(c.clone()).unwrap();
        assert_eq!(
            k.driver()
                .kernels
                .call("isNear", &[], &mut Budget::new(100)),
            Err(EvalError::MissingKernel("isNear".into()))
        );
        let mut sim = Sim::new(c);
        sim.observe(json!({"a":[0,0,0],"b":[0,0,0]}));
        assert_eq!(sim.count(Operation::Emit), 0);
        assert_eq!(sim.count(Operation::Llm), 0);
    }
    for names in [json!(["invented"]), json!(["isNear", "isNear"])] {
        let mut c = spatial_install();
        c["kernels"] = names;
        assert_eq!(Sim::new(c).wake(&[]), Err(HostError::InvalidArgument));
    }
}
#[test]
fn coordinate_overflow_and_invalid_shapes_emit_nothing() {
    for (a, b, radius) in [
        (json!([i64::MIN, 0, 0]), json!([1, 0, 0]), json!(5)),
        (json!([3037000500i64, 0, 0]), json!([0, 0, 0]), json!(5)),
        (
            json!([2147483648i64, 2147483648i64, 0]),
            json!([0, 0, 0]),
            json!(5),
        ),
        (json!([0, 0, 0]), json!([0, 0, 0]), json!(i64::MAX)),
        (json!([0, 0, 0]), json!([0, 0, 0]), json!(-1)),
        (json!([0, 0]), json!([0, 0, 0]), json!(5)),
        (json!({"x":0,"y":0,"z":0}), json!([0, 0, 0]), json!(5)),
        (json!(["0", 0, 0]), json!([0, 0, 0]), json!(5)),
        (json!([u64::MAX, 0, 0]), json!([0, 0, 0]), json!(5)),
    ] {
        let mut c = spatial_install();
        c["laws"][0]["watch"]["args"][2]["value"] = radius;
        let mut sim = Sim::new(c);
        sim.observe(json!({"a":a,"b":b}));
        assert_eq!(sim.count(Operation::Emit), 0);
        assert_eq!(sim.count(Operation::Llm), 0);
    }
}
#[test]
fn relation_work_is_charged_before_evaluation() {
    let k: Installed = serde_json::from_value(spatial_install()).unwrap();
    let k = k.driver().kernels;
    for (name, args, expected) in [
        (
            "distanceSquared",
            vec![json!([0, 0, 0]), json!([3, 4, 0])],
            json!(25),
        ),
        (
            "isNear",
            vec![json!([0, 0, 0]), json!([3, 4, 0]), json!(5)],
            json!(true),
        ),
        (
            "isApproaching",
            vec![
                json!([0, 0, 0]),
                json!([3, 4, 0]),
                json!([0, 0, 0]),
                json!([6, 8, 0]),
            ],
            json!(true),
        ),
    ] {
        let mut b = Budget::new(66);
        assert_eq!(k.call(name, &args, &mut b), Err(EvalError::Exhausted));
        assert_eq!(b.used(), 3);
        let mut b = Budget::new(67);
        assert_eq!(k.call(name, &args, &mut b), Ok(expected));
        assert_eq!(b.used(), 67);
        let mut b = Budget::new(66);
        assert_eq!(
            k.call(name, &[json!(null)], &mut b),
            Err(EvalError::Exhausted)
        );
        assert_eq!(
            k.call(name, &[json!(null)], &mut Budget::new(67)),
            Err(EvalError::Invalid)
        );
    }
    assert_eq!(
        k.call("invented", &[], &mut Budget::new(67)),
        Err(EvalError::MissingKernel("invented".into()))
    );
}
#[test]
fn fresh_instance_replay_preserves_rule_state_and_effects() {
    let trace = [
        json!({"a":[0,0,0],"b":[10,0,0]}),
        json!({"a":[0,0,0],"b":[3,4,0]}),
        json!({"a":[0,0,0],"b":[0,0,0]}),
    ];
    let mut continuous = Sim::new(spatial_install());
    let mut fresh = Sim::new(spatial_install());
    for observation in trace {
        continuous.observe(observation.clone());
        let mut next = Sim {
            files: fresh.files.clone(),
            step: fresh.step,
            ..Sim::default()
        };
        let before = continuous.calls.len();
        next.observe(observation);
        assert_eq!(next.files, continuous.files);
        assert_eq!(
            next.calls,
            continuous.calls[before - next.calls.len()..before]
        );
        fresh = next;
    }
    assert_eq!(continuous.count(Operation::Emit), 1);
    assert_eq!(continuous.count(Operation::Llm), 0);
}
#[test]
fn legacy_install_without_kernel_configuration_retains_behavior() {
    let mut old = Sim::new(installed());
    let mut c = installed();
    c["kernels"] = json!([]);
    let mut explicit = Sim::new(c);
    for (danger, edge) in [(false, false), (true, false), (true, true)] {
        old.tick(danger, edge);
        explicit.tick(danger, edge);
        assert_eq!(old.files[STATE], explicit.files[STATE]);
        assert_eq!(old.files[RULE_STATE], explicit.files[RULE_STATE]);
        assert_eq!(old.calls, explicit.calls);
    }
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
        self.observe(json!({"danger":danger,"edge":edge}));
    }
    fn observe(&mut self, payload: Value) {
        self.wake(&[event("fixture.state", HUB, payload)]).unwrap();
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
