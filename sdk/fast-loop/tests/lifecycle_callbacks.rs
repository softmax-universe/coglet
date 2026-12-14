//! Synthetic host tests for exact, per-attempt lifecycle custody.
use coglet_fast_loop::{
    Budget, Command, Config, Controller, Exhausted, FastLoop, PlanTerminalOutcome, State,
};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde_json::{Map, Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
};

const COGLET: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const ROUTER: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const STRANGER: &str = "hub:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const STATE: &str = "/data/fast-loop.json";
const CORR: &str = "0123456789abcdef0123456789abcdef";

#[derive(Debug, PartialEq, Eq)]
enum Receipt {
    Attempt(String, Option<String>),
    Succeeded(String, String),
    Rejected(String),
    Failed(String),
    TimedOut(String),
}

#[derive(Default)]
struct Probe(RefCell<Vec<Receipt>>);
impl Controller for Probe {
    type Plan = String;
    type Obs = String;
    fn observation_kind(&self) -> &str {
        "probe.turn"
    }
    fn parse_observation(&self, payload: &Value) -> Option<String> {
        payload["text"].as_str().map(str::to_owned)
    }
    fn is_terminal(&self, _: &String) -> bool {
        false
    }
    fn decide(
        &self,
        _: &String,
        _: Option<&mut String>,
        _: &mut Budget,
    ) -> Result<Option<Command>, Exhausted> {
        Ok(None)
    }
    fn fallback(&self, _: &String) -> Option<Command> {
        None
    }
    fn wants_plan(&self, _: &String, plan: Option<&String>) -> bool {
        plan.is_none()
    }
    fn plan_request(&self, obs: &String) -> Map<String, Value> {
        json!({"prompt":obs}).as_object().unwrap().clone()
    }
    fn plan_request_outcome(&self, obs: &String, request_id: Option<&str>) {
        self.0
            .borrow_mut()
            .push(Receipt::Attempt(obs.clone(), request_id.map(str::to_owned)));
    }
    fn plan_terminal_outcome(&self, request_id: &str, outcome: PlanTerminalOutcome<'_, String>) {
        self.0.borrow_mut().push(match outcome {
            PlanTerminalOutcome::Succeeded(plan) => {
                Receipt::Succeeded(request_id.into(), plan.clone())
            }
            PlanTerminalOutcome::Rejected => Receipt::Rejected(request_id.into()),
            PlanTerminalOutcome::Failed => Receipt::Failed(request_id.into()),
            PlanTerminalOutcome::TimedOut => Receipt::TimedOut(request_id.into()),
        });
    }
    fn parse_plan(&self, output: &Value) -> Option<String> {
        output["text"].as_str().map(str::to_owned)
    }
    fn plan_finished(&self, _: &String, _: &String) -> bool {
        false
    }
}

fn loop_for_probe() -> FastLoop<Probe> {
    FastLoop::new(
        Probe::default(),
        Config {
            coglet: COGLET.into(),
            llm_sender: ROUTER.into(),
            route: "synthetic".into(),
            tick_budget: 8,
            plan_ttl_ticks: 100,
            plan_timeout_ticks: 1,
            backoff_ticks: 0,
            action_deadline_us: 1_000_000,
            state_path: STATE.into(),
        },
    )
}

