//! End-to-end offline FSF-5 controls through public guest/Memory entry points.
use coglet_fast_loop_reference::routing::safety::{self, ManagePort};
use coglet_fast_loop_reference::{BODY, COGLET, SLOW, USER, WORLD, wake};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;
// Standalone coworld guest has a feature selected by its own manifest.
#[allow(dead_code, unexpected_cfgs)]
#[path = "../../memory/src/coworld/mod.rs"]
mod coworld;
#[allow(dead_code)]
#[path = "../../fast-loop-work/src/mission.rs"]
mod mission;
const MEMORY: &str = "coglet:9999999999999999999999999999999999999999999999999999999999999999";
const CORR: &str = "00000000000000000000000000000001";
#[derive(Clone, Default)]
struct Rig {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Value>,
    timers: Vec<Value>,
    seq: u64,
    now: u64,
    slow: bool,
    memory: bool,
    deny: bool,
}
impl Host for Rig {
    fn call(&mut self, op: Operation, b: &[u8]) -> i32 {
        if self.deny {
            return 2;
        }
        match op {
            Operation::Emit => self
                .actions
                .push(coglet_types::decode_typed("common::action", b).unwrap()),
            Operation::Timer => self
                .timers
                .push(coglet_types::decode_typed("abi::timer-request", b).unwrap()),
            _ => panic!("unexpected model or external operation"),
        }
        0
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).cloned())
    }
    fn read_file_range(&mut self, p: &str, o: u64, n: usize) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).map(|b| {
            let o = (o as usize).min(b.len());
            b[o..(o + n).min(b.len())].to_vec()
        }))
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), b.into());
        Ok(())
    }
}
impl Rig {
    fn file(&mut self, p: &str, v: Value) {
        self.files.insert(p.into(), serde_json::to_vec(&v).unwrap());
    }
    fn send(&mut self, source: &str, kind: &str, p: Value) -> Result<Vec<Value>, HostError> {
        self.seq += 1;
        let e:Event=serde_json::from_value(json!({"source":source,"seq":self.seq,"kind":kind,"logical_time":self.now,"correlation_id":CORR,"payload":p})).unwrap();
        let mut next = self.clone();
        next.actions.clear();
        let mut ctx = Context::new(&mut next, self.seq, self.now, 42);
        if self.memory {
            coworld::guest::wake(&mut ctx, &[e])?;
        } else if self.slow {
            mission::wake(&mut ctx, &[e])?;
        } else {
            wake(&mut ctx, &[e])?;
        }
        let a = next.actions.clone();
        *self = next;
        Ok(a)
    }
    fn fast() -> Self {
        let mut r = Self::default();
        r.file(safety::CONFIG,json!({"memory":MEMORY,"coworld":"a","skills":{"advance":{"version":2,"delta":{"world":{"predicate":"Equals","pointer":"/voxels/0/block","value":"stone"},"evidence":{"placed":1}}}}}));
        r.send(WORLD, "world.observation", json!({"state":{"position":0}}))
            .unwrap();
        r
    }
    fn snapshot(&mut self, m: &coworld::Memory) {
        self.send(MEMORY, "memory.snapshot", m.safety_snapshot())
            .unwrap();
    }
    fn action(&mut self) -> Value {
        self.send(USER, "user.request", json!({"intent":"advance"}))
            .unwrap()
            .into_iter()
            .find(|a| a["capability"] == "body.advance")
            .unwrap()
    }
    fn outcome(&mut self, a: &Value) -> Vec<Value> {
        self.try_outcome(a).unwrap()
    }
    fn try_outcome(&mut self, a: &Value) -> Result<Vec<Value>, HostError> {
        let bytes = self.files.entry("/data/inbox.jsonl".into()).or_default();
        let index = bytes.iter().filter(|b| **b == b'\n').count();
        let id = format!("{:032x}", index + 20);
        let row = json!({"index":index,"id":id,"sender":BODY,"event":{"source":BODY,"seq":self.seq+1,"kind":"action.outcome","logical_time":self.now,"correlation_id":CORR,"payload":{"id":a["id"],"correlation_id":CORR,"status":"succeeded","result":{"state":{"position":1},"evidence":{"placed":1}}}}});
        bytes.extend(serde_json::to_vec(&row).unwrap());
        bytes.push(b'\n');
        self.send(COGLET, "runtime.inbox", json!({"index":index,"id":id}))
    }
    fn slow() -> Self {
        let mut r = Self {
            slow: true,
            ..Self::default()
        };
        r.file(
            mission::CONFIG,
            json!({"coglet":SLOW,"fast":COGLET,"planner":USER,"window_steps":3,"window_us":100}),
        );
        r.send(USER,"slow.intent",json!({"request":"r","reconciliation":"replace","mission":"build","intent":"build","total":10,"unit":"blocks","phase":"placing","evidence":"placed","tasks":(0..5).map(|i|json!({"id":format!("t{i}"),"skill":"advance","version":2})).collect::<Vec<_>>()})).unwrap();
        r.send(
            COGLET,
            "slow.control",
            json!({"kind":"acquired","lease":1,"cursor":{"mission":"build"}}),
        )
        .unwrap();
        r
    }
    fn verified(&mut self, step: u64, placed: u64) -> Vec<Value> {
        self.send(COGLET,"slow.control",json!({"kind":"verified","lease":1,"cursor":{"mission":"build","verified_step":step},"evidence":{"placed":placed}})).unwrap()
    }
}
fn has(a: &[Value], cap: &str) -> bool {
    a.iter().any(|a| a["capability"] == cap)
}
fn world(m: &mut coworld::Memory, receipt: &str, block: &str) {
    m.write(
        "a",
        m.revision(),
        coworld::Write::VerifiedWorld {
            receipt_id: receipt.into(),
            diff: coworld::world::WorldDiff {
                voxels: vec![coworld::world::Voxel {
                    at: coworld::world::Point { x: 0, y: 0, z: 0 },
                    block: Some(block.into()),
                }],
                ..Default::default()
            },
        },
    )
    .unwrap();
}
#[test]
fn expected_delta_surprise_forbids_same_state_across_reopen_and_escalates() {
    let mut m = coworld::Memory::new("a".into()).unwrap();
    let mut r = Rig::fast();
    r.snapshot(&m);
    let a = r.action();
    world(&mut m, a["id"].as_str().unwrap(), "dirt");
    r.snapshot(&m);
    let out = r.outcome(&a);
    assert!(has(&out, "surprise.record") && has(&out, "slow.route"));
    // Restore the exact pre-action world: neither an unrelated revision nor a
    // policy/prediction label can authorize blind repetition of the original tuple.
    let mut old = coworld::Memory::new("a".into()).unwrap();
    old.write(
        "a",
        0,
        coworld::Write::World {
            diff: Default::default(),
        },
    )
    .unwrap();
    old.write(
        "a",
        1,
        coworld::Write::World {
            diff: Default::default(),
        },
    )
    .unwrap();
    r.snapshot(&old);
    let out = r
        .send(USER, "user.request", json!({"intent":"advance"}))
        .unwrap();
    assert!(!has(&out, "body.advance"));
    assert!(has(&out, "slow.route"));
}
#[test]
fn matching_receipt_and_memory_verify_but_wrong_sender_cannot_install() {
    let mut m = coworld::Memory::new("a".into()).unwrap();
    let mut r = Rig::fast();
    r.send(USER, "memory.snapshot", m.safety_snapshot())
        .unwrap();
    assert!(!has(
        &r.send(USER, "user.request", json!({"intent":"advance"}))
            .unwrap(),
        "body.advance"
    ));
    r.snapshot(&m);
    let a = r.action();
    world(&mut m, a["id"].as_str().unwrap(), "stone");
    r.snapshot(&m);
    assert!(!has(&r.outcome(&a), "surprise.record"));
}
#[derive(Default)]
struct Port {
    version: u64,
    patches: u32,
    allow: bool,
}
impl ManagePort for Port {
    fn current_version(&mut self, _: &str) -> Result<u64, HostError> {
        Ok(self.version)
    }
    fn known_good(&mut self, _: &str, _: u64) -> Result<bool, HostError> {
        Ok(self.allow)
    }
    fn manage_patch(&mut self, _: &str, from: u64, to: u64) -> Result<(), HostError> {
        assert_eq!(from, self.version);
        self.version = to;
        self.patches += 1;
        Ok(())
    }
}
#[test]
fn live_set_aside_blocks_next_dispatch_and_rolls_back_admitted_revision() {
    let mut m = coworld::Memory::new("a".into()).unwrap();
    let mut r = Rig::fast();
    r.snapshot(&m);
    let entry = coworld::safety::SetAside {
        skill_id: "advance".into(),
        version: 2,
        reason: "regression".into(),
        set_aside_at: 1,
        rollback_version: Some(1),
    };
    m.write(
        "a",
        m.revision(),
        coworld::Write::SetAside {
            entry: entry.clone(),
        },
    )
    .unwrap();
    let bytes = m.encode().unwrap();
    m = coworld::Memory::decode(&bytes, "a").unwrap();
    r.snapshot(&m);
    let out = r
        .send(USER, "user.request", json!({"intent":"advance"}))
        .unwrap();
    assert!(!has(&out, "body.advance"));
    assert!(has(&out, "slow.route"));
    let request = out
        .iter()
        .find(|a| a["capability"] == "optimizer.rollback")
        .unwrap();
    let entry: safety::SetAside = serde_json::from_value(request["args"]["skill"].clone()).unwrap();
    let mut port = Port {
        version: 2,
        allow: true,
        ..Default::default()
    };
    safety::rollback(&mut port, &entry).unwrap();
    safety::rollback(&mut port, &entry).unwrap();
    assert_eq!((port.version, port.patches), (1, 1));
    // manage.patch replaces /code, while the old binding survives in /data.
    let mut config: Value = serde_json::from_slice(&r.files[safety::CONFIG]).unwrap();
    config["skills"]["advance"]["version"] = json!(port.version);
    r.file(safety::CONFIG, config.clone());
    let a = r.action();
    world(&mut m, a["id"].as_str().unwrap(), "stone");
    r.snapshot(&m);
    assert!(!has(&r.outcome(&a), "surprise.record"));
    // Promotion also reloads, but scope/authority changes and removal fail closed.
    config["skills"]["advance"]["version"] = json!(3);
    r.file(safety::CONFIG, config.clone());
    r.send(WORLD, "world.observation", json!({"state":{}}))
        .unwrap();
    for key in ["memory", "coworld"] {
        let mut changed = config.clone();
        changed[key] = json!("other");
        r.file(safety::CONFIG, changed);
        assert!(
            r.send(WORLD, "world.observation", json!({"state":{}}))
                .is_err()
        );
    }
    r.files.remove(safety::CONFIG);
    assert_eq!(
        r.send(WORLD, "world.observation", json!({"state":{}})),
        Err(HostError::PermissionDenied)
    );
    port.version = 3;
    assert_eq!(
        safety::rollback(&mut port, &entry),
        Err(HostError::Conflict)
    );
    port.version = 2;
    port.allow = false;
    assert_eq!(
        safety::rollback(&mut port, &entry),
        Err(HostError::PermissionDenied)
    );
}
#[test]
fn patched_binding_cannot_clear_inflight_revision_denials() {
    for ordering in 0..3 {
        let mut m = coworld::Memory::new("a".into()).unwrap();
        let mut r = Rig::fast();
        r.snapshot(&m);
        let a = r.action();
        if ordering == 1 {
            r.send(
                SLOW,
                "slow.set_aside",
                json!({"skill":"advance","version":2}),
            )
            .unwrap();
        } else if ordering == 0 {
            m.write(
                "a",
                m.revision(),
                coworld::Write::SetAside {
                    entry: coworld::safety::SetAside {
                        skill_id: "advance".into(),
                        version: 2,
                        reason: "bad".into(),
                        set_aside_at: 1,
                        rollback_version: Some(1),
                    },
                },
            )
            .unwrap();
        }
        let mut config: Value = serde_json::from_slice(&r.files[safety::CONFIG]).unwrap();
        config["skills"]["advance"]["version"] = json!(1);
        r.file(safety::CONFIG, config.clone());
        if ordering == 2 {
            // The delayed audit still refers to v2, after /code reloads v1.
            let out = r
                .send(
                    SLOW,
                    "slow.set_aside",
                    json!({"skill":"advance","version":2}),
                )
                .unwrap();
            assert!(has(&out, "memory.write"));
        }
        world(&mut m, a["id"].as_str().unwrap(), "stone");
        r.snapshot(&m);
        // The result belongs to v2, not the now-installed v1 binding.
        let out = r.outcome(&a);
        assert!(has(&out, "surprise.record"));
        config["skills"]["advance"]["version"] = json!(2);
        r.file(safety::CONFIG, config);
        let out = r
            .send(USER, "user.request", json!({"intent":"advance"}))
            .unwrap();
        assert!(!has(&out, "body.advance") && has(&out, "slow.route"));
    }
}
#[test]
fn surprise_revision_budget_is_bounded_on_insert_and_reopen() {
    for existing in [false, true] {
        let m = coworld::Memory::new("a".into()).unwrap();
        let mut r = Rig::fast();
        r.snapshot(&m);
        let a = r.action();
        let mut state: Value = serde_json::from_slice(&r.files["/data/live-routing.json"]).unwrap();
        let counts = state["safety"]["surprises"].as_object_mut().unwrap();
        for i in 0..128 {
            counts.insert(
                format!("advance:{}", if existing { i + 2 } else { i + 3 }),
                json!(0),
            );
        }
        r.file("/data/live-routing.json", state);
        if existing {
            assert!(has(&r.outcome(&a), "surprise.record"));
            let state: Value = serde_json::from_slice(&r.files["/data/live-routing.json"]).unwrap();
            assert_eq!(state["safety"]["surprises"].as_object().unwrap().len(), 128);
        } else {
            assert_eq!(r.try_outcome(&a), Err(HostError::ResourceExhausted));
        }
        let mut state: Value = serde_json::from_slice(&r.files["/data/live-routing.json"]).unwrap();
        state["safety"]["surprises"]["overflow:1"] = json!(1);
        r.file("/data/live-routing.json", state);
        assert_eq!(
            r.send(WORLD, "world.observation", json!({"state":{}})),
            Err(HostError::ResourceExhausted)
        );
    }
}
#[test]
fn zero_progress_window_audits_sets_aside_and_requests_full_budget_repair() {
    let mut r = Rig::slow();
    for i in 1..3 {
        assert!(!has(&r.verified(i, 0), "goal.audit"));
    }
    let out = r.verified(3, 0);
    assert!(has(&out, "goal.audit") && has(&out, "slow.set_aside") && has(&out, "feature.request"));
    assert!(!has(&out, "slow.step"));
    assert_eq!(
        out.iter()
            .find(|a| a["capability"] == "feature.request")
            .unwrap()["args"]["full_budget"],
        true
    );
    let out = r.verified(4, 0);
    assert!(!has(&out, "goal.audit") && !has(&out, "slow.step"));
}
fn cancelled_audit_allows_replacement(r: &mut Rig) {
    let out = r
        .send(
            COGLET,
            "slow.control",
            json!({"kind":"cancelled","mission":"build"}),
        )
        .unwrap();
    assert!(!has(&out, "slow.cancel"));
    let state: mission::State = serde_json::from_slice(&r.files[mission::STATE]).unwrap();
    assert!(state.cancelling.is_none());
    assert!(
        !state
            .active
            .unwrap()
            .tasks
            .iter()
            .any(|t| t.state == mission::TaskState::Running)
    );
    let out = r.send(USER,"slow.intent",json!({"request":"replacement","reconciliation":"replace","mission":"new","intent":"build","total":1,"unit":"blocks","phase":"placing","evidence":"placed","tasks":[{"id":"n","skill":"advance","version":1}]})).unwrap();
    assert!(has(&out, "slow.start") && !has(&out, "slow.cancel"));
    let out = r
        .send(
            COGLET,
            "slow.control",
            json!({"kind":"acquired","lease":2,"mission":"new"}),
        )
        .unwrap();
    assert!(has(&out, "slow.step"));
}
#[test]
fn elapsed_window_and_three_mission_bound_drift_signals_audit() {
    let mut r = Rig::slow();
    r.verified(1, 0);
    r.now = 100;
    let timer = r.timers[0]["id"].clone();
    let out = r.send(SLOW, "runtime.timer", json!({"id":timer})).unwrap();
    assert!(has(&out, "goal.audit") && has(&out, "slow.cancel"));
    cancelled_audit_allows_replacement(&mut r);
    let mut r = Rig::slow();
    for _ in 0..3 {
        assert!(!has(
            &r.send(
                USER,
                "slow.serving",
                json!({"mission":"other","verdict":"does_not_serve"})
            )
            .unwrap(),
            "goal.audit"
        ));
    }
    for _ in 0..2 {
        assert!(!has(
            &r.send(
                USER,
                "slow.serving",
                json!({"mission":"build","verdict":"does_not_serve"})
            )
            .unwrap(),
            "goal.audit"
        ));
    }
    assert!(has(
        &r.send(
            USER,
            "slow.serving",
            json!({"mission":"build","verdict":"does_not_serve"})
        )
        .unwrap(),
        "goal.audit"
    ));
    cancelled_audit_allows_replacement(&mut r);
}
#[test]
fn bounded_coworld_attribution_is_receipt_bound_and_overlay_resettable() {
    let mut m = coworld::Memory::new("a".into()).unwrap();
    for x in 0..258 {
        let receipt = format!("{x:032x}");
        let at = coworld::world::Point { x, y: 0, z: 0 };
        m.write(
            "a",
            m.revision(),
            coworld::Write::VerifiedWorld {
                receipt_id: receipt.clone(),
                diff: coworld::world::WorldDiff {
                    voxels: vec![coworld::world::Voxel {
                        at,
                        block: Some("stone".into()),
                    }],
                    ..Default::default()
                },
            },
        )
        .unwrap();
        m.write(
            "a",
            m.revision(),
            coworld::Write::AgentBlock {
                entry: coworld::safety::AgentBlock {
                    agent: "helper".into(),
                    at,
                    block: Some("stone".into()),
                    receipt_id: receipt,
                },
            },
        )
        .unwrap();
    }
    let overlay = m.agent_blocks();
    assert_eq!(overlay["channel"], "softmax:agent_blocks");
    assert_eq!(overlay["reset"], true);
    assert_eq!(overlay["entries"].as_array().unwrap().len(), 256);
    assert_eq!(overlay["entries"][0]["entry"]["at"]["x"], 2);
    assert!(coworld::Memory::decode(&m.encode().unwrap(), "b").is_err());
    assert!(
        coworld::Memory::new("b".into()).unwrap().agent_blocks()["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
#[test]
fn memory_guest_queries_and_refusals_preserve_registry_and_scope() {
    let mut r = Rig {
        memory: true,
        ..Default::default()
    };
    r.file(coworld::guest::CONFIG, json!({"coworld":"a"}));
    let commands = [
        json!({"method":"memory.write","coworld":"a","expected_revision":0,"write":{"kind":"set_aside","entry":{"skill_id":"advance","version":2,"reason":"bad","set_aside_at":1,"rollback_version":1}}}),
        json!({"method":"memory.query","coworld":"a","query":{"kind":"safety"}}),
        json!({"method":"memory.query","coworld":"b","query":{"kind":"agent_blocks"}}),
        json!({"method":"memory.query","coworld":"a","query":{"kind":"agent_blocks"}}),
    ];
    for (index, command) in commands.into_iter().enumerate() {
        let id = format!("{:032x}", index + 10);
        let row = json!({"index":index,"id":id,"sender":SLOW,"event":{"source":SLOW,"seq":index+1,"kind":"memory.command","logical_time":1,"correlation_id":CORR,"payload":command}});
        let inbox = r.files.entry("/data/inbox.jsonl".into()).or_default();
        inbox.extend(serde_json::to_vec(&row).unwrap());
        inbox.push(b'\n');
        r.send(MEMORY, "runtime.inbox", json!({"index":index,"id":id}))
            .unwrap();
        let state: Value = serde_json::from_slice(&r.files[coworld::guest::STATE]).unwrap();
        let reply = &state["replies"][0];
        match index {
            1 => assert_eq!(reply["value"]["set_aside"][0]["version"], 2),
            2 => assert_eq!(reply["error"], "command_refused"),
            3 => assert_eq!(reply["value"]["channel"], "softmax:agent_blocks"),
            _ => {}
        }
    }
    let m = coworld::Memory::new("a".into()).unwrap();
    let bytes = m.encode().unwrap();
    assert!(
        !String::from_utf8(bytes.clone())
            .unwrap()
            .contains("set_aside")
    );
    assert_eq!(coworld::Memory::decode(&bytes, "a").unwrap(), m);
}
#[test]
fn progressing_mission_does_not_audit_and_slow_registry_refuses_pending_skill() {
    let mut r = Rig::slow();
    for step in 1..=4 {
        assert!(!has(&r.verified(step, 1), "goal.audit"));
    }
    let mut r = Rig {
        slow: true,
        ..Default::default()
    };
    r.file(
        mission::CONFIG,
        json!({"coglet":SLOW,"fast":COGLET,"planner":USER,"memory":MEMORY,"coworld":"a"}),
    );
    r.send(
        MEMORY,
        "memory.snapshot",
        json!({"coworld":"a","revision":1,"set_aside":[{"skill_id":"advance","version":2}]}),
    )
    .unwrap();
    r.send(USER,"slow.intent",json!({"request":"r","reconciliation":"replace","mission":"b","intent":"build","total":1,"unit":"blocks","phase":"placing","evidence":"placed","tasks":[{"id":"one","skill":"advance","version":2}]})).unwrap();
    let out = r
        .send(
            COGLET,
            "slow.control",
            json!({"kind":"acquired","lease":1,"cursor":{"mission":"b"}}),
        )
        .unwrap();
    assert!(!has(&out, "slow.step"));
    assert!(has(&out, "intent.report"));
}
#[test]
fn three_structural_surprises_sidelined_and_persisted_as_valid_command() {
    let mut m = coworld::Memory::new("a".into()).unwrap();
    let mut r = Rig::fast();
    r.snapshot(&m);
    for i in 0..3 {
        let a = r.action();
        world(&mut m, a["id"].as_str().unwrap(), &format!("dirt{i}"));
        r.snapshot(&m);
        let out = r.outcome(&a);
        if i == 2 {
            assert!(has(&out, "feature.request"));
            let args = out
                .iter()
                .find(|a| a["capability"] == "memory.write")
                .unwrap()["args"]
                .clone();
            let command: coworld::guest::Command = serde_json::from_value(args).unwrap();
            if let coworld::guest::Command::Write {
                coworld,
                expected_revision,
                write,
            } = command
            {
                m.write(&coworld, expected_revision, write).unwrap();
            }
            assert_eq!(m.set_aside().len(), 1);
        }
    }
    assert!(!has(
        &r.send(USER, "user.request", json!({"intent":"advance"}))
            .unwrap(),
        "body.advance"
    ));
}
#[test]
fn paused_timer_is_rearmed_on_resume_and_still_audits() {
    let mut r = Rig::slow();
    r.verified(1, 0);
    r.send(
        COGLET,
        "slow.control",
        json!({"kind":"pause","lease":2,"cursor":{"mission":"build"}}),
    )
    .unwrap();
    r.now = 100;
    let id = r.timers[0]["id"].clone();
    assert!(!has(
        &r.send(SLOW, "runtime.timer", json!({"id":id})).unwrap(),
        "goal.audit"
    ));
    let n = r.timers.len();
    r.send(
        COGLET,
        "slow.control",
        json!({"kind":"resume","lease":3,"cursor":{"mission":"build"}}),
    )
    .unwrap();
    assert_eq!(r.timers.len(), n + 1);
    assert_eq!(r.timers.last().unwrap()["at"], 200);
    r.now = 200;
    assert!(has(
        &r.send(SLOW, "runtime.timer", json!({"id":id})).unwrap(),
        "goal.audit"
    ));
}
