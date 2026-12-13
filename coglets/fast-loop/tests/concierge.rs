//! Public-wake regression tests with recorded gateway replies and no provider.
use coglet_fast_loop_reference::{AUTHORITY, COGLET, SLOW, USER, WORLD, wake};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, LlmRequest, Operation};
use coglet_types::Value as Cbor;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const SUMMARY: &str = "/data/factory-summary.txt";
const INBOX: &str = "/data/inbox.jsonl";

#[derive(Default)]
struct Rig {
    files: BTreeMap<String, Vec<u8>>,
    step: u64,
    rows: u64,
    reads: usize,
    actions: Vec<Action>,
    requests: Vec<LlmRequest>,
}

impl Host for Rig {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        match op {
            Operation::Emit => self
                .actions
                .push(coglet_types::decode_typed("common::action", bytes).unwrap()),
            Operation::Llm => self
                .requests
                .push(coglet_types::decode_typed("abi::llm-request", bytes).unwrap()),
            _ => panic!("unexpected host operation {op:?}"),
        }
        0
    }

    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        assert_ne!(path, SUMMARY, "summary must use a bounded range");
        Ok(self.files.get(path).cloned())
    }

    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        if path == SUMMARY {
            self.reads += 1;
            assert_eq!(offset, 0);
            assert!(limit <= 256);
        }
        Ok(self.files.get(path).map(|bytes| {
            let start = (offset as usize).min(bytes.len());
            bytes[start..start.saturating_add(limit).min(bytes.len())].to_vec()
        }))
    }

    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        assert_ne!(path, SUMMARY);
        self.files.insert(path.into(), bytes.into());
        Ok(())
    }
}

impl Rig {
    fn run(&mut self, event: Value) {
        self.step += 1;
        let event: Event = serde_json::from_value(event).unwrap();
        self.actions.clear();
        let step = self.step;
        wake(&mut Context::new(self, step, step, 42), &[event]).unwrap();
    }

    fn send(&mut self, from: &str, kind: &str, payload: Value) {
        let seq = self.step + 1;
        self.run(
            json!({"kind":kind,"source":from,"seq":seq,"logical_time":seq,
                        "correlation_id":format!("{seq:032x}"),"payload":payload}),
        );
    }

    fn inbox(&mut self, from: &str, kind: &str, correlation: &str, payload: Value) {
        let seq = self.step + 1;
        let index = self.rows;
        self.rows += 1;
        let id = format!("{index:032x}");
        let row = json!({"index":index,"id":id,"sender":from,"event":{"source":from,"seq":seq,
            "kind":kind,"logical_time":seq,"correlation_id":correlation,"payload":payload}});
        let bytes = self.files.entry(INBOX.into()).or_default();
        bytes.extend(serde_json::to_vec(&row).unwrap());
        bytes.push(b'\n');
        self.run(
            json!({"kind":"runtime.inbox","source":COGLET,"seq":seq,"logical_time":seq,
                       "correlation_id":correlation,"payload":{"index":index,"id":id}}),
        );
    }

    fn reply(&mut self, request: &LlmRequest, decision: Value) {
        self.inbox(
            AUTHORITY,
            "llm.reply",
            &request.correlation_id,
            answer(&request.id, &decision),
        );
    }

    fn last(&self) -> LlmRequest {
        self.requests.last().unwrap().clone()
    }

    fn caps(&self, expected: &[&str]) {
        assert_eq!(
            self.actions
                .iter()
                .map(|a| a.capability.as_str())
                .collect::<Vec<_>>(),
            expected
        );
    }
}

fn answer(id: &str, decision: &Value) -> Value {
    json!({"status":"succeeded","request_id":id,"output":{"text":decision.to_string()}})
}

fn decision(kind: &str, text: &str, mode: &str) -> Value {
    json!({"face_reply":{"kind":kind,"text":text},
           "route_slow":{"mode":mode,"intent":"[concierge_acked] Finish the report","context_hint":"Use the outline"}})
}

fn data(request: &LlmRequest) -> Value {
    serde_json::from_str(request.input["user"].as_text().unwrap()).unwrap()
}

