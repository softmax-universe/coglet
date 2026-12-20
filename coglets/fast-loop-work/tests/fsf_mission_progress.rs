use coglet_fast_loop_work::{
    mission::{self, State, TaskState},
    wake,
};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[allow(dead_code)]
#[path = "../../fast-loop/src/routing.rs"]
mod routing;
const SLOW: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FAST: &str = "coglet:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PLAN: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const CORR: &str = "11111111111111111111111111111111";
#[derive(Clone, Default)]
struct Sim {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Value>,
    deny: bool,
    llm: Vec<Value>,
    timers: Vec<Value>,
}
impl Host for Sim {
    fn read_file_range(
        &mut self,
        p: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).map(|b| {
            let at = (offset as usize).min(b.len());
            b[at..at.saturating_add(limit).min(b.len())].to_vec()
        }))
    }
    fn call(&mut self, op: Operation, b: &[u8]) -> i32 {
        match op {
            Operation::Timer => {
                self.timers
                    .push(coglet_types::decode_typed("abi::timer-request", b).unwrap());
                return 0;
            }
            Operation::Llm => {
                self.llm
                    .push(coglet_types::decode_typed("abi::llm-request", b).unwrap());
                return 0;
            }
            _ => {}
        }
        assert_eq!(op, Operation::Emit, "no model/body host calls");
        if self.deny {
            return 2;
        }
        self.actions
            .push(coglet_types::decode_typed("common::action", b).unwrap());
        0
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).cloned())
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), b.into());
        Ok(())
    }
}
struct Rig {
    sim: Sim,
    seq: u64,
}
impl Rig {
    fn new() -> Self {
        let mut sim = Sim::default();
        let config = json!({"coglet":SLOW,"fast":FAST,"planner":PLAN});
        sim.files
            .insert(mission::CONFIG.into(), serde_json::to_vec(&config).unwrap());
        Self { sim, seq: 0 }
    }
    fn send(&mut self, source: &str, kind: &str, p: Value) -> Result<Vec<Value>, HostError> {
        self.seq += 1;
        let e:Event=serde_json::from_value(json!({"source":source,"kind":kind,"seq":self.seq,"logical_time":1,"correlation_id":CORR,"payload":p})).unwrap();
        let mut staged = self.sim.clone();
        let at = staged.actions.len();
        wake(&mut Context::new(&mut staged, self.seq, 1, 42), &[e])?;
        let a = staged.actions[at..].to_vec();
        self.sim = staged;
        Ok(a)
    }
    fn intent(&mut self, mode: &str, id: &str, tasks: Value) -> Vec<Value> {
        let request = format!("r{}", self.seq + 1);
        self.send(PLAN,"slow.intent",json!({"request":request,"reconciliation":mode,"mission":id,"intent":"build","total":10,"unit":"blocks","phase":"placing","evidence":"placed","tasks":tasks})).unwrap()
    }
    fn control(&mut self, p: Value) -> Vec<Value> {
        self.send(FAST, "slow.control", p).unwrap()
    }
    fn state(&self) -> State {
        serde_json::from_slice(&self.sim.files[mission::STATE]).unwrap()
    }
}
#[test]
fn verified_control_transition_audits_tautology_and_replayed_or_foreign_controls_do_not_count() {
    let mut r = Rig::new();
    r.sim.files.insert(mission::CONFIG.into(),serde_json::to_vec(&json!({"coglet":SLOW,"fast":FAST,"planner":PLAN,"window_steps":64,"window_us":1000000})).unwrap());
    let tasks: Vec<Value> = (0..25)
        .map(|n| json!({"id":format!("t{n}"),"skill":"place"}))
        .collect();
    r.intent("replace", "a", json!(tasks));
    r.control(control("acquired", "a", 1, 0));
    for n in 1..=21 {
        let mut p = control("verified", "a", 1, n);
        p["receipt_id"] = json!(format!("{n:032x}"));
        p["evidence"] = json!({"placed":0});
        p["transition"] = json!({"command":if n==1 {"clock"}else{"place"},
            "expected":{"predicate":"Changed","pointer":if n==1 {"/tick"}else{"/placed"}},
            "before":{"tick":n,"placed":0},"after":{"tick":n+1,"placed":1}});
        assert!(r.send(PLAN, "slow.control", p.clone()).unwrap().is_empty());
        let out = r.control(p.clone());
        assert_eq!(cap(&out, "goal.audit"), n == 21);
        r.control(p);
    }
    let w = r.state().active.unwrap().watchdog;
    assert!(w.audited);
    assert_eq!(w.tautologies, vec!["clock"]);
}
fn tasks() -> Value {
    json!([{"id":"one","skill":"place"},{"id":"two","skill":"place"}])
}
fn control(kind: &str, id: &str, lease: u64, step: u64) -> Value {
    json!({"kind":kind,"lease":lease,"cursor":{"mission":id,"verified_step":step,"uncertain":false}})
}
fn cap(a: &[Value], name: &str) -> bool {
    a.iter().any(|a| a["capability"] == name)
}
#[test]
fn reconciliation_replaces_atomically_and_waits_for_physical_cancellation() {
    let mut r = Rig::new();
    assert!(cap(&r.intent("replace", "a", tasks()), "slow.start"));
    assert!(cap(&r.control(control("acquired", "a", 1, 0)), "slow.step"));
    let a = r.intent("query", "a", json!([]));
    assert!(a.iter().all(|a| a["capability"] == "intent.report"));
    r.intent("extend", "a", json!([{"id":"three","skill":"place"}]));
    assert_eq!(r.state().active.unwrap().tasks.len(), 3);
    let a = r.intent("replace", "b", tasks());
    assert!(cap(&a, "slow.cancel"));
    assert!(!cap(&a, "slow.start"));
    let s = r.state();
    assert_eq!(s.active.unwrap().id, "b");
    let old = s.retired.unwrap();
    assert!(old.tasks.iter().all(|t| t.state == TaskState::Cancelled));
    let mut stale = control("verified", "a", 1, 1);
    stale["evidence"] = json!({"placed":10});
    r.control(stale);
    assert_eq!(r.state().active.unwrap().progress.done, 0);
    assert!(cap(
        &r.control(json!({"kind":"cancelled","mission":"a","lease":2})),
        "slow.start"
    ));
    assert!(cap(&r.control(control("acquired", "b", 3, 0)), "slow.step"));
    let a = r.intent("preempt_pause", "b", json!([]));
    assert!(cap(&a, "slow.cancel"));
    assert!(r.state().active.unwrap().paused);
    r.control(json!({"kind":"cancelled","mission":"b","lease":4}));
    assert_eq!(r.state().active.unwrap().status, "needs_help");
}
#[test]
fn receipt_progress_is_exact_once_and_never_counts_dispatch_or_ui_claims() {
    for field in ["changed", "cleared", "placed", "collected"] {
        let released = field != "changed";
        let mut r = Rig::new();
        let u = json!({"request":"req","reconciliation":"replace","mission":"a","intent":"build","total":10,"unit":"blocks","phase":"placing","evidence":field,"tasks":tasks()});
        r.send(PLAN, "slow.intent", u).unwrap();
        r.control(control("acquired", "a", 1, 0));
        assert_eq!(r.state().active.unwrap().progress.done, 0);
        let mut p = control("verified", "a", 1, 1);
        p["evidence"] = json!({field:3});
        p["receipt_id"] = json!("2".repeat(32));
        assert!(r.send(PLAN, "slow.control", p.clone()).unwrap().is_empty());
        let a = r.control(p.clone());
        let report = action(&a, "intent.report");
        assert_eq!(
            report["args"]["progress"],
            json!({"done":3,"total":10,"unit":"blocks","phase":"placing"})
        );
        r.control(p);
        assert_eq!(r.state().active.unwrap().progress.done, 3);
        let mut p = control("verified", "a", 1, 2);
        p["evidence"] = json!({field:7});
        p["receipt_id"] = json!("3".repeat(32));
        let a = r.control(p);
        assert!(cap(&a, "slow.release"));
        assert_eq!(r.state().active.unwrap().status, "done");
        if released {
            r.control(control("released", "a", 2, 2)); // Stale lease cannot release custody.
            assert_eq!(r.state().active.unwrap().lease, Some(1));
            r.control(control("released", "a", 1, 2));
            assert_eq!(r.state().active.unwrap().lease, None);
        }
        let replacement = r.intent("replace", "b", tasks());
        assert_eq!(cap(&replacement, "slow.cancel"), !released);
        assert_eq!(cap(&replacement, "slow.start"), released);
        assert!(!replacement.iter().any(|a| a["args"]["status"] == "failed"));
    }
}
#[test]
fn missing_receipts_and_failed_effects_cannot_publish_progress_or_replace_state() {
    let mut r = Rig::new();
    r.intent("replace", "a", tasks());
    r.control(control("acquired", "a", 1, 0));
    let missing = r.send(FAST, "slow.control", control("verified", "a", 1, 1));
    assert!(cap(&missing.unwrap(), "intent.report"));
    assert_eq!(r.state().active.unwrap().status, "needs_help");
    r.sim.deny = true;
    let n = r.sim.actions.len();
    let p = json!({"request":"new","reconciliation":"replace","mission":"b","intent":"build","total":10,"unit":"blocks","phase":"placing","evidence":"placed","tasks":tasks()});
    assert!(r.send(PLAN, "slow.intent", p).is_err());
    assert_eq!(r.sim.actions.len(), n);
    assert_eq!(r.state().active.unwrap().id, "a");
}
fn fast(r: &mut Rig, router: &routing::Router, source: &str, kind: &str, p: Value) -> Vec<Value> {
    r.seq += 1;
    let e:Event=serde_json::from_value(json!({"source":source,"kind":kind,"seq":r.seq,"logical_time":1,"correlation_id":CORR,"payload":p})).unwrap();
    let at = r.sim.actions.len();
    router
        .wake(&mut Context::new(&mut r.sim, r.seq, 1, 42), &[e])
        .unwrap();
    r.sim.actions[at..].to_vec()
}
fn deliver(r: &mut Rig, a: &[Value]) -> Vec<Value> {
    r.control(action(a, "slow.control")["args"].clone())
}
fn action(a: &[Value], name: &str) -> Value {
    a.iter().find(|a| a["capability"] == name).unwrap().clone()
}
fn receipt(r: &mut Rig, router: &routing::Router, a: &Value, mut p: Value) -> Vec<Value> {
    p["id"] = a["id"].clone();
    p["correlation_id"] = json!(CORR);
    let bytes = r.sim.files.entry("/data/inbox.jsonl".into()).or_default();
    let index = bytes.iter().filter(|b| **b == b'\n').count();
    let id = format!("{:032x}", index + 100);
    let row = json!({"index":index,"id":id,"sender":PLAN,"event":{"source":PLAN,"seq":r.seq+1,"kind":"action.outcome","logical_time":1,"correlation_id":CORR,"payload":p}});
    bytes.extend(serde_json::to_vec(&row).unwrap());
    bytes.push(b'\n');
    let wake = json!({"index":index,"id":id});
    fast(r, router, FAST, "runtime.inbox", wake)
}
fn start(r: &mut Rig, router: &routing::Router) -> Value {
    let a = action(&r.intent("replace", "a", tasks()), "slow.start");
    let a = fast(r, router, SLOW, "slow.start", a["args"].clone());
    action(&r.control(a[0]["args"].clone()), "slow.step")["args"].clone()
}
fn drive(r: &mut Rig, router: &routing::Router, a: &[Value], cap: &str) -> Vec<Value> {
    fast(r, router, SLOW, cap, action(a, cap)["args"].clone())
}
fn ack(r: &mut Rig, router: &routing::Router, a: &[Value]) -> Vec<Value> {
    let p = action(a, "body.pause");
    let p = json!({"lease":p["args"]["lease"],"pause_id":p["id"]});
    fast(r, router, PLAN, "body.paused", p)
}
fn refused_pause(r: &mut Rig, router: &routing::Router, a: &[Value]) -> Vec<Value> {
    let failure = json!({"status":"failed","error":{"code":"conflict","message":"refused","retryable":false}});
    receipt(r, router, &action(a, "body.pause"), failure)
}
fn router() -> routing::Router {
    routing::Router(routing::Config {
        coglet: FAST.into(),
        user: PLAN.into(),
        llm_sender: "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd".into(),
        world: PLAN.into(),
        slow: SLOW.into(),
        body: PLAN.into(),
        skills: vec![routing::Skill {
            trigger: "place".into(),
            capability: "body.place".into(),
            args: BTreeMap::new(),
            priority: 0,
            preserves_cursor: true,
            expected: coglet_fast_loop::policy::ExpectedResult::Changed {
                pointer: "/placed".into(),
            },
        }],
        action_deadline_us: 1000,
        fast_hedge_ms: 1500,
    })
}
fn reflex_router(preserves: bool) -> routing::Router {
    let mut router = router();
    let mut reflex = router.0.skills[0].clone();
    reflex.trigger = "dodge".into();
    reflex.priority = 1;
    reflex.preserves_cursor = preserves;
    router.0.skills.push(reflex);
    router
}
fn dodge(r: &mut Rig, router: &routing::Router) -> Vec<Value> {
    fast(r, router, PLAN, "user.request", json!({"intent":"dodge"}))
}
#[test]
fn real_fast_loop_cancellation_drains_before_replacement_acquisition() {
    let mut r = Rig::new();
    let router = reflex_router(true);
    let step = start(&mut r, &router);
    let work = fast(&mut r, &router, SLOW, "slow.step", step);
    assert!(cap(&work, "body.place"));
    let a = r.intent("replace", "b", tasks());
    let pause = drive(&mut r, &router, &a, "slow.cancel");
    assert!(cap(&pause, "body.pause"));
    assert!(!cap(&pause, "slow.control"));
    let refused = refused_pause(&mut r, &router, &pause);
    let failed = action(&refused, "slow.control");
    assert_eq!(failed["args"]["kind"], "cancellation_failed");
    assert!(!cap(&r.control(failed["args"].clone()), "slow.cancel"));
    assert_eq!(r.state().active.unwrap().status, "needs_help");
    let blocked = dodge(&mut r, &router);
    assert!(blocked.iter().all(|a| a["capability"] == "slow.route"));
    assert!(!cap(&r.intent("query", "b", json!([])), "slow.cancel"));
    let retry = r.intent("extend", "b", json!([]));
    let retry = action(&retry, "slow.cancel");
    assert_eq!(retry["args"]["mission"], "a");
    assert_eq!(r.state().active.unwrap().id, "b");
    let replacement = r.intent("replace", "c", tasks());
    assert!(!cap(&replacement, "slow.cancel"));
    assert!(!cap(&replacement, "slow.start"));
    assert_eq!(r.state().retired.unwrap().id, "a");
    assert_eq!(r.state().cancelling.as_deref(), Some("a"));
    let pause = fast(&mut r, &router, SLOW, "slow.cancel", retry["args"].clone());
    let cancelled = ack(&mut r, &router, &pause);
    let next = r.control(cancelled[0]["args"].clone());
    assert!(cap(&next, "slow.start"));
    assert_eq!(action(&next, "slow.start")["args"]["mission"], "c");
    assert!(r.state().cancelling.is_none());
    let state = router
        .load(&mut Context::new(&mut r.sim, 100, 1, 42))
        .unwrap();
    assert_eq!(state.mode, routing::Mode::Idle);
}
#[test]
fn dispatched_nonentry_survives_pause_resume_but_duplicates_never_reject_inflight() {
    for (late, evidence) in [false, true].into_iter().flat_map(|late| {
        [json!({"placed":3}), Value::Null, json!({"placed":11})].map(|e| (late, e))
    }) {
        let mut r = Rig::new();
        let router = reflex_router(true);
        let step = start(&mut r, &router);
        let pause = dodge(&mut r, &router);
        let rejected = fast(&mut r, &router, SLOW, "slow.step", step.clone());
        let rejected = action(&rejected, "slow.control")["args"].clone();
        assert_eq!(
            rejected,
            json!({"kind":"not_entered","mission":"a","lease":step["lease"],"step":1,"retryable":true})
        );
        if !late {
            r.control(rejected.clone());
        }
        deliver(&mut r, &pause);
        let reflex = ack(&mut r, &router, &pause);
        let result = json!({"status":"succeeded","result":{"state":{"placed":1}}});
        let body = action(&reflex, "body.place");
        let available = receipt(&mut r, &router, &body, result);
        let resume = deliver(&mut r, &available);
        let resumed = drive(&mut r, &router, &resume, "slow.resume");
        let mut next = deliver(&mut r, &resumed);
        if late {
            next = r.control(rejected.clone());
        }
        let next = action(&next, "slow.step")["args"].clone();
        let work = fast(&mut r, &router, SLOW, "slow.step", next.clone());
        for uncertain in [false, true] {
            if uncertain {
                let pause = dodge(&mut r, &router);
                deliver(&mut r, &pause);
            }
            let duplicate = fast(&mut r, &router, SLOW, "slow.step", next.clone());
            assert!(!cap(&duplicate, "slow.control"));
        }
        r.control(rejected); // Old-lease nonentry cannot consume the resumed attempt.
        assert_eq!(r.state().active.unwrap().tasks[0].state, TaskState::Running);
        let result =
            json!({"status":"succeeded","result":{"state":{"placed":4},"evidence":evidence}});
        let body = action(&work, "body.place");
        let verified = receipt(&mut r, &router, &body, result);
        deliver(&mut r, &verified);
        let m = r.state().active.unwrap();
        assert_eq!(m.step, 1);
        let expected = match evidence["placed"].as_u64() {
            Some(3) => (3, "working"),
            _ => (0, "needs_help"),
        };
        assert_eq!((m.progress.done, m.status.as_str()), expected);
    }
}
#[test]
fn missing_skill_and_no_repeat_are_terminal_nonentry_not_retry_loops() {
    for missing in [false, true] {
        let mut r = Rig::new();
        let router = router();
        let mut step = start(&mut r, &router);
        if missing {
            step["skill"] = json!("absent");
        } else {
            let mut s: Value = serde_json::from_slice(&r.sim.files[routing::STATE_PATH]).unwrap();
            s["forbidden"] = json!([coglet_fast_loop::policy::hash(
                &json!({"op":"body.place","args":{},"state":null})
            )
            .unwrap()]);
            r.sim
                .files
                .insert(routing::STATE_PATH.into(), serde_json::to_vec(&s).unwrap());
        }
        let rejected = fast(&mut r, &router, SLOW, "slow.step", step);
        let reply = action(&rejected, "slow.control")["args"].clone();
        assert_eq!(reply["retryable"], false);
        assert!(!cap(&r.control(reply.clone()), "slow.step"));
        assert!(!cap(&r.control(reply), "slow.step"));
        assert_eq!(r.state().active.unwrap().status, "needs_help");
    }
}
#[test]
fn standalone_reflex_refuses_start_and_detached_cancel_without_stranding_mission() {
    for (detached, request) in [(false, "slow.start"), (true, "slow.cancel")] {
        let mut r = Rig::new();
        let router = reflex_router(false);
        if detached {
            start(&mut r, &router);
            let pause = dodge(&mut r, &router);
            deliver(&mut r, &pause);
            let work = ack(&mut r, &router, &pause);
            let result = json!({"status":"succeeded","result":{"state":{"placed":1}}});
            let done = receipt(&mut r, &router, &action(&work, "body.place"), result);
            deliver(&mut r, &done);
        }
        let work = dodge(&mut r, &router);
        if !detached {
            let a = r.intent("replace", "a", tasks());
            let refused = drive(&mut r, &router, &a, "slow.start");
            deliver(&mut r, &refused);
            assert_eq!(r.state().active.unwrap().status, "needs_help");
            assert!(!cap(&r.intent("query", "a", json!([])), "slow.start"));
        }
        let a = r.intent("replace", "b", tasks());
        let refused = drive(&mut r, &router, &a, request);
        assert!(!cap(&refused, "body.pause"));
        deliver(&mut r, &refused);
        assert_eq!(r.state().active.unwrap().status, "needs_help");
        let result = json!({"status":"succeeded","result":{"state":{"placed":2}}});
        receipt(&mut r, &router, &action(&work, "body.place"), result);
        let retry = r.intent("extend", "b", json!([]));
        let start = if detached {
            let cancelled = drive(&mut r, &router, &retry, "slow.cancel");
            deliver(&mut r, &cancelled)
        } else {
            retry
        };
        let acquired = drive(&mut r, &router, &start, "slow.start");
        assert!(cap(&deliver(&mut r, &acquired), "slow.step"));
    }
}
#[test]
fn refused_reflex_fence_reports_help_without_losing_mission_identity() {
    let mut r = Rig::new();
    let router = reflex_router(true);
    let step = start(&mut r, &router);
    fast(&mut r, &router, SLOW, "slow.step", step);
    let pause = dodge(&mut r, &router);
    deliver(&mut r, &pause);
    let refused = refused_pause(&mut r, &router, &pause);
    assert!(cap(&deliver(&mut r, &refused), "intent.report"));
    let m = r.state().active.unwrap();
    assert_eq!(
        (m.id.as_str(), m.status.as_str(), m.progress.done),
        ("a", "needs_help", 0)
    );
    for _ in 0..2 {
        let pause = dodge(&mut r, &router);
        let refused = refused_pause(&mut r, &router, &pause);
        assert!(!cap(&refused, "slow.control"));
        assert!(!cap(&refused, "body.place"));
    }
    assert!(
        r.control(json!({"kind":"preempted","mission":null,"cursor":null}))
            .is_empty()
    );
    assert_eq!(r.state().seen[FAST], r.seq);
}