#[derive(Default)]
struct Sim {
    files: BTreeMap<String, Vec<u8>>,
    refusals: VecDeque<bool>,
    attempts: Vec<(String, String, bool)>,
}
impl Host for Sim {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        if op == Operation::Llm {
            let request: Value = coglet_types::decode_typed("abi::llm-request", bytes).unwrap();
            let refused = self.refusals.pop_front().unwrap_or(false);
            self.attempts.push((
                request["input"]["prompt"].as_str().unwrap().into(),
                request["id"].as_str().unwrap().into(),
                refused,
            ));
            if refused {
                return -1;
            }
        }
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
        self.files.insert(path.into(), bytes.to_vec());
        Ok(())
    }
}
fn obs(text: &str) -> Event {
    serde_json::from_value(json!({"source":COGLET,"kind":"probe.turn","seq":1,
        "logical_time":1,"payload":{"text":text},"correlation_id":CORR}))
    .unwrap()
}
fn wake(index: u64) -> Event {
    serde_json::from_value(json!({"source":COGLET,"kind":"runtime.inbox","seq":1,
        "logical_time":1,"payload":{"index":index,"id":CORR},"correlation_id":CORR}))
    .unwrap()
}
fn run(fl: &FastLoop<Probe>, sim: &mut Sim, step: u64, events: &[Event]) {
    let mut ctx = Context::new(sim, step, 1, 7);
    fl.wake(&mut ctx, events).unwrap();
}
fn state(sim: &Sim) -> State<String> {
    serde_json::from_slice(&sim.files[STATE]).unwrap()
}
fn reply(sim: &mut Sim, sender: &str, id: &str, status: &str, output: Value) -> u64 {
    let inbox = sim.files.entry("/data/inbox.jsonl".into()).or_default();
    let index = inbox.iter().filter(|&&b| b == b'\n').count() as u64;
    let payload = if status == "succeeded" {
        json!({"request_id":id,"status":status,"output":output})
    } else {
        json!({"request_id":id,"status":status,"error":{"code":"unavailable","message":"synthetic failure","retryable":true}})
    };
    let row = json!({"id":format!("{:032x}", index + 1),"index":index,"sender":sender,
        "event":{"source":sender,"kind":"llm.reply","seq":index + 1,"logical_time":1,
        "payload":payload,"correlation_id":CORR}});
    inbox.extend(serde_json::to_vec(&row).unwrap());
    inbox.push(b'\n');
    index
}

#[test]
fn every_refused_and_accepted_attempt_in_one_wake_keeps_its_observation() {
    let fl = loop_for_probe();
    let mut sim = Sim {
        refusals: [true, true, false].into(),
        ..Sim::default()
    };
    run(
        &fl,
        &mut sim,
        1,
        &[obs("first"), obs("second"), obs("third"), obs("pending")],
    );
    assert_eq!(sim.attempts.len(), 3);
    let accepted = sim.attempts[2].1.clone();
    assert_eq!(
        *fl.controller.0.borrow(),
        vec![
            Receipt::Attempt("first".into(), None),
            Receipt::Attempt("second".into(), None),
            Receipt::Attempt("third".into(), Some(accepted.clone()))
        ]
    );
    assert_eq!(state(&sim).pending.unwrap().request_id, accepted);
    assert_eq!(state(&sim).stats.plan_refused, 2);
    assert_eq!(state(&sim).stats.plan_requests, 1);
    assert_ne!(sim.attempts[0].1, sim.attempts[1].1);
    assert_ne!(sim.attempts[1].1, sim.attempts[2].1);
}

#[test]
fn terminal_reply_callbacks_keep_original_id_and_ignore_foreign_duplicate_and_unrelated() {
    for (status, output, expected, applied, rejected, failed) in [
        ("succeeded", json!({"text":"plan"}), "success", 1, 0, 0),
        ("succeeded", json!({"invalid":true}), "rejected", 0, 1, 0),
        ("failed", Value::Null, "failed", 0, 0, 1),
    ] {
        let fl = loop_for_probe();
        let mut sim = Sim::default();
        run(&fl, &mut sim, 1, &[obs("original")]);
        let id = state(&sim).pending.unwrap().request_id;
        reply(
            &mut sim,
            STRANGER,
            &id,
            "succeeded",
            json!({"text":"foreign"}),
        );
        reply(
            &mut sim,
            ROUTER,
            CORR,
            "succeeded",
            json!({"text":"unrelated"}),
        );
        reply(&mut sim, ROUTER, &id, status, output.clone());
        let index = reply(&mut sim, ROUTER, &id, status, output);
        run(&fl, &mut sim, 2, &[wake(index)]);
        let terminal = match expected {
            "success" => Receipt::Succeeded(id.clone(), "plan".into()),
            "rejected" => Receipt::Rejected(id.clone()),
            _ => Receipt::Failed(id.clone()),
        };
        assert_eq!(
            *fl.controller.0.borrow(),
            vec![Receipt::Attempt("original".into(), Some(id)), terminal]
        );
        let s = state(&sim);
        assert!(s.pending.is_none());
        assert_eq!(
            (
                s.stats.plans_applied,
                s.stats.plans_rejected,
                s.stats.plan_failures
            ),
            (applied, rejected, failed)
        );
        assert_eq!(s.stats.ignored, 3);
        assert_eq!(s.stats.inbox_faults, 0);
        assert_eq!(
            s.plan.as_deref(),
            if applied == 1 { Some("plan") } else { None }
        );
        run(&fl, &mut sim, 3, &[wake(index)]);
        assert_eq!(
            fl.controller.0.borrow().len(),
            2,
            "repeated wake emits no extra receipt"
        );
    }
}

