//! Public-wake regression tests with recorded gateway replies and no provider.
use coglet_fast_loop_reference::{AUTHORITY, COGLET, SLOW, USER, wake};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, LlmRequest, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const SUMMARY: &str = "/data/factory-summary.txt";
const INBOX: &str = "/data/inbox.jsonl";

#[derive(Default)]
struct Rig<'a> {
    runtime: Option<&'a mut coglet_runtime::StepHost>,
    files: BTreeMap<String, Vec<u8>>,
    step: u64,
    rows: u64,
    reads: usize,
    actions: Vec<Action>,
    requests: Vec<LlmRequest>,
    timers: Vec<Value>,
    now: Option<u64>,
    hedge_ms: Option<u64>,
}

impl Host for Rig<'_> {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        if let Some(host) = &mut self.runtime {
            let name = match op {
                Operation::Emit => "emit",
                Operation::Llm => "llm",
                Operation::Timer => "timer",
                _ => unreachable!(),
            };
            return host.import(name, bytes).unwrap();
        }
        match op {
            Operation::Emit => self
                .actions
                .push(coglet_types::decode_typed("common::action", bytes).unwrap()),
            Operation::Llm => self
                .requests
                .push(coglet_types::decode_typed("abi::llm-request", bytes).unwrap()),
            Operation::Timer => self
                .timers
                .push(coglet_types::decode_typed("abi::timer-request", bytes).unwrap()),
            _ => panic!("unexpected host operation {op:?}"),
        }
        0
    }

    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        assert!(
            path != SUMMARY || self.runtime.is_some(),
            "summary must use a bounded range"
        );
        Ok(match &self.runtime {
            Some(host) => host
                .files
                .files()
                .get(path)
                .map(|raw| hex::decode(raw).unwrap()),
            None => self.files.get(path).cloned(),
        })
    }

    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        if path == SUMMARY && self.runtime.is_none() {
            self.reads += 1;
            assert_eq!(offset, 0);
            assert!(limit <= 256);
        }
        let bytes = if path == SUMMARY {
            self.files.get(path).cloned()
        } else {
            self.read_file(path)?
        };
        Ok(bytes.map(|bytes| {
            let start = (offset as usize).min(bytes.len());
            bytes[start..start.saturating_add(limit).min(bytes.len())].to_vec()
        }))
    }

    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        assert_ne!(path, SUMMARY);
        if let Some(host) = &mut self.runtime {
            return host
                .guest_write(path, bytes)
                .map_err(|_| HostError::InvalidArgument);
        }
        self.files.insert(path.into(), bytes.into());
        Ok(())
    }
}