#[test]
fn public_guest_wake_dispatches_many_bodies_and_runs_the_worker_role() {
    use coglet_fast_loop_work::many;
    let (worker, memory, factory) = (
        format!("coglet:{}", "d".repeat(64)),
        format!("coglet:{}", "e".repeat(64)),
        format!("coglet:{}", "f".repeat(64)),
    );
    let body = format!("surface:{}", "d".repeat(64));
    let mut r = Rig::new();
    r.sim.files.remove(mission::CONFIG);
    let config = json!({"brain":{"fast":FAST,"slow":PLAN,"face":SLOW,
        "factory":factory,"memory":memory},"workers":[{"coglet":worker,"body":body,"skills":["build"]}]});
    r.sim
        .files
        .insert(many::CONFIG.into(), serde_json::to_vec(&config).unwrap());
    let a = r
        .send(
            PLAN,
            "many.submit",
            json!({"parcels":[{"id":"p","skill":"build",
        "region":{"space":"world","min":[0,0,0],"max":[1,1,1]},"resources":[]}]}),
        )
        .unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!(a[0]["capability"], "worker.assign");
    let assignment = a[0]["args"].clone();
    let mut limb = Rig::new();
    limb.sim.files.remove(mission::CONFIG);
    let config =
        json!({"coglet":worker,"dispatcher":FAST,"memory":memory,"body":body,"skills":["build"]});
    limb.sim.files.insert(
        many::WORKER_CONFIG.into(),
        serde_json::to_vec(&config).unwrap(),
    );
    let a = limb.send(FAST, "worker.assign", assignment).unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!(a[0]["capability"], "body.work");
    assert!(!limb.sim.files.contains_key(many::STATE));
    assert!(
        !limb
            .sim
            .files
            .contains_key(coglet_fast_loop_work::MEMORY_STATE_PATH)
    );
}