#[test]
fn timeout_and_retry_callbacks_fire_for_each_transition_in_one_wake() {
    let fl = loop_for_probe();
    let mut sim = Sim::default();
    run(
        &fl,
        &mut sim,
        1,
        &[
            obs("one"),
            obs("waiting"),
            obs("two"),
            obs("waiting"),
            obs("three"),
        ],
    );
    assert_eq!(sim.attempts.len(), 3);
    let ids: Vec<_> = sim.attempts.iter().map(|(_, id, _)| id.clone()).collect();
    assert_eq!(
        *fl.controller.0.borrow(),
        vec![
            Receipt::Attempt("one".into(), Some(ids[0].clone())),
            Receipt::TimedOut(ids[0].clone()),
            Receipt::Attempt("two".into(), Some(ids[1].clone())),
            Receipt::TimedOut(ids[1].clone()),
            Receipt::Attempt("three".into(), Some(ids[2].clone())),
        ]
    );
    assert_eq!(state(&sim).pending.unwrap().request_id, ids[2]);
    assert_eq!(state(&sim).stats.plan_timeouts, 2);
    reply(
        &mut sim,
        ROUTER,
        &ids[0],
        "succeeded",
        json!({"text":"late"}),
    );
    let index = reply(
        &mut sim,
        ROUTER,
        &ids[2],
        "succeeded",
        json!({"text":"current"}),
    );
    run(&fl, &mut sim, 2, &[wake(index)]);
    assert_eq!(
        fl.controller.0.borrow().last(),
        Some(&Receipt::Succeeded(ids[2].clone(), "current".into()))
    );
    assert_eq!(fl.controller.0.borrow().len(), 6);
    assert_eq!(state(&sim).stats.ignored, 1);
    assert_eq!(state(&sim).plan.as_deref(), Some("current"));
}

#[test]
fn invalid_inbox_emits_no_terminal_receipt_and_later_valid_reply_is_positive_control() {
    let fl = loop_for_probe();
    let mut sim = Sim::default();
    run(&fl, &mut sim, 1, &[obs("original")]);
    let id = state(&sim).pending.unwrap().request_id;
    reply(
        &mut sim,
        ROUTER,
        &id,
        "succeeded",
        json!({"text":"not applied"}),
    );
    sim.files
        .get_mut("/data/inbox.jsonl")
        .unwrap()
        .extend(b"broken\n");
    run(&fl, &mut sim, 2, &[wake(1)]);
    assert_eq!(fl.controller.0.borrow().len(), 1);
    assert_eq!(state(&sim).pending.unwrap().request_id, id);
    assert_eq!(state(&sim).stats.inbox_faults, 1);
    // Replace the skipped invalid line; the cursor now starts at line 2.
    sim.files.get_mut("/data/inbox.jsonl").unwrap().clear();
    reply(
        &mut sim,
        ROUTER,
        CORR,
        "succeeded",
        json!({"text":"skipped"}),
    );
    reply(
        &mut sim,
        ROUTER,
        CORR,
        "succeeded",
        json!({"text":"skipped"}),
    );
    let index = reply(&mut sim, ROUTER, &id, "succeeded", json!({"text":"valid"}));
    run(&fl, &mut sim, 3, &[wake(index)]);
    assert_eq!(
        fl.controller.0.borrow().last(),
        Some(&Receipt::Succeeded(id, "valid".into()))
    );
    assert_eq!(state(&sim).plan.as_deref(), Some("valid"));
}
