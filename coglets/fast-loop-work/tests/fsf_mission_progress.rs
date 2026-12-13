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
const GATEWAY: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const CORR: &str = "11111111111111111111111111111111";
#[derive(Clone, Default)]
struct Sim {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Value>,
    llm: Option<Vec<Value>>,
    deny: bool,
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
        if op == Operation::Timer {
            return 0;
        }
        if op == Operation::Llm {
            self.llm
                .as_mut()
                .expect("LLM in a deterministic fixture")
                .push(coglet_types::decode_typed("abi::llm-request", b).unwrap());
            return 0;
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
    correlation: &'static str,
}
impl Rig {
    fn new() -> Self {
        let mut sim = Sim::default();
        let config = json!({"coglet":SLOW,"fast":FAST,"planner":PLAN});
        sim.files
            .insert(mission::CONFIG.into(), serde_json::to_vec(&config).unwrap());
        Self {
            sim,
            seq: 0,
            correlation: CORR,
        }
    }
    fn send(&mut self, source: &str, kind: &str, p: Value) -> Result<Vec<Value>, HostError> {
        self.seq += 1;
        let e:Event=serde_json::from_value(json!({"source":source,"kind":kind,"seq":self.seq,"logical_time":1,"correlation_id":self.correlation,"payload":p})).unwrap();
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
    let e:Event=serde_json::from_value(json!({"source":source,"kind":kind,"seq":r.seq,"logical_time":1,"correlation_id":r.correlation,"payload":p})).unwrap();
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
    fast_inbox(r, router, PLAN, "action.outcome", p)
}
fn inbox(r: &mut Rig, source: &str, kind: &str, p: Value) -> Value {
    let bytes = r.sim.files.entry("/data/inbox.jsonl".into()).or_default();
    let index = bytes.iter().filter(|b| **b == b'\n').count();
    let id = format!("{:032x}", index + 100);
    let row = json!({"index":index,"id":id,"sender":source,"event":{"source":source,"seq":r.seq+1,"kind":kind,"logical_time":1,"correlation_id":r.correlation,"payload":p}});
    bytes.extend(serde_json::to_vec(&row).unwrap());
    bytes.push(b'\n');
    json!({"index":index,"id":id})
}
fn fast_inbox(
    r: &mut Rig,
    router: &routing::Router,
    source: &str,
    kind: &str,
    p: Value,
) -> Vec<Value> {
    let wake = inbox(r, source, kind, p);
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
        llm_sender: GATEWAY.into(),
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
fn concierge_handoff_marks_only_the_duplicate_working_preamble() {
    let mut r = Rig::new();
    let router = router();
    r.sim.llm = Some(vec![]);
    let config =
        json!({"coglet":SLOW,"fast":FAST,"planner":PLAN,"gateway":GATEWAY,"skills":{"place":1}});
    r.sim
        .files
        .insert(mission::CONFIG.into(), serde_json::to_vec(&config).unwrap());
    const EARLIER: &str = "22222222222222222222222222222222";
    for (goal, correlation) in [("Draft", EARLIER), ("Build", CORR)] {
        r.correlation = correlation;
        fast(
            &mut r,
            &router,
            PLAN,
            "user.request",
            json!({"intent":goal}),
        );
        let request = r.sim.llm.as_ref().unwrap().last().unwrap()["id"].clone();
        let decision = json!({"face_reply":{"kind":"ack","text":"[concierge] I'll   do it. [concierge_acked]"},
            "route_slow":{"mode":"start","intent":goal,"context_hint":"Use the outline"}});
        let actions = fast_inbox(
            &mut r,
            &router,
            GATEWAY,
            "llm.reply",
            json!({"request_id":request,"status":"succeeded","output":{"text":decision.to_string()}}),
        );
        assert_eq!(action(&actions, "face.say")["args"]["text"], "I'll do it.");
        let route = action(&actions, "slow.route");
        assert_eq!(route["correlation_id"], correlation);
        let args = route["args"].clone();
        let count = r.sim.llm.as_ref().unwrap().len();
        r.send(PLAN, "slow.route", args.clone()).unwrap();
        assert_eq!(r.sim.llm.as_ref().unwrap().len(), count);
        assert!(r.send(FAST, "slow.route", args).unwrap().is_empty());
        assert_eq!(r.sim.llm.as_ref().unwrap().len(), count + 1);
    }
    let calls = r.sim.llm.as_ref().unwrap();
    let (first, second) = (&calls[1], &calls[3]);
    assert_eq!(first["input"]["system"], second["input"]["system"]);
    assert!(
        second["input"]["system"]
            .as_str()
            .unwrap()
            .contains(r#""place":1"#)
    );
    assert_ne!(first["input"]["user"], second["input"]["user"]);
    let user: Value = serde_json::from_str(second["input"]["user"].as_str().unwrap()).unwrap();
    assert_eq!(
        user,
        json!({"mode":"start","intent":"Build","context_hint":"Use the outline","active":null})
    );
    assert_eq!(second["correlation_id"], CORR);
    let plan =
        json!({"total":10,"unit":"blocks","phase":"placing","evidence":"placed","tasks":tasks()});
    let id = second["id"].as_str().unwrap().to_owned();
    let reply = json!({"request_id":id,"status":"succeeded","output":{"text":plan.to_string()}});
    assert!(
        r.send(GATEWAY, "llm.reply", reply.clone())
            .unwrap()
            .is_empty()
    );
    let wake = inbox(&mut r, GATEWAY, "llm.reply", reply);
    let out = r.send(SLOW, "runtime.inbox", wake.clone()).unwrap();
    assert!(cap(&out, "slow.start"));
    let report = action(&out, "intent.report");
    assert_eq!(report["correlation_id"], CORR);
    assert_eq!(report["args"]["concierge_acked"], true);
    assert_eq!(report["args"]["intent"], "Build");
    assert!(r.send(SLOW, "runtime.inbox", wake).unwrap().is_empty());
    assert!(cap(&r.control(control("acquired", &id, 1, 0)), "slow.step"));
    let mut verified = control("verified", &id, 1, 1);
    verified["evidence"] = json!({"placed":3});
    let out = r.control(verified);
    let report = action(&out, "intent.report");
    assert!(report["args"].get("concierge_acked").is_none());
    assert_eq!(report["args"]["progress"]["done"], 3);
}