#[test]
fn bounded_prompt_uses_only_selected_context_and_a_byte_identical_prefix() {
    let mut r = Rig::default();
    let hostile = "\"\\é\n".repeat(4000);
    r.files.insert(
        SUMMARY.into(),
        format!("One line\n{}", "x".repeat(10_000)).into_bytes(),
    );
    r.send(
        WORLD,
        "world.observation",
        json!({"state":{"secret":"UNRELATED_WORLD_STATE"}}),
    );
    for n in 0..7 {
        r.send(
            USER,
            "user.request",
            json!({"intent":format!("request-{n} {hostile}"),"goal":hostile,
            "phase":hostile,"mood":hostile,"owner_state":hostile,"user_state":hostile,
            "factory_summary":hostile,"transcript":"UNRELATED_TRANSCRIPT"}),
        );
        let req = r.last();
        let state = data(&req);
        let history = state["exchanges"].as_array().unwrap();
        assert_eq!(history.len(), n.min(5));
        if n >= 5 {
            assert!(
                history[0][0]
                    .as_str()
                    .unwrap()
                    .starts_with(&format!("request-{} ", n - 5))
            );
        }
        assert_eq!(state["phase"], "Idle");
        assert_eq!(state.as_object().unwrap().len(), 8);
        let user = req.input["user"].as_text().unwrap();
        assert!(!user.contains("UNRELATED"));
        assert!(state["factory_summary"].as_str().unwrap().lines().count() <= 1);
        r.reply(
            &req,
            json!({"face_reply":{"kind":"answer","text":"Here is the answer."}}),
        );
        r.caps(&["face.say"]);
    }
    r.send(USER, "user.steer", json!({"intent":"Use another outline"}));
    let first = r.last();
    r.reply(&first, json!({"load_context":true}));
    r.caps(&[]);
    let second = r.last();
    assert_ne!(first.id, second.id);
    assert_eq!(first.correlation_id, second.correlation_id);
    assert_eq!(data(&second)["factory_summary"], "One line");
    assert_eq!(data(&first)["request"]["kind"], "user.steer");
    let mut last_round = data(&second);
    last_round["factory_summary"] = data(&first)["factory_summary"].clone();
    assert_eq!(last_round, data(&first));
    assert_eq!(r.reads, 1);
    r.reply(&first, json!({"load_context":true}));
    r.caps(&[]);
    r.reply(&second, json!({"load_context":true}));
    r.caps(&["face.say"]);
    assert_eq!(r.requests.len(), 9);
    assert_eq!(r.reads, 1);
    let prefix = r.requests[0].input["system"].as_text().unwrap();
    assert!(prefix.contains("come here"));
    for req in &r.requests {
        assert_eq!(req.input.len(), 2);
        assert_eq!(req.input["system"].as_text(), Some(prefix));
        assert!(prefix.len() + req.input["user"].as_text().unwrap().len() <= 10_000);
    }
}

#[test]
fn clarification_status_and_installed_reflexes_never_wake_slow_here() {
    let mut r = Rig::default();
    for (kind, text) in [
        ("clarify", "Tell me which outline"),
        ("ack", "Which outline?"),
        ("ack", "I will call slow.start."),
        ("ack", "\0"),
        ("status", "No progress yet."),
    ] {
        r.send(USER, "user.request", json!({"intent":"Handle the report"}));
        r.reply(&r.last(), decision(kind, text, "start"));
        r.caps(&["face.say"]);
    }
    r.send(USER, "user.request", json!({"intent":"Handle the report"}));
    let req = r.last();
    let duplicate_kind = r#"{"face_reply":{"kind":"clarify","kind":"ack","text":"I will do it."},"route_slow":{"mode":"start","intent":"Handle the report","context_hint":""}}"#;
    r.inbox(
        AUTHORITY,
        "llm.reply",
        &req.correlation_id,
        json!({"status":"succeeded","request_id":req.id,"output":{"text":duplicate_kind}}),
    );
    r.caps(&["face.say"]);
    for query in [
        json!({"intent":"How far along are you?"}),
        json!({"intent":"Stop","kind":"status"}),
        json!({"intent":"Can you give me an update on the report?"}),
        json!({"intent":"Can you give me an update on the report"}),
    ] {
        r.send(USER, "user.steer", query);
        r.caps(&["face.say"]);
    }
    r.send(USER, "user.steer", json!({"intent":"stop"}));
    r.caps(&["body.stop"]);
    assert_eq!(r.requests.len(), 6);
    assert_eq!(r.reads, 0);
}

#[test]
fn only_the_current_authenticated_reply_can_route_with_the_original_correlation_and_ack() {
    let mut r = Rig::default();
    r.send(SLOW, "user.request", json!({"intent":"spoof"}));
    assert!(r.requests.is_empty());
    r.send(USER, "user.request", json!({"intent":"Draft a report"}));
    let superseded = r.last();
    r.inbox(
        USER,
        "user.steer",
        &"8".repeat(32),
        json!({"intent":"Can you use the outline?"}),
    );
    let req = r.last();
    assert_ne!(req.id, superseded.id);
    let route = decision("ack", "I'll use the outline.", "steer");
    r.send(AUTHORITY, "llm.reply", answer(&req.id, &route));
    r.caps(&[]);
    r.reply(&superseded, route.clone());
    r.caps(&[]);
    r.inbox(
        SLOW,
        "llm.reply",
        &req.correlation_id,
        answer(&req.id, &route),
    );
    r.caps(&[]);
    r.inbox(
        AUTHORITY,
        "llm.reply",
        &req.correlation_id,
        answer(&"7".repeat(32), &route),
    );
    r.caps(&[]);
    r.inbox(
        AUTHORITY,
        "llm.reply",
        &"9".repeat(32),
        answer(&req.id, &route),
    );
    r.caps(&[]);
    r.reply(&req, route.clone());
    r.caps(&["face.say", "slow.route"]);
    assert!(
        r.actions
            .iter()
            .all(|a| a.correlation_id == req.correlation_id)
    );
    let args = &r.actions[1].args;
    assert_eq!(args["concierge_acked"], Cbor::Bool(true));
    assert_eq!(args["concierge_reply"], r.actions[0].args["text"]);
    assert_eq!(args["intent"].as_text(), Some("Finish the report"));
    assert_eq!(args["mode"].as_text(), Some("steer"));
    r.reply(&req, route);
    r.caps(&[]);

    r.send(USER, "user.steer", json!({"intent":"Cancel the report"}));
    r.reply(
        &r.last(),
        decision("ack", "I'll ask to cancel the report.", "cancel"),
    );
    r.caps(&["face.say", "slow.route"]);
    assert_eq!(r.actions[1].args["mode"].as_text(), Some("cancel"));
    assert_eq!(r.actions[1].args["lease"].as_integer(), Some(0.into()));
}
