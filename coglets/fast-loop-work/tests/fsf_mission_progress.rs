use coglet_fast_loop_work::{
    mission::{self, Config, State, TaskState},
    wake,
};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;
// Exercise the exact installed Fast Loop reducer without linking its engine-test
// dependencies into this standalone guest workspace.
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
        assert_eq!(
            op,
            Operation::Emit,
            "mission must never call a model or body host"
        );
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
        sim.files.insert(
            mission::CONFIG.into(),
            serde_json::to_vec(&Config {
                coglet: SLOW.into(),
                fast: FAST.into(),
                planner: PLAN.into(),
            })
            .unwrap(),
        );
        Self { sim, seq: 0 }
    }
    fn send(&mut self, source: &str, kind: &str, p: Value) -> Result<Vec<Value>, HostError> {
        self.seq += 1;
        let e:Event=serde_json::from_value(json!({"source":source,"kind":kind,"seq":self.seq,"logical_time":1,"correlation_id":CORR,"payload":p})).unwrap();
        // Model the runtime's atomic step overlay, including effect rollback.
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
    assert!(
        s.retired
            .unwrap()
            .tasks
            .iter()
            .all(|t| t.state == TaskState::Cancelled)
    );
    let mut stale = control("verified", "a", 1, 1);
    stale["evidence"] = json!({"placed":10});
    r.control(stale);
    assert_eq!(r.state().active.unwrap().progress.done, 0);
    // A fresh guest object (every wake) recovers the same durable cancellation.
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
        let report = a
            .iter()
            .find(|a| a["capability"] == "intent.report")
            .unwrap();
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
    }
}
#[test]
fn missing_receipts_and_failed_effects_cannot_publish_progress_or_replace_state() {
    let mut r = Rig::new();
    r.intent("replace", "a", tasks());
    r.control(control("acquired", "a", 1, 0));
    let before = r.sim.files.clone();
    assert!(
        r.send(FAST, "slow.control", control("verified", "a", 1, 1))
            .is_err()
    );
    assert_eq!(r.sim.files, before);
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
fn router() -> routing::Router {
    routing::Router(routing::Config {
        coglet: FAST.into(),
        user: PLAN.into(),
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
#[test]
fn real_fast_loop_cancellation_drains_before_replacement_acquisition() {
    let mut r = Rig::new();
    let router = router();
    let start = r
        .intent("replace", "a", tasks())
        .into_iter()
        .find(|a| a["capability"] == "slow.start")
        .unwrap();
    let acquired = fast(&mut r, &router, SLOW, "slow.start", start["args"].clone());
    let step = r.control(acquired[0]["args"].clone());
    let step = step
        .iter()
        .find(|a| a["capability"] == "slow.step")
        .unwrap();
    let work = fast(&mut r, &router, SLOW, "slow.step", step["args"].clone());
    assert!(cap(&work, "body.place"));
    let a = r.intent("replace", "b", tasks());
    let cancel = a.iter().find(|a| a["capability"] == "slow.cancel").unwrap();
    let pause = fast(&mut r, &router, SLOW, "slow.cancel", cancel["args"].clone());
    assert!(cap(&pause, "body.pause"));
    assert!(!cap(&pause, "slow.control"));
    let p = pause
        .iter()
        .find(|a| a["capability"] == "body.pause")
        .unwrap();
    let cancelled = fast(
        &mut r,
        &router,
        PLAN,
        "body.paused",
        json!({"lease":p["args"]["lease"],"pause_id":p["id"]}),
    );
    let next = r.control(cancelled[0]["args"].clone());
    assert!(cap(&next, "slow.start"));
    assert_eq!(
        router
            .load(&mut Context::new(&mut r.sim, 100, 1, 42))
            .unwrap()
            .mode,
        routing::Mode::Idle
    );
}