impl Rig<'_> {
    fn run(&mut self, event: Value) {
        self.step += 1;
        let event: Event = serde_json::from_value(event).unwrap();
        self.actions.clear();
        let step = self.step;
        let now = self.now.unwrap_or(step);
        let mut driver = coglet_fast_loop_reference::live_driver();
        if let Some(ms) = self.hedge_ms {
            driver.0.fast_hedge_ms = ms;
        }
        driver
            .wake(&mut Context::new(self, step, now, 42), &[event])
            .unwrap();
    }

    fn send(&mut self, from: &str, kind: &str, payload: Value) {
        let seq = self.step + 1;
        self.run(
            json!({"kind":kind,"source":from,"seq":seq,"logical_time":seq,
            "correlation_id":format!("{seq:032x}"),"payload":payload}),
        );
    }

    fn request(&mut self, intent: &str) -> LlmRequest {
        self.send(USER, "user.request", json!({"intent":intent}));
        self.last()
    }

    fn append(&mut self, from: &str, kind: &str, correlation: &str, payload: Value) -> Value {
        let seq = self.step + 1;
        let index = self.rows;
        self.rows += 1;
        let id = format!("{index:032x}");
        let row = json!({"index":index,"id":id,"sender":from,"event":{"source":from,"seq":seq,
            "kind":kind,"logical_time":seq,"correlation_id":correlation,"payload":payload}});
        let bytes = self.files.entry(INBOX.into()).or_default();
        bytes.extend(serde_json::to_vec(&row).unwrap());
        bytes.push(b'\n');
        json!({"kind":"runtime.inbox","source":COGLET,"seq":seq,"logical_time":seq,
               "correlation_id":correlation,"payload":{"index":index,"id":id}})
    }

    fn inbox(&mut self, from: &str, kind: &str, correlation: &str, payload: Value) {
        let wake = self.append(from, kind, correlation, payload);
        self.run(wake);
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
        assert_eq!(state["phase"], "Idle");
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
    let mut last_round = data(&second);
    last_round["factory_summary"] = data(&first)["factory_summary"].clone();
    assert_eq!(last_round, data(&first));
    r.reply(&second, json!({"load_context":true}));
    r.caps(&[]);
    r.now = Some(2_000_000);
    r.send(COGLET, "runtime.timer", json!({"id":second.id}));
    r.reply(&r.last(), json!({"load_context":true}));
    r.caps(&["face.say"]);
    assert_eq!(r.reads, 1);
    assert_eq!(r.requests.len(), 10);
    let prefix = r.requests[0].input["system"].as_text().unwrap();
    assert!(prefix.contains(r#""stop""#));
    for (index, req) in r.requests.iter().enumerate() {
        assert_eq!(req.input.len(), 3);
        assert_eq!(req.input["asked_again"].as_bool(), Some(index >= 5));
        assert_eq!(req.input["system"].as_text(), Some(prefix));
        assert!(prefix.len() + req.input["user"].as_text().unwrap().len() <= 10_000);
    }
}

#[test]
fn run_aligned_compaction_applies_only_to_a_cold_matching_prefix() {
    const FILE: &str = "/data/concierge-compaction.json";
    // The next request's data and the stored history, after `turns` exchanges.
    let next = |turns: usize, file: Option<Vec<u8>>| {
        let mut r = Rig::default();
        for n in 0..turns {
            let request = r.request(&format!("Explain part {n} of the report"));
            r.reply(
                &request,
                json!({"face_reply":{"kind":"answer",
                    "text":format!("Here is a plain and fairly long answer about part {n}.")}}),
            );
        }
        if let Some(file) = file {
            r.files.insert(FILE.into(), file);
        }
        let request = r.request("Explain the rest of the report");
        let stored: Value = serde_json::from_slice(&r.files["/data/concierge.json"]).unwrap();
        (request, stored["exchanges"].clone())
    };
    let (plain, history) = next(3, None);
    let covered = json!([history[0], history[1]]);
    // Three exchanges take two wakes each, so the next request is at time 7.
    let result = json!({"version":1,"covered":covered,"summary":"Parts 0 and 1 are explained.",
                        "cold_at_us":7});
    let bytes = |v: &Value| Some(v.to_string().into_bytes());

    let (compacted, stored) = next(3, bytes(&result));
    assert_eq!(stored, history);
    assert_eq!(compacted.input["system"], plain.input["system"]);
    let mut expected = data(&plain);
    expected["exchanges"] = json!([history[2]]);
    expected["exchange_summary"] = result["summary"].clone();
    assert_eq!(data(&compacted), expected);

    let with = |key: &str, value: Value| {
        let mut changed = result.clone();
        changed[key] = value;
        bytes(&changed)
    };
    let mut oversize = result.to_string().into_bytes();
    oversize.resize(8 * 1024 + 1, b' ');
    for refused in [
        with("cold_at_us", json!(8)),
        with("version", json!(2)),
        with("covered", json!([])),
        with("covered", json!([history[1]])),
        with("covered", json!([history[0], [history[1][0], "Other."]])),
        with("covered", history.clone()),
        with("summary", json!("  ")),
        with("summary", json!("x".repeat(513))),
        // Valid, but longer than the exchanges it would replace.
        with("summary", json!("x".repeat(512))),
        with("extra", json!(true)),
        Some(oversize),
        Some(b"not json".to_vec()),
    ] {
        let (request, stored) = next(3, refused);
        assert_eq!(request.input, plain.input);
        assert_eq!(stored, history);
    }

    // Stale: the five-exchange window has dropped the oldest covered run.
    let stale = with("cold_at_us", json!(0));
    assert_eq!(next(6, stale).0.input, next(6, None).0.input);
}

#[test]
fn only_the_current_authenticated_reply_can_route_with_the_original_correlation_and_ack() {
    let mut r = Rig::default();
    r.send(SLOW, "user.request", json!({"intent":"spoof"}));
    assert!(r.requests.is_empty());
    let superseded = r.request("Draft a report");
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
    for (sender, correlation, id) in [
        (SLOW, req.correlation_id.as_str(), req.id.as_str()),
        (AUTHORITY, req.correlation_id.as_str(), &"7".repeat(32)),
        (AUTHORITY, &"9".repeat(32), req.id.as_str()),
    ] {
        r.inbox(sender, "llm.reply", correlation, answer(id, &route));
        r.caps(&[]);
    }
    r.reply(&req, route.clone());
    r.caps(&["face.say", "slow.route"]);
    assert_eq!(r.actions[1].correlation_id, req.correlation_id);
    assert_eq!(r.actions[1].args["mode"].as_text(), Some("steer"));
    r.reply(&req, route);
    r.caps(&[]);
    for (kind, text) in [
        ("clarify", "Which outline?"),
        ("ack", "Which outline?"),
        ("ack", "I will call slow.start."),
        ("ack", "\0"),
        ("status", "No progress yet."),
    ] {
        let request = r.request("Handle the report");
        r.reply(&request, decision(kind, text, "start"));
        if r.actions.is_empty() {
            r.now = Some(r.now.unwrap_or(r.step) + 1_500_000);
            r.send(COGLET, "runtime.timer", json!({"id":request.id}));
            r.reply(&r.last(), decision(kind, text, "start"));
        }
        r.caps(&["face.say"]);
    }
    let request = r.request("Handle the report");
    let ambiguous = r#"{"face_reply":{"kind":"clarify","kind":"ack","text":"I will do it."},"route_slow":{"mode":"start","intent":"Handle the report","context_hint":""}}"#;
    r.inbox(
        AUTHORITY,
        "llm.reply",
        &request.correlation_id,
        json!({"status":"succeeded","request_id":request.id,"output":{"text":ambiguous}}),
    );
    r.caps(&[]);
    r.now = Some(r.now.unwrap_or(r.step) + 1_500_000);
    r.send(COGLET, "runtime.timer", json!({"id":request.id}));
    r.reply(&r.last(), json!({}));
    r.caps(&["face.say"]);

    r.send(USER, "user.steer", json!({"intent":"Cancel the report"}));
    r.reply(
        &r.last(),
        decision("ack", "I'll ask to cancel the report.", "cancel"),
    );
    r.caps(&["face.say", "slow.route"]);
    assert_eq!(r.actions[1].args["mode"].as_text(), Some("cancel"));
    assert_eq!(r.actions[1].args["lease"].as_integer(), Some(0.into()));
    let requests = r.requests.len();
    for query in [
        json!({"intent":"Stop","kind":"status"}),
        json!({"intent":"Can you give me an update on the report"}),
        json!({"intent":"How is it going?"}),
    ] {
        r.send(USER, "user.steer", query);
        r.caps(&["face.human_turn", "face.say"]);
    }
    let spoken = r.actions[1].args["text"].as_text().unwrap();
    assert!(spoken.contains("Finish the report"));
    assert_eq!(
        coglet_fast_loop::face_reply(spoken).as_deref(),
        Some(spoken)
    );
    r.send(USER, "user.steer", json!({"intent":"stop"}));
    r.caps(&["body.stop"]);
    assert_eq!((r.requests.len(), r.reads), (requests, 0));
}

#[test]
fn hedge_races_once_and_loser_cannot_speak_or_route() {
    for hedge_wins in [false, true] {
        let mut r = Rig::default();
        let first = r.request("Draft a report");
        let timer = r.timers[0].clone();
        assert_eq!(timer["at"], 1_500_001);
        r.now = Some(1_500_000);
        r.send(COGLET, "runtime.timer", json!({"id":first.id}));
        assert_eq!(r.requests.len(), 1);
        r.now = Some(1_500_001);
        r.send(USER, "runtime.timer", json!({"id":first.id}));
        assert_eq!(r.requests.len(), 1);
        r.send(COGLET, "runtime.timer", json!({"id":first.id}));
        let hedge = r.last();
        assert_ne!(hedge.id, first.id);
        assert_eq!(hedge.input, first.input);
        assert_eq!(hedge.correlation_id, first.correlation_id);
        r.send(COGLET, "runtime.timer", json!({"id":first.id}));
        assert_eq!(r.requests.len(), 2);
        let (winner, loser) = if hedge_wins {
            (&hedge, &first)
        } else {
            (&first, &hedge)
        };
        r.reply(winner, decision("ack", "I'll draft it.", "start"));
        r.caps(&["face.say", "slow.route"]);
        r.reply(loser, decision("ack", "I'll draft it again.", "start"));
        r.caps(&[]);
        r.send(COGLET, "runtime.timer", json!({"id":first.id}));
        assert_eq!(r.requests.len(), 2);
    }
}

#[test]
fn invalid_hedge_leg_does_not_discard_valid_sibling() {
    for hedge_fails in [false, true] {
        for malformed in [false, true] {
            let mut r = Rig::default();
            let first = r.request("Explain the report");
            r.now = Some(1_500_001);
            r.send(COGLET, "runtime.timer", json!({"id":first.id}));
            let hedge = r.last();
            let (bad, good) = if hedge_fails {
                (&hedge, &first)
            } else {
                (&first, &hedge)
            };
            let bad_reply = if malformed {
                json!({"request_id":bad.id,"status":"succeeded","output":{"text":"not json"}})
            } else {
                json!({"request_id":bad.id,"status":"failed","error":{"code":"unavailable","message":"provider unavailable","retryable":true}})
            };
            r.inbox(
                AUTHORITY,
                "llm.reply",
                &bad.correlation_id,
                bad_reply.clone(),
            );
            r.caps(&[]);
            // A duplicate failed leg cannot exhaust the still-live sibling.
            r.inbox(AUTHORITY, "llm.reply", &bad.correlation_id, bad_reply);
            r.caps(&[]);
            r.reply(
                good,
                json!({"face_reply":{"kind":"answer","text":"A valid report."}}),
            );
            r.caps(&["face.say"]);
            r.reply(bad, decision("ack", "Too late.", "start"));
            r.caps(&[]);
        }
    }
}

#[test]
fn failed_primary_waits_for_scheduled_hedge_and_all_failed_falls_back_once() {
    let mut r = Rig::default();
    let first = r.request("Explain the report");
    r.reply(&first, json!({}));
    r.caps(&[]);
    r.now = Some(1_500_001);
    r.send(COGLET, "runtime.timer", json!({"id":first.id}));
    let hedge = r.last();
    r.reply(&hedge, json!({}));
    r.caps(&["face.say"]);
    r.reply(&first, json!({}));
    r.caps(&[]);
    let mut r = Rig {
        hedge_ms: Some(0),
        ..Rig::default()
    };
    let first = r.request("Explain the report");
    r.reply(&first, json!({}));
    r.caps(&["face.say"]);
}

#[test]
fn hedge_configuration_fast_completion_and_context_round_are_fenced() {
    for ms in [0, 27] {
        let mut r = Rig {
            hedge_ms: Some(ms),
            ..Rig::default()
        };
        let first = r.request("Explain this");
        if ms == 0 {
            assert!(r.timers.is_empty());
        } else {
            assert_eq!(r.timers[0]["at"], 27_001);
        }
        r.reply(
            &first,
            json!({"face_reply":{"kind":"answer","text":"An explanation."}}),
        );
        r.now = Some(2_000_000);
        r.send(COGLET, "runtime.timer", json!({"id":first.id}));
        assert_eq!(r.requests.len(), 1);
    }
    let mut r = Rig::default();
    let first = r.request("Explain the report");
    r.now = Some(1_500_001);
    r.send(COGLET, "runtime.timer", json!({"id":first.id}));
    let old_hedge = r.last();
    r.reply(&old_hedge, json!({"load_context":true}));
    let second = r.last();
    assert_ne!(second.id, old_hedge.id);
    r.reply(&first, decision("ack", "I'll do it.", "start"));
    r.caps(&[]);
    r.now = Some(3_000_001);
    r.send(COGLET, "runtime.timer", json!({"id":second.id}));
    let second_hedge = r.last();
    assert_eq!(second_hedge.input, second.input);
    r.reply(
        &second_hedge,
        json!({"face_reply":{"kind":"answer","text":"Here is the summary."}}),
    );
    r.caps(&["face.say"]);
    r.reply(&second, decision("ack", "I'll do it.", "start"));
    r.caps(&[]);
    assert_eq!(r.reads, 1);
}

#[test]
fn epoch_barge_in_preserves_body_custody_but_stop_gen_runs_stop_reflex() {
    let mut r = Rig::default();
    r.send(SLOW, "slow.start", json!({"mission":"report"}));
    let body_before = r.files["/data/live-routing.json"].clone();
    let first = r.request("Explain the report");
    r.now = Some(1_500_002);
    r.send(COGLET, "runtime.timer", json!({"id":first.id}));
    let hedge = r.last();
    r.send(SLOW, "user.barge_in", json!({})); // foreign cancellation has no authority
    r.reply(
        &hedge,
        json!({"face_reply":{"kind":"answer","text":"A report."}}),
    );
    r.caps(&["face.say"]);
    let first = r.request("Explain again");
    r.send(USER, "user.barge_in", json!({}));
    r.caps(&[]);
    let after: Value = serde_json::from_slice(&r.files["/data/live-routing.json"]).unwrap();
    let before: Value = serde_json::from_slice(&body_before).unwrap();
    for field in ["mode", "lease", "cursor", "flight"] {
        assert_eq!(after[field], before[field]);
    }
    r.reply(&first, decision("ack", "I'll replace it.", "start"));
    r.caps(&[]);
    r.now = Some(9_000_000);
    let count = r.requests.len();
    r.send(COGLET, "runtime.timer", json!({"id":first.id}));
    assert_eq!(r.requests.len(), count);
    let next = r.request("One more question");
    r.send(USER, "user.stop_gen", json!({}));
    r.caps(&["slow.control", "body.pause"]);
    r.reply(&next, decision("ack", "I'll restart it.", "start"));
    r.caps(&[]);
    let concierge: Value = serde_json::from_slice(&r.files["/data/concierge.json"]).unwrap();
    assert_eq!(concierge["stop_gen"], 1);
    assert!(concierge["pending"].is_null());
}

#[allow(dead_code)]
#[path = "../../fast-loop-work/src/lib.rs"]
mod slow_guest;

struct GuestEngine;
impl coglet_runtime::Engine for GuestEngine {
    fn execute(
        &mut self,
        input: &Value,
        host: &mut coglet_runtime::StepHost,
    ) -> coglet_runtime::Result<coglet_runtime::EngineReport> {
        let events: Vec<Event> = serde_json::from_value(input["events"].clone()).unwrap();
        let mut guest = Rig {
            runtime: Some(host),
            ..Rig::default()
        };
        let mut ctx = Context::new(
            &mut guest,
            input["step"].as_u64().unwrap(),
            input["logical_time"].as_u64().unwrap(),
            42,
        );
        if input["coglet"] == COGLET {
            wake(&mut ctx, &events)
        } else {
            slow_guest::wake(&mut ctx, &events)
        }
        .unwrap();
        Ok(coglet_runtime::EngineReport {
            usage: json!({"compute":1,"memory_pages":1,"wall_time_us":1,"host_bytes":0}),
            failure: None,
        })
    }
}

#[test]
fn committed_fast_route_wakes_slow_through_the_local_inbox() {
    use coglet_runtime::RuntimeService;
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let setup = &cases.iter().find(|c| c["name"] == "no-effects").unwrap()["steps"][0]["send"];
    let mut fast_setup = setup.clone();
    let mut slow_setup = setup.clone();
    fast_setup["manifest"] = serde_json::from_str(include_str!("../manifest.json")).unwrap();
    slow_setup["manifest"] =
        serde_json::from_str(include_str!("../../fast-loop-work/mission-manifest.json")).unwrap();
    let manifest = &slow_setup["manifest"];
    let catalog = json!([{"events":["slow.intent","slow.control"],"actions":manifest["required_capabilities"],"reads":[],"exclusive":[]}]);
    let mut grants = manifest["required_capabilities"]
        .as_array()
        .unwrap()
        .clone();
    grants.extend([json!("slow.intent"), json!("slow.control")]);
    coglet_runtime::admit_manifest(
        manifest,
        &catalog,
        &json!({"coglet":SLOW,"operations":grants,"resources":[]}),
    )
    .unwrap();
    for setup in [&mut fast_setup, &mut slow_setup] {
        setup["inputs"]["budgets"] = setup["manifest"]["budgets"].clone();
        setup["inputs"]["grants"] = setup["manifest"]["required_capabilities"].clone();
    }
    let mut producer = Rig::default();
    producer.send(
        coglet_fast_loop_reference::WORLD,
        "world.observation",
        json!({"owner":{"modifying_world":true,"needs_assistance":true}}),
    );
    let request = producer.request("Finish the report");
    let data: Value = serde_json::from_str(request.input["user"].as_text().unwrap()).unwrap();
    assert_eq!(data["owner_activity"]["activity"], "modifying_world");
    let reply = answer(&request.id, &decision("ack", "I'll finish it.", "start"));
    producer.append(AUTHORITY, "llm.reply", &request.correlation_id, reply);
    for (path, bytes) in producer.files {
        fast_setup["initial_files"][path] = json!(hex::encode(bytes));
    }
    fast_setup["initial_inbox_wakes"] = json!([0]);
    fast_setup["initial_effect_ids"]["llm_requests"] = json!([request.id]);
    fast_setup["initial_llm_requests"] = json!([request]);
    let config = json!({"coglet":SLOW,"fast":COGLET,"planner":USER,"gateway":AUTHORITY,"skills":{"place":1}});
    slow_setup["initial_files"][slow_guest::mission::CONFIG] =
        json!(hex::encode(config.to_string()));
    let dir = tempfile::tempdir().unwrap();
    let open = |name, setup| RuntimeService::open(&dir.path().join(name), setup, 16).unwrap();
    let run = |runtime: &mut RuntimeService, inputs: &Value| {
        runtime.run_next(inputs, &mut GuestEngine).unwrap().unwrap()["journal"].clone()
    };
    let mut fast = open("fast.wal", &fast_setup);
    let mut slow = open("slow.wal", &slow_setup);
    let emitted = run(&mut fast, &fast_setup["inputs"]);
    let route = &emitted["actions"][1];
    assert_eq!(route["capability"], "slow.route");

    let mut pump = || {
        fast.dispatch_local_slow_route(&mut slow, AUTHORITY, 10)
            .unwrap()
    };
    assert!(pump());
    assert!(!pump());
    drop(slow);
    let mut slow = open("slow.wal", &slow_setup);
    let journal = run(&mut slow, &slow_setup["inputs"]);
    assert_eq!(journal["events"][0]["kind"], "runtime.inbox");
    let plan = &journal["llm_requests"][0];
    assert_eq!(plan["correlation_id"], route["correlation_id"]);
    let user: Value = serde_json::from_str(plan["input"]["user"].as_str().unwrap()).unwrap();
    assert_eq!(
        user,
        json!({"mode":"start","intent":"Finish the report","context_hint":"Use the outline","active":null,
             "owner_activity":{"activity":"modifying_world","needs_assistance":true}})
    );
}