#[test]
fn completion_writer_uses_inventory_gain_even_when_initial_total_is_sufficient() {
    for (inventory, complete) in [
        (json!({"parts": 10}), false),
        (json!({"parts": 10, "other": 13}), false),
        (json!({"parts": 11}), false),
        (json!({"parts": 13}), true),
        (Value::Null, false),
    ] {
        let mut r = Rig::new();
        let router = router();
        fast(
            &mut r,
            &router,
            PLAN,
            "world.observation",
            json!({"state":{"placed":0,"inventory":{"parts":10}}}),
        );
        let initial = r.send(PLAN, "slow.intent", json!({
            "request":"req","reconciliation":"replace","mission":"a","intent":"collect parts",
            "total":3,"unit":"parts","phase":"collecting","evidence":"collected",
            "tasks":[{"id":"one","skill":"place"}]
        })).unwrap();
        let acquired = drive(&mut r, &router, &initial, "slow.start");
        let step = deliver(&mut r, &acquired);
        let action = action(&drive(&mut r, &router, &step, "slow.step"), "body.place");
        let verified = receipt(
            &mut r,
            &router,
            &action,
            json!({"status":"succeeded","result":{
                "state":{"placed":1,"inventory":inventory},"evidence":{"collected":3}
            }}),
        );
        let out = deliver(&mut r, &verified);
        let m = r.state().active.unwrap();
        assert_eq!(m.progress.done, if complete { 3 } else { 0 });
        assert_eq!(m.status, if complete { "done" } else { "needs_help" });
        assert_eq!(
            m.tasks[0].state,
            if complete {
                TaskState::Done
            } else {
                TaskState::Cancelled
            }
        );
        assert!(cap(&out, "slow.release"));
        assert!(cap(&out, "intent.report"));
        assert!(receipt(&mut r, &router, &action,
            json!({"status":"succeeded","result":{"state":{"placed":2,"inventory":{"parts":20}},"evidence":{"collected":3}}})).is_empty());
    }
}

