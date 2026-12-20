//! Offline receipt/body custody through the real Router wake and persisted files.
use coglet_fast_loop::policy::ExpectedResult;
use coglet_fast_loop_reference::routing::{STATE_PATH, State, safety, skill_scope};
use coglet_fast_loop_reference::{BODY, COGLET, SLOW, USER, live_driver};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;
const CORR: &str = "00000000000000000000000000000001";
#[derive(Clone, Default)]
struct Rig {
    files: BTreeMap<String, Vec<u8>>,
    seq: u64,
    actions: Vec<Value>,
}
impl Host for Rig {
    fn call(&mut self, op: Operation, b: &[u8]) -> i32 {
        assert_eq!(
            op,
            Operation::Emit,
            "no provider, timer or external operations"
        );
        self.actions
            .push(coglet_types::decode_typed("common::action", b).unwrap());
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
fn router() -> coglet_fast_loop_reference::routing::Router {
    let mut r = live_driver();
    let mut second =
        r.0.skills
            .iter()
            .find(|k| k.trigger == "advance")
            .unwrap()
            .clone();
    second.trigger = "finish".into();
    second.capability = "body.finish".into();
    second.expected = ExpectedResult::Equals {
        pointer: "/done".into(),
        value: json!(true),
    };
    r.0.skills.push(second);
    r
}
impl Rig {
    fn file(&mut self, p: &str, v: Value) {
        self.files.insert(p.into(), serde_json::to_vec(&v).unwrap());
    }
    fn value(&self, p: &str) -> Value {
        serde_json::from_slice(&self.files[p]).unwrap()
    }
    fn new() -> Self {
        let mut r = Self::default();
        let delta = json!({"world":{"predicate":"Equals","pointer":"/position","value":1},"evidence":{"verified":1}});
        let config = json!({"memory":"memory:test","coworld":"test","skills":{
            "advance":{"version":1,"delta":delta},"finish":{"version":1,"delta":delta}, "stop":{"version":1,"delta":delta}}});
        r.file(safety::CONFIG, config.clone());
        let mut ss = safety::State::default();
        ss.configure(Some(serde_json::to_vec(&config).unwrap()))
            .unwrap();
        ss.install(safety::Snapshot {
            coworld: "test".into(),
            revision: 1,
            world: json!({"position":1}),
            set_aside: vec![],
            receipt_id: None,
        })
        .unwrap();
        let mut s = serde_json::to_value(State::default()).unwrap();
        s["safety"] = serde_json::to_value(ss).unwrap();
        s["world"] = json!({"position":0});
        r.file(STATE_PATH, s);
        let scope = json!({"adapter_kinds":["body"],"domain_tags":["test"]});
        let record = json!({"revision":1,"verified_revision":1,"scope":scope});
        r.file(skill_scope::CATALOG_PATH,json!({"context":{"adapter_kinds":["body"],"domain_tags":["test"],"capabilities":["body.advance","body.finish"],"facts":[]},
            "skills":{"advance":record,"finish":record,"stop":record},"composites":{"pair":{"members":["advance","finish"],"scope":scope}}}));
        r.send(SLOW, "slow.start", json!({"mission":"build"}));
        r
    }
    fn send(&mut self, source: &str, kind: &str, p: Value) -> Vec<Value> {
        self.seq += 1;
        let e:Event=serde_json::from_value(json!({"source":source,"seq":self.seq,"kind":kind,"logical_time":self.seq,"correlation_id":CORR,"payload":p})).unwrap();
        self.event(e)
    }
    fn event(&mut self, e: Event) -> Vec<Value> {
        let mut next = self.clone();
        next.actions.clear();
        router()
            .wake(&mut Context::new(&mut next, self.seq, self.seq, 42), &[e])
            .unwrap();
        let out = next.actions.clone();
        *self = next;
        out
    }
    fn step(&mut self, step: u64, member: u64) -> Vec<Value> {
        self.send(
            SLOW,
            "slow.step",
            json!({"mission":"build","lease":1,"step":step,"bundle":"pair","member":member}),
        )
    }
    fn receipt(&mut self, a: &Value, status: &str, state: Value) -> Vec<Value> {
        if status == "succeeded" {
            let old = self.value(STATE_PATH)["safety"]["snapshot"]["revision"]
                .as_u64()
                .unwrap();
            self.send(
                "memory:test",
                "memory.snapshot",
                json!({"coworld":"test","revision":old+1,
                "world":{"position":1},"set_aside":[],"receipt_id":a["id"]}),
            );
        }
        self.receipt_from(a, status, state, BODY, CORR)
    }
    fn receipt_from(
        &mut self,
        a: &Value,
        status: &str,
        state: Value,
        source: &str,
        corr: &str,
    ) -> Vec<Value> {
        self.seq += 1;
        let bytes = self.files.entry("/data/inbox.jsonl".into()).or_default();
        let index = bytes.iter().filter(|b| **b == b'\n').count();
        let id = format!("{:032x}", index + 20);
        let row = json!({"index":index,"id":id,"sender":source,"event":{"source":source,"seq":self.seq,"kind":"action.outcome","logical_time":self.seq,"correlation_id":corr,
            "payload":{"id":a["id"],"correlation_id":corr,"status":status,"result":{"state":state,"evidence":{"verified":1}}}}});
        let mut row = row;
        if status == "failed" {
            row["event"]["payload"]
                .as_object_mut()
                .unwrap()
                .remove("result");
            row["event"]["payload"]["error"] =
                json!({"code":"conflict","message":"occupied","retryable":true});
        }
        bytes.extend(serde_json::to_vec(&row).unwrap());
        bytes.push(b'\n');
        // Wake correlation belongs to this inbox row, not the action under test.
        let e:Event=serde_json::from_value(json!({"source":COGLET,"seq":self.seq,"kind":"runtime.inbox","logical_time":self.seq,"correlation_id":corr,"payload":{"index":index,"id":id}})).unwrap();
        self.event(e)
    }
    fn next(&self) -> Value {
        self.value(STATE_PATH)["composite"]["next"].clone()
    }
}
fn body(out: &[Value]) -> Vec<Value> {
    out.iter()
        .filter(|a| a["capability"].as_str().unwrap().starts_with("body."))
        .cloned()
        .collect()
}
fn first(r: &mut Rig) -> Value {
    let out = r.step(1, 0);
    let a = body(&out);
    assert_eq!(a.len(), 1);
    assert_eq!(a[0]["capability"], "body.advance");
    a[0].clone()
}
fn good() -> Value {
    json!({"position":1,"done":true})
}
#[test]
fn two_member_bundle_advances_only_on_verified_matching_receipts() {
    let mut r = Rig::new();
    let a = first(&mut r);
    assert_eq!(r.next(), 0);
    assert!(body(&r.step(2, 1)).is_empty());
    assert_eq!(r.next(), 0);
    assert!(body(&r.receipt(&a, "succeeded", good())).is_empty());
    assert_eq!(r.next(), 1);
    assert_eq!(r.value(STATE_PATH)["cursor"]["verified_step"], 1);
    let b = body(&r.step(2, 1)).remove(0);
    assert_eq!(b["capability"], "body.finish");
    r.receipt(&b, "succeeded", good());
    assert_eq!(r.next(), Value::Null);
    assert_eq!(r.value(STATE_PATH)["cursor"]["verified_step"], 2);
}
#[test]
fn duplicate_foreign_and_stale_receipts_do_not_advance() {
    let mut r = Rig::new();
    let a = first(&mut r);
    r.receipt_from(&a, "succeeded", good(), USER, CORR);
    assert_eq!(r.next(), 0);
    r.receipt_from(
        &a,
        "succeeded",
        good(),
        BODY,
        "00000000000000000000000000000002",
    );
    assert_eq!(r.next(), 0);
    let mut stale = a.clone();
    stale["id"] = json!("00000000000000000000000000000000");
    r.receipt(&stale, "succeeded", good());
    assert_eq!(r.next(), 0);
    // Direct, non-inbox receipts are never authoritative.
    r.send(
        BODY,
        "action.outcome",
        json!({"id":a["id"],"status":"succeeded","result":{"state":good()}}),
    );
    assert_eq!(r.next(), 0);
    r.receipt(&a, "succeeded", good());
    let b = body(&r.step(2, 1)).remove(0);
    r.receipt(&a, "succeeded", good());
    assert_eq!(r.next(), 1);
    assert_eq!(r.value(STATE_PATH)["flight"]["id"], b["id"]);
}
#[test]
fn member_failure_prevents_later_members() {
    for (status, state) in [("failed", good()), ("succeeded", json!({"position":0}))] {
        let mut r = Rig::new();
        let a = first(&mut r);
        r.receipt(&a, status, state);
        assert!(r.value(STATE_PATH)["composite"].is_null());
        assert!(body(&r.step(2, 1)).is_empty());
        assert!(body(&r.step(1, 0)).is_empty());
    }
}
#[test]
fn revision_or_scope_change_between_members_refuses_next_action() {
    for change in 0..5 {
        let mut r = Rig::new();
        let a = first(&mut r);
        r.receipt(&a, "succeeded", good());
        match change {
            0 => {
                let mut c = r.value(skill_scope::CATALOG_PATH);
                c["context"]["domain_tags"] = json!(["other"]);
                r.file(skill_scope::CATALOG_PATH, c);
            }
            1 => {
                let mut c = r.value(safety::CONFIG);
                c["skills"]["finish"]["version"] = json!(2);
                r.file(safety::CONFIG, c);
            }
            2 => {
                r.send(
                    SLOW,
                    "slow.set_aside",
                    json!({"skill":"finish","version":1}),
                );
            }
            3 => {
                r.files.remove(skill_scope::CATALOG_PATH);
            }
            _ => {
                let mut c = r.value(skill_scope::CATALOG_PATH);
                c["composites"]["pair"]["members"] = json!(["finish", "advance"]);
                r.file(skill_scope::CATALOG_PATH, c);
            }
        }
        let out = r.step(2, 1);
        assert!(body(&out).is_empty());
        assert!(r.value(STATE_PATH)["composite"].is_null());
        assert!(body(&r.step(2, 1)).is_empty(), "never silently retry");
    }
}
#[test]
fn owner_stop_uses_existing_pause_fence_before_any_successor() {
    let mut r = Rig::new();
    let a = first(&mut r);
    let out = r.send(USER, "user.request", json!({"intent":"stop"}));
    let pause = body(&out).remove(0);
    assert_eq!(pause["capability"], "body.pause");
    assert!(r.next().is_null());
    r.receipt(&a, "succeeded", good());
    assert!(body(&r.step(2, 1)).is_empty());
    let out = r.send(
        BODY,
        "body.paused",
        json!({"lease":2,"pause_id":pause["id"]}),
    );
    let stop = body(&out);
    assert_eq!(stop.len(), 1);
    assert_eq!(stop[0]["capability"], "body.stop");
    assert!(body(&r.step(2, 1)).is_empty());
}
#[test]
fn reopen_between_members_preserves_cursor_and_single_flight() {
    let mut r = Rig::new();
    let a = first(&mut r);
    r.receipt(&a, "succeeded", good());
    let files = r.files.clone();
    r = Rig {
        files,
        seq: r.seq,
        actions: vec![],
    };
    assert_eq!(r.next(), 1);
    let b = body(&r.step(2, 1)).remove(0);
    let persisted = r.files.clone();
    r = Rig {
        files: persisted,
        seq: r.seq,
        actions: vec![],
    };
    assert!(body(&r.step(2, 1)).is_empty());
    assert_eq!(r.value(STATE_PATH)["flight"]["id"], b["id"]);
}
#[test]
fn bundle_selection_alone_still_emits_nothing() {
    let mut r = Rig::new();
    r.actions.clear();
    let before = r.files.clone();
    let state = router().load(&mut Context::new(&mut r, 1, 1, 42)).unwrap();
    let b = router()
        .bundle(
            &mut Context::new(&mut r, 1, 1, 42),
            &state,
            "pair",
            Default::default(),
        )
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(b.skills, ["advance", "finish"]);
    assert!(r.actions.is_empty());
    assert_eq!(before, r.files);
}
#[test]
fn recorded_replay_has_identical_state_and_effects() {
    fn replay() -> (BTreeMap<String, Vec<u8>>, Vec<Value>) {
        let mut r = Rig::new();
        let mut effects = vec![];
        let a = first(&mut r);
        effects.push(a.clone());
        effects.extend(r.receipt(&a, "succeeded", good()));
        let b = r.step(2, 1);
        effects.extend(b.clone());
        let b = body(&b).remove(0);
        effects.extend(r.receipt(&b, "succeeded", good()));
        (r.files, effects)
    }
    assert_eq!(replay(), replay());
}
