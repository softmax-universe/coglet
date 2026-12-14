use coglet_fast_loop_work::{actor, wake};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;
const FAST: &str = "coglet:1111111111111111111111111111111111111111111111111111111111111111";
const SLOW: &str = "coglet:2222222222222222222222222222222222222222222222222222222222222222";
#[derive(Default)]
struct Sim {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Value>,
    llms: usize,
    tick: u64,
}
impl Host for Sim {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        match op {
            Operation::Emit => self
                .actions
                .push(coglet_types::decode_typed("common::action", bytes).unwrap()),
            Operation::Llm => self.llms += 1,
            _ => panic!("unexpected host call"),
        };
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
fn sim(n: char) -> Sim {
    let mut s = Sim::default();
    let c = actor::Config {
        coglet: format!("coglet:{}", n.to_string().repeat(64)),
        body_id: format!("surface:{}", n.to_string().repeat(64)),
        fast: FAST.into(),
        slow: SLOW.into(),
        programs: BTreeMap::from([
            ("walk".into(), (0..20).map(|i| json!({"move":i})).collect()),
            ("build".into(), vec![json!({"place":"stone"})]),
        ]),
    };
    s.files
        .insert(actor::CONFIG.into(), serde_json::to_vec(&c).unwrap());
    s
}
fn config(s: &Sim) -> actor::Config {
    serde_json::from_slice(&s.files[actor::CONFIG]).unwrap()
}
fn event(source: &str, kind: &str, payload: Value) -> Event {
    serde_json::from_value(json!({"source":source,"kind":kind,"seq":1,"logical_time":1,
        "correlation_id":"0".repeat(32),"payload":payload}))
    .unwrap()
}
fn assignment(s: &Sim, generation: u64, program: &str) -> Event {
    event(
        FAST,
        "actor.assign_program",
        json!({"body_id":config(s).body_id,"generation":generation,"program":program,"params":{}}),
    )
}
fn run(s: &mut Sim, events: &[Event]) {
    s.tick += 1;
    let tick = s.tick;
    wake(&mut Context::new(s, tick, 1, 42), events).unwrap();
}
fn action(s: &Sim, cap: &str) -> Value {
    s.actions
        .iter()
        .rev()
        .find(|a| a["capability"] == cap)
        .unwrap()
        .clone()
}
fn receipt(s: &Sim, action: &Value, status: &str) -> Event {
    event(
        &config(s).body_id,
        "body.receipt",
        json!({"body_id":config(s).body_id,
        "generation":action["args"]["generation"],"action":action["id"],"status":status}),
    )
}
#[test]
fn twenty_steps_zero_llm_and_bounded_progress() {
    let mut s = sim('6');
    let a = assignment(&s, 1, "walk");
    run(&mut s, &[a]);
    for _ in 0..20 {
        let r = receipt(&s, &action(&s, "body.work"), "completed");
        run(&mut s, &[r]);
    }
    assert_eq!(s.llms, 0);
    for (cap, n) in [
        ("body.work", 20),
        ("actor.progress", 4),
        ("actor.escalate", 1),
    ] {
        assert_eq!(
            s.actions.iter().filter(|a| a["capability"] == cap).count(),
            n
        );
    }
    assert_eq!(action(&s, "actor.escalate")["args"]["reason"], "completed");
}
#[test]
fn interrupt_replace_wins_same_tick_and_requires_exact_drain() {
    for kind in ["actor.interrupt", "actor.stop", "actor.replace_program"] {
        let mut s = sim('6');
        let a = assignment(&s, 1, "walk");
        run(&mut s, &[a]);
        let old = action(&s, "body.work");
        let control = if kind == "actor.replace_program" {
            let mut e = assignment(&s, 2, "build");
            e.kind = kind.into();
            e
        } else {
            event(
                SLOW,
                kind,
                json!({"body_id":config(&s).body_id,"generation":1}),
            )
        };
        let late = receipt(&s, &old, "completed");
        run(&mut s, &[late.clone(), control]);
        assert_eq!(
            s.actions
                .iter()
                .filter(|a| a["capability"] == "body.work")
                .count(),
            1
        );
        let cancel = action(&s, "body.cancel");
        run(&mut s, &[late]);
        let r = receipt(&s, &cancel, "drained");
        run(&mut s, &[r]);
        assert_eq!(
            s.actions
                .iter()
                .filter(|a| a["capability"] == "body.work")
                .count(),
            if kind == "actor.replace_program" {
                2
            } else {
                1
            }
        );
        assert!(
            !s.actions
                .iter()
                .any(|a| a["capability"] == "actor.escalate")
        );
    }
}
#[test]
fn steer_targets_exact_generation_during_replacement_drain() {
    for generation in [1, 2] {
        let mut s = sim('6');
        let first = assignment(&s, 1, "walk");
        run(&mut s, &[first]);
        let replacement = assignment(&s, 2, "build");
        run(&mut s, &[replacement]);
        let steer = event(
            FAST,
            "actor.steer",
            json!({
                "body_id":config(&s).body_id,"generation":generation,"params":{"target":"steered"}
            }),
        );
        run(&mut s, &[steer]);
        let drained = receipt(&s, &action(&s, "body.cancel"), "drained");
        run(&mut s, &[drained]);
        let work = action(&s, "body.work");
        assert_eq!(work["args"]["generation"], 2);
        assert_eq!(
            work["args"]["params"],
            if generation == 2 {
                json!({"target":"steered"})
            } else {
                json!({})
            }
        );
    }
}
#[test]
fn same_wake_assignment_and_steer_preserves_queued_program() {
    let mut s = sim('6');
    let first = assignment(&s, 1, "walk");
    let steer = event(
        FAST,
        "actor.steer",
        json!({
            "body_id":config(&s).body_id,"generation":1,"params":{"target":"steered"}
        }),
    );
    run(&mut s, &[first, steer]);
    let work = action(&s, "body.work");
    assert_eq!(work["args"]["generation"], 1);
    assert_eq!(work["args"]["params"], json!({"target":"steered"}));
}
#[test]
fn held_body_does_not_block_second_body_or_brain() {
    let mut a = sim('6');
    let mut b = sim('7');
    let ea = assignment(&a, 1, "walk");
    let eb = assignment(&b, 1, "build");
    run(&mut a, &[ea]);
    run(&mut b, &[eb]);
    let r = receipt(&b, &action(&b, "body.work"), "completed");
    run(&mut b, &[r]);
    assert_eq!(action(&b, "actor.escalate")["args"]["reason"], "completed");
    let stop = event(
        FAST,
        "actor.stop",
        json!({"body_id":config(&a).body_id,"generation":1}),
    );
    run(&mut a, &[stop]);
    assert_eq!(action(&a, "body.cancel")["args"]["generation"], 1);
    assert_eq!(a.llms + b.llms, 0);
}