const GATEWAY: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";

impl Rig {
    fn gateway(&mut self, source: &str, kind: &str, correlation: &str, p: Value, now: u64) {
        self.seq += 1;
        let inbox = self
            .sim
            .files
            .entry("/data/inbox.jsonl".into())
            .or_default();
        let index = inbox.iter().filter(|b| **b == b'\n').count();
        let id = format!("{index:032x}");
        let row = json!({"index":index,"id":id,"sender":source,"event":{
            "source":source,"seq":self.seq,"kind":kind,"logical_time":now,
            "correlation_id":correlation,"payload":p
        }});
        inbox.extend(serde_json::to_vec(&row).unwrap());
        inbox.push(b'\n');
        let e = serde_json::from_value(json!({
            "source":SLOW,"seq":self.seq,"kind":"runtime.inbox","logical_time":now,
            "correlation_id":correlation,"payload":{"index":index,"id":id}
        }))
        .unwrap();
        wake(&mut Context::new(&mut self.sim, self.seq, now, 42), &[e]).unwrap();
    }

    fn planner_route(&mut self, mode: &str, corr: &str, now: u64) {
        self.gateway(
            FAST,
            "slow.route",
            corr,
            json!({
                "reason":"concierge","mode":mode,"intent":"place parts","context_hint":"","stop_epoch":0,
                "concierge_acked":true,"concierge_reply":"I'll take care of it."
            }),
            now,
        );
    }

