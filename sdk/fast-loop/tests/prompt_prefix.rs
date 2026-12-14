use coglet_fast_loop::prompt::{PromptTail, StablePrompt};
use coglet_fast_loop::{Budget, Command, Config, Controller, Exhausted, FastLoop, State};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const PATH: &str = "/data/loop.json";
fn prompt(kit: &[&str], n: u64) -> Map<String, Value> {
    StablePrompt {
        identity: "planner é",
        instructions: "Use the kit. Return only the fixed reply schema.",
        kit,
        reply_schema: &json!({"type":"object","required":["steps"]}),
    }
    .build(&PromptTail {
        observations: &json!({"tick":n}),
        events: &json!([n]),
        goals: &json!([format!("goal {n}")]),
        program: &json!({"cursor":n}),
    })
    .unwrap()
}
#[test]
fn advice_injection_preserves_prefix_and_returns_factory_exclusions() {
    let stable = StablePrompt {
        identity: "planner",
        instructions: "plan",
        kit: &[],
        reply_schema: &json!({}),
    };
    let value = json!({});
    let tail = PromptTail {
        observations: &value,
        events: &value,
        goals: &value,
        program: &value,
    };
    let statements = vec![
        "For Logos: read live state".into(),
        "For Logos: obsolete".into(),
    ];
    let mut advice = coglet_fast_loop::advice::Advice::default();
    advice.update(&statements, 3);
    let base = stable.build(&tail).unwrap();
    let (built, report) = stable
        .build_with_advice(&tail, &advice, &statements, &[statements[1].clone()])
        .unwrap();
    assert_eq!(built["system"], base["system"]);
    assert_eq!(report.set_aside, vec![statements[1].clone()]);
    let user: Value = serde_json::from_str(built["user"].as_str().unwrap()).unwrap();
    assert!(user["for_logos"][0].as_str().unwrap().contains("version 3"));
    assert!(!built["user"].as_str().unwrap().contains("obsolete"));
}
struct Planner {
    kit: Vec<&'static str>,
    legacy: bool,
}
impl Controller for Planner {
    type Plan = Value;
    type Obs = u64;
    fn observation_kind(&self) -> &str {
        "fixture.state"
    }
    fn parse_observation(&self, p: &Value) -> Option<u64> {
        p["n"].as_u64()
    }
    fn is_terminal(&self, _: &u64) -> bool {
        false
    }
    fn decide(
        &self,
        _: &u64,
        _: Option<&mut Value>,
        _: &mut Budget,
    ) -> Result<Option<Command>, Exhausted> {
        Ok(Some(Command {
            capability: "fixture.move".into(),
            args: Map::new(),
        }))
    }
    fn fallback(&self, _: &u64) -> Option<Command> {
        None
    }
    fn wants_plan(&self, _: &u64, _: Option<&Value>) -> bool {
        true
    }
    fn plan_request(&self, n: &u64) -> Map<String, Value> {
        if self.legacy {
            Map::from_iter([("prompt".into(), json!("legacy"))])
        } else {
            prompt(&self.kit, *n)
        }
    }
    fn parse_plan(&self, _: &Value) -> Option<Value> {
        None
    }
    fn plan_finished(&self, _: &u64, _: &Value) -> bool {
        false
    }
}
fn loop_(lint: bool) -> FastLoop<Planner> {
    let fl = FastLoop::new(
        Planner {
            kit: vec!["walk", "look"],
            legacy: false,
        },
        Config {
            coglet: format!("coglet:{}", "c".repeat(64)),
            llm_sender: format!("hub:{}", "d".repeat(64)),
            route: "planner".into(),
            tick_budget: 8,
            plan_ttl_ticks: 10,
            plan_timeout_ticks: 0,
            backoff_ticks: 0,
            action_deadline_us: 1000,
            state_path: PATH.into(),
        },
    );
    if lint {
        fl.with_prompt_prefix_lint()
    } else {
        fl
    }
}
#[derive(Default, Clone, Debug, PartialEq)]
struct TestHost {
    files: BTreeMap<String, Vec<u8>>,
    calls: Vec<(Operation, Vec<u8>)>,
    refused_llm: bool,
    refused_log: bool,
}
impl Host for TestHost {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        self.calls.push((op, bytes.to_vec()));
        if op == Operation::Llm && self.refused_llm || op == Operation::Log && self.refused_log {
            3
        } else {
            0
        }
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
fn tick(fl: &FastLoop<Planner>, h: &mut TestHost, n: u64) {
    let value = json!({"source":format!("surface:{}", "a".repeat(64)), "kind":"fixture.state",
        "seq":n,"logical_time":n,"correlation_id":format!("{n:032x}"),"payload":{"n":n}});
    let event: Event = serde_json::from_value(value).unwrap();
    fl.wake(&mut Context::new(h, n, n, 123), &[event]).unwrap();
}
fn state(h: &TestHost) -> State<Value> {
    serde_json::from_slice(&h.files[PATH]).unwrap()
}
fn logs(h: &TestHost) -> Vec<Value> {
    h.calls
        .iter()
        .filter(|(op, _)| *op == Operation::Log)
        .map(|(_, bytes)| coglet_types::decode_typed("abi::log-entry", bytes).unwrap())
        .collect()
}
fn sha(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}

#[test]
fn volatile_tail_preserves_exact_system_and_ordered_kit() {
    let a = prompt(&["walk", "look"], 1);
    let b = prompt(&["walk", "look"], 2);
    assert_eq!(a["system"], b["system"]);
    assert_ne!(a["user"], b["user"]);
    assert_eq!(
        a["system"].as_str().unwrap(),
        "{\"identity\":\"planner é\",\"instructions\":\"Use the kit. Return only the fixed reply schema.\",\"kit\":[\"walk\",\"look\"],\"reply_schema\":{\"required\":[\"steps\"],\"type\":\"object\"}}"
    );
    assert_ne!(a["system"], prompt(&["look", "walk"], 1)["system"]);
}
#[test]
fn kit_change_warns_once_and_only_logs_fixed_digests() {
    let mut fl = loop_(true);
    let mut h = TestHost::default();
    tick(&fl, &mut h, 1);
    tick(&fl, &mut h, 2);
    assert!(logs(&h).is_empty());
    fl.controller.kit.push("SECRET_TOOL");
    tick(&fl, &mut h, 3);
    tick(&fl, &mut h, 4);
    let entries = logs(&h);
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0],
        json!({"level":"warn", "message":"fast-loop prompt prefix changed", "fields":{
        "previous_sha256":sha(prompt(&["walk","look"],1)["system"].as_str().unwrap()),
        "system_sha256":sha(prompt(&["walk","look","SECRET_TOOL"],3)["system"].as_str().unwrap())}})
    );
    assert!(!entries[0].to_string().contains("SECRET_TOOL"));
}
#[test]
fn refused_attempt_never_advances_baseline() {
    let mut fl = loop_(true);
    let mut h = TestHost {
        refused_llm: true,
        ..TestHost::default()
    };
    tick(&fl, &mut h, 1);
    assert!(state(&h).prompt_prefix_sha256.is_none());
    h.refused_llm = false;
    tick(&fl, &mut h, 2);
    let baseline = state(&h).prompt_prefix_sha256;
    fl.controller.kit.push("new");
    h.refused_llm = true;
    tick(&fl, &mut h, 3);
    assert_eq!(state(&h).prompt_prefix_sha256, baseline);
    assert!(state(&h).pending.is_none());
    assert!(logs(&h).is_empty());
    h.refused_llm = false;
    tick(&fl, &mut h, 4);
    assert_ne!(state(&h).prompt_prefix_sha256, baseline);
    assert_eq!(logs(&h).len(), 1);
}
#[test]
fn reconstruct_and_replay_match_every_byte_and_effect() {
    let mut original = TestHost::default();
    let mut replay = TestHost::default();
    let mut live = loop_(true);
    for n in 1..=5 {
        if n == 3 {
            live.controller.kit.push("new");
        }
        tick(&live, &mut original, n);
        let mut fresh = loop_(true);
        if n >= 3 {
            fresh.controller.kit.push("new");
        }
        tick(&fresh, &mut replay, n);
        assert_eq!(original, replay);
    }
    assert_eq!(logs(&replay).len(), 1);
}
#[test]
fn legacy_and_default_disabled_bytes_are_unchanged() {
    let legacy = br#"{"tick":0,"inbox_cursor":0,"plan":null,"plan_tick":0,"pending":null,"next_plan_tick":0,"done":false,"stats":{"ticks":0,"degraded":0,"max_work":0,"actions":0,"plan_requests":0,"plan_refused":0,"plans_applied":0,"plans_rejected":0,"plan_failures":0,"plan_timeouts":0,"plans_expired":0,"ignored":0,"bad_observations":0,"inbox_faults":0}}"#;
    let loaded: State<Value> = serde_json::from_slice(legacy).unwrap();
    assert_eq!(loaded.to_bytes().unwrap(), legacy);
    assert_eq!(State::<Value>::default().to_bytes().unwrap(), legacy);
    let mut off = loop_(false);
    off.controller.legacy = true;
    let mut on = loop_(true);
    on.controller.legacy = true;
    let mut a = TestHost::default();
    let mut b = TestHost::default();
    for n in 1..=3 {
        tick(&off, &mut a, n);
        tick(&on, &mut b, n);
        assert_eq!(a, b);
    }
    let mut split_off = loop_(false);
    let mut h = TestHost::default();
    tick(&split_off, &mut h, 1);
    split_off.controller.kit.push("new");
    tick(&split_off, &mut h, 2);
    assert!(state(&h).prompt_prefix_sha256.is_none());
    assert!(logs(&h).is_empty());
    assert!(
        !String::from_utf8(h.files[PATH].clone())
            .unwrap()
            .contains("prompt_prefix")
    );
}
#[test]
fn log_refusal_preserves_pending_custody_and_fast_actions() {
    let mut fl = loop_(true);
    let mut h = TestHost::default();
    tick(&fl, &mut h, 1);
    fl.controller.kit.push("new");
    h.refused_log = true;
    tick(&fl, &mut h, 2);
    let s = state(&h);
    assert_eq!(s.stats.actions, 2);
    assert_eq!(s.stats.plan_requests, 2);
    assert_eq!(s.stats.plan_refused, 0);
    assert_eq!(s.pending.unwrap().issued_tick, 2);
    assert_eq!(
        s.prompt_prefix_sha256,
        Some(sha(prompt(&["walk", "look", "new"], 2)["system"]
            .as_str()
            .unwrap()))
    );
    tick(&fl, &mut h, 3);
    assert_eq!(logs(&h).len(), 1);
    assert_eq!(state(&h).stats.actions, 3);
}