    fn timeout(&mut self, source: &str, timer: &Value) {
        self.seq += 1;
        let now = timer["at"].as_u64().unwrap();
        let e = serde_json::from_value(json!({
            "source":source,"seq":self.seq,"kind":"runtime.timer","logical_time":now,
            "correlation_id":timer["id"],"payload":timer
        }))
        .unwrap();
        wake(&mut Context::new(&mut self.sim, self.seq, now, 42), &[e]).unwrap();
    }
}

#[test]
fn third_matched_turn_timeout_rotates_local_context_and_fences_late_replies() {
    let mut r = Rig::new();
    let config = json!({"coglet":SLOW,"fast":FAST,"planner":PLAN,
                        "gateway":GATEWAY,"skills":{"place":1}});
    r.sim
        .files
        .insert(mission::CONFIG.into(), serde_json::to_vec(&config).unwrap());
    let plan = json!({"total":3,"unit":"parts","phase":"placing","evidence":"placed",
                      "tasks":[{"id":"one","skill":"place"}]})
    .to_string();
    let success = |id: &Value| json!({"status":"succeeded","request_id":id,"output":{"text":plan}});
    let prompt = |req: &Value| {
        serde_json::from_str::<Value>(req["input"]["user"].as_str().unwrap()).unwrap()
    };
    r.planner_route("start", CORR, 1);
    let first = r.sim.llm.last().unwrap()["id"].clone();
    r.gateway(GATEWAY, "llm.reply", CORR, success(&first), 2);
    let original = r.state().active.unwrap();
    assert_eq!(
        action(&r.sim.actions, "slow.start")["args"]["stop_epoch"],
        0
    );
    for i in 2..=4 {
        let correlation = format!("{i:032x}");
        let now = (i - 2) * 60_000_010 + 3;
        r.planner_route("steer", &correlation, now);
        let request = r.sim.llm.last().unwrap().clone();
        assert_eq!(prompt(&request)["previous_plan"], plan);
        let timer = r.sim.timers.last().unwrap().clone();
        if i == 2 {
            r.timeout(PLAN, &timer);
            let state: Value = serde_json::from_slice(&r.sim.files[mission::STATE]).unwrap();
            assert_eq!(state["planning"]["id"], request["id"]);
        }
        r.timeout(SLOW, &timer);
        let at = timer["at"].as_u64().unwrap();
        r.gateway(
            GATEWAY,
            "llm.reply",
            &correlation,
            success(&request["id"]),
            at + 1,
        );
        let count = r.sim.llm.len();
        r.planner_route("steer", &correlation, at + 2);
        assert_eq!(r.sim.llm.len(), count);
    }
    r.planner_route("steer", &format!("{:032x}", 5), 180_000_040);
    let current = r.sim.llm.last().unwrap().clone();
    assert_eq!(prompt(&current)["local_session_epoch"], 1);
    assert!(prompt(&current)["previous_plan"].is_null());
    assert_ne!(current["id"], first);
    let preserved = r.state().active.unwrap();
    assert_eq!(
        (preserved.id, preserved.tasks, preserved.progress),
        (original.id.clone(), original.tasks, original.progress)
    );
    r.planner_route("cancel", &format!("{:032x}", 6), 180_000_041);
    let cancel = action(&r.sim.actions, "slow.cancel");
    assert_eq!(cancel["args"]["mission"], original.id);
    r.gateway(
        GATEWAY,
        "llm.reply",
        &format!("{:032x}", 5),
        success(&current["id"]),
        180_000_042,
    );
    assert_eq!(r.state().cancelling, Some(original.id));
}
