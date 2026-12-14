//! Guest SDK replay against a deterministic recording host, not native-engine proof.
use coglet_fast_loop::watches::*;
use coglet_fast_loop::{Budget, Command, Config, Controller, Exhausted};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
const ID: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const ROUTER: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const CORR: &str = "0123456789abcdef0123456789abcdef";
const PATH: &str = "/data/fast-loop.json";
struct Idle;
impl Controller for Idle {
    type Plan = Value;
    type Obs = Value;
    fn observation_kind(&self) -> &str {
        "fixture.state"
    }
    fn parse_observation(&self, p: &Value) -> Option<Value> {
        Some(p.clone())
    }
    fn is_terminal(&self, _: &Value) -> bool {
        false
    }
    fn decide(
        &self,
        o: &Value,
        _: Option<&mut Value>,
        b: &mut Budget,
    ) -> Result<Option<Command>, Exhausted> {
        if o["exhaust"] == true {
            return Err(Exhausted);
        }
        b.charge(1)?;
        Ok(Some(Command {
            capability: "fixture.plan".into(),
            args: Map::new(),
        }))
    }
    fn fallback(&self, _: &Value) -> Option<Command> {
        Some(Command {
            capability: "fixture.fallback".into(),
            args: Map::new(),
        })
    }
    fn wants_plan(&self, _: &Value, _: Option<&Value>) -> bool {
        false
    }
    fn plan_request(&self, _: &Value) -> Map<String, Value> {
        Map::new()
    }
    fn parse_plan(&self, p: &Value) -> Option<Value> {
        Some(p.clone())
    }
    fn plan_finished(&self, _: &Value, _: &Value) -> bool {
        false
    }
}
#[derive(Default)]
struct Sim {
    files: BTreeMap<String, Vec<u8>>,
    calls: Vec<(Operation, Value)>,
    refuse: bool,
}
impl Host for Sim {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        let kind = match op {
            Operation::Llm => "abi::llm-request",
            Operation::Emit => "common::action",
            Operation::Log => "abi::log-entry",
            _ => panic!("unexpected operation"),
        };
        let v: Value = coglet_types::decode_typed(kind, bytes).unwrap();
        self.calls.push((op, v));
        if op == Operation::Llm && self.refuse {
            1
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
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).cloned())
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), b.to_vec());
        Ok(())
    }
}
fn driver(rules: Rules) -> WatchesLoop<Idle> {
    WatchesLoop {
        controller: Idle,
        config: Config {
            coglet: ID.into(),
            llm_sender: ROUTER.into(),
            route: "fixture".into(),
            tick_budget: 1000,
            plan_ttl_ticks: 100,
            plan_timeout_ticks: 100,
            backoff_ticks: 0,
            action_deadline_us: 1000,
            state_path: PATH.into(),
        },
        rules,
        kernels: (),
    }
}
fn read(p: &str) -> Expr {
    Expr::Read { pointer: p.into() }
}
fn literal(v: Value) -> Expr {
    Expr::Literal { value: v }
}
fn law() -> Law {
    Law {
        name: "stop".into(),
        watch: read("/me/stop"),
        program: vec![Step::Act {
            capability: "fixture.stop".into(),
            args: Map::new(),
        }],
        times: Some(2),
        rearm: Some(2),
        until: Some(read("/me/done")),
    }
}
fn watch() -> Watch {
    Watch {
        name: "near".into(),
        expr: read("/me/stop"),
        every: 1,
        epsilon: 500,
    }
}
fn tick(d: &WatchesLoop<Idle>, s: &mut Sim, n: u64, stop: bool, done: bool) {
    observe(
        d,
        s,
        n,
        json!({"me":{"stop":stop,"done":done},"others":[],"items":[]}),
    );
}
fn observe(d: &WatchesLoop<Idle>, s: &mut Sim, n: u64, payload: Value) {
    let event:Event=serde_json::from_value(json!({"source":ID,"kind":"fixture.state","seq":n,"logical_time":n,"correlation_id":CORR,"payload":payload})).unwrap();
    d.wake(&mut Context::new(s, n, n, 7), &[event]).unwrap();
}
fn actions(s: &Sim, cap: &str) -> usize {
    s.calls
        .iter()
        .filter(|(o, v)| *o == Operation::Emit && v["capability"] == cap)
        .count()
}
fn requests(s: &Sim) -> usize {
    s.calls.iter().filter(|(o, _)| *o == Operation::Llm).count()
}
fn reasons(s: &Sim, r: &str) -> usize {
    s.calls
        .iter()
        .filter(|(o, v)| *o == Operation::Log && v["fields"]["reason"] == r)
        .count()
}
#[test]
fn pinned_law_fires_without_llm_and_preempts_plan() {
    let d = driver(Rules {
        pinned_laws: vec![law()],
        ..Rules::default()
    });
    let mut s = Sim::default();
    tick(&d, &mut s, 1, true, false);
    assert_eq!(actions(&s, "fixture.stop"), 1);
    assert_eq!(actions(&s, "fixture.plan"), 0);
    assert_eq!(requests(&s), 0);
    assert_eq!(reasons(&s, "law:stop"), 1);
}
#[test]
fn times_rearm_and_until_are_honoured() {
    let d = driver(Rules {
        pinned_laws: vec![law()],
        ..Rules::default()
    });
    let mut s = Sim::default();
    for (i, on) in [
        true, true, false, true, false, false, true, false, false, true,
    ]
    .into_iter()
    .enumerate()
    {
        tick(&d, &mut s, i as u64 + 1, on, false);
    }
    assert_eq!(actions(&s, "fixture.stop"), 2);
    let mut l = law();
    l.times = None;
    l.rearm = Some(0);
    let d = driver(Rules {
        pinned_laws: vec![l],
        ..Rules::default()
    });
    let mut s = Sim::default();
    tick(&d, &mut s, 1, true, false);
    tick(&d, &mut s, 2, true, false);
    tick(&d, &mut s, 3, true, true);
    tick(&d, &mut s, 4, true, false);
    assert_eq!(actions(&s, "fixture.stop"), 2);
}
#[test]
fn model_unlaw_of_pinned_law_fails_with_reason() {
    let d = driver(Rules {
        pinned_laws: vec![law()],
        writable_verbs: vec!["unlaw".into(), "law".into()],
        ..Rules::default()
    });
    let mut s = Sim::default();
    let result = d
        .apply_step(
            &mut Context::new(&mut s, 1, 1, 7),
            &Step::Unlaw {
                name: "stop".into(),
            },
        )
        .unwrap();
    assert_eq!(result, Err("unlaw: stop is pinned".into()));
    assert!(
        d.apply_step(
            &mut Context::new(&mut s, 2, 2, 7),
            &Step::Law {
                law: Box::new(law())
            }
        )
        .unwrap()
        .unwrap_err()
        .contains("pinned")
    );
    tick(&d, &mut s, 3, true, false);
    assert_eq!(actions(&s, "fixture.stop"), 1);
}
#[test]
fn watch_rising_edge_stages_exactly_one_request_with_journal_reason() {
    let d = driver(Rules {
        pinned_watches: vec![watch()],
        ..Rules::default()
    });
    let mut s = Sim::default();
    for (i, on) in [false, true, true, true].into_iter().enumerate() {
        tick(&d, &mut s, i as u64 + 1, on, false);
    }
    assert_eq!(requests(&s), 1);
    assert_eq!(reasons(&s, "watch:near"), 1);
    let (_, r) = s.calls.iter().find(|(o, _)| *o == Operation::Llm).unwrap();
    assert_eq!(r["input"]["reason"], "watch:near");
}
#[test]
fn refused_watch_request_is_retried_without_losing_edge() {
    let d = driver(Rules {
        pinned_watches: vec![watch()],
        ..Rules::default()
    });
    let mut s = Sim {
        refuse: true,
        ..Sim::default()
    };
    tick(&d, &mut s, 1, true, false);
    s.refuse = false;
    tick(&d, &mut s, 2, true, false);
    tick(&d, &mut s, 3, true, false);
    assert_eq!(requests(&s), 2);
    assert_eq!(reasons(&s, "watch:near"), 1);
}
#[test]
fn law_firings_replay_to_same_state_digest_and_journal() {
    let rules = Rules {
        pinned_watches: vec![watch()],
        pinned_laws: vec![law()],
        ..Rules::default()
    };
    let mut a = Sim::default();
    let mut b = Sim::default();
    for (i, on) in [true, false, false, true, false, true]
        .into_iter()
        .enumerate()
    {
        tick(&driver(rules.clone()), &mut a, i as u64 + 1, on, false); // reload driver on every step
        tick(&driver(rules.clone()), &mut b, i as u64 + 1, on, false);
    }
    let d = driver(rules);
    let da = d
        .load(&mut Context::new(&mut a, 10, 10, 7))
        .unwrap()
        .digest()
        .unwrap();
    let db = d
        .load(&mut Context::new(&mut b, 10, 10, 7))
        .unwrap()
        .digest()
        .unwrap();
    assert_eq!(da, db);
    assert_eq!(a.files, b.files);
    assert_eq!(a.calls, b.calls);
    assert_eq!(actions(&a, "fixture.stop"), 2);
}
#[test]
fn expressions_are_read_only_deterministic_metered_and_kernel_scoped() {
    let obs = json!({"me":{"n":3},"others":[{"n":4},{"n":1}],"items":[]});
    let corpus = vec![
        (
            Expr::Count {
                list: Box::new(read("/others")),
            },
            json!(2),
        ),
        (
            Expr::Some {
                list: Box::new(read("/others")),
                predicate: Box::new(Expr::Lt {
                    left: Box::new(Expr::Item {
                        pointer: "/n".into(),
                    }),
                    right: Box::new(literal(json!(2))),
                }),
            },
            json!(true),
        ),
        (
            Expr::MinBy {
                list: Box::new(read("/others")),
                key: Box::new(Expr::Item {
                    pointer: "/n".into(),
                }),
            },
            json!({"n":1}),
        ),
        (
            Expr::Changed {
                expr: Box::new(read("/me/n")),
            },
            json!(true),
        ),
        (
            Expr::All {
                exprs: vec![
                    literal(json!(true)),
                    Expr::Not {
                        expr: Box::new(literal(json!(false))),
                    },
                ],
            },
            json!(true),
        ),
    ];
    for (e, want) in corpus {
        let mut a = Budget::new(1000);
        let mut b = Budget::new(1000);
        assert_eq!(
            e.evaluate(&obs, Some(&json!({"me":{"n":2}})), &(), &mut a)
                .unwrap(),
            want
        );
        e.evaluate(&obs, Some(&json!({"me":{"n":2}})), &(), &mut b)
            .unwrap();
        assert_eq!(a.used(), b.used());
        assert_eq!(
            e.evaluate(&obs, None, &(), &mut Budget::new(0)),
            Err(EvalError::Exhausted)
        );
    }
    assert_eq!(
        Expr::Call {
            name: "distance".into(),
            args: vec![]
        }
        .evaluate(&obs, None, &(), &mut Budget::new(100)),
        Err(EvalError::MissingKernel("distance".into()))
    );
    assert!(
        serde_json::from_value::<Expr>(json!({"op":"Act","capability":"fixture.stop"})).is_err()
    );
}
#[test]
fn writable_rule_changes_require_kit_grants_and_persist() {
    let d = driver(Rules::default());
    let mut s = Sim::default();
    assert_eq!(
        d.apply_step(
            &mut Context::new(&mut s, 1, 1, 7),
            &Step::Watch { watch: watch() }
        )
        .unwrap(),
        Err("watch: kit grant missing".into())
    );
    let d = driver(Rules {
        writable_verbs: vec!["watch".into(), "unwatch".into()],
        ..Rules::default()
    });
    d.apply_step(
        &mut Context::new(&mut s, 2, 2, 7),
        &Step::Watch { watch: watch() },
    )
    .unwrap()
    .unwrap();
    tick(&d, &mut s, 3, true, false);
    assert_eq!(requests(&s), 1);
    d.apply_step(
        &mut Context::new(&mut s, 4, 4, 7),
        &Step::Unwatch {
            name: "near".into(),
        },
    )
    .unwrap()
    .unwrap();
}
#[test]
fn exhausted_pinned_rule_does_not_run_plan_or_llm() {
    let mut d = driver(Rules {
        pinned_laws: vec![law()],
        ..Rules::default()
    });
    d.config.tick_budget = 1;
    let mut s = Sim::default();
    tick(&d, &mut s, 1, true, false);
    assert_eq!(actions(&s, "fixture.plan"), 0);
    assert_eq!(actions(&s, "fixture.fallback"), 0);
    assert_eq!(requests(&s), 0);
}
#[test]
fn exhaustion_does_not_consume_unemitted_firing() {
    let mut l = law();
    l.times = Some(1);
    let mut d = driver(Rules {
        pinned_laws: vec![l],
        ..Rules::default()
    });
    let mut s = Sim::default();
    d.config.tick_budget = 40;
    tick(&d, &mut s, 1, true, false);
    assert_eq!(actions(&s, "fixture.stop"), 0);
    assert_eq!(reasons(&s, "law:stop"), 0);
    d.config.tick_budget = 1000;
    tick(&d, &mut s, 2, true, false);
    assert_eq!(actions(&s, "fixture.stop"), 1);
    assert_eq!(reasons(&s, "law:stop"), 1);
}
#[test]
fn watch_edge_during_law_is_queued_and_replayed() {
    let d = driver(Rules {
        pinned_laws: vec![law()],
        pinned_watches: vec![watch()],
        ..Rules::default()
    });
    let mut s = Sim::default();
    tick(&d, &mut s, 1, true, false);
    assert_eq!(requests(&s), 0);
    tick(&d, &mut s, 2, false, false);
    tick(&d, &mut s, 3, false, false);
    assert_eq!(requests(&s), 1);
    assert_eq!(reasons(&s, "watch:near"), 1);
}
#[test]
fn controller_exhaustion_preserves_fallback_after_rules_succeed() {
    let mut s = Sim::default();
    observe(
        &driver(Rules::default()),
        &mut s,
        1,
        json!({"exhaust":true}),
    );
    assert_eq!(actions(&s, "fixture.fallback"), 1);
}
#[test]
fn earlier_law_does_not_hide_later_retirement_or_rearm() {
    let mut first = law();
    first.name = "first".into();
    first.watch = read("/first");
    first.until = None;
    let mut later = law();
    later.watch = read("/later");
    later.until = Some(read("/done"));
    later.rearm = Some(1);
    let d = driver(Rules {
        pinned_laws: vec![first, later],
        ..Rules::default()
    });
    // Later law fires, observes false while preempted, then must fire again.
    let mut s = Sim::default();
    for (i, o) in [
        json!({"first":false,"later":true,"done":false}),
        json!({"first":true,"later":false,"done":false}),
        json!({"first":false,"later":true,"done":false}),
    ]
    .into_iter()
    .enumerate()
    {
        observe(&d, &mut s, i as u64 + 1, o);
    }
    assert_eq!(reasons(&s, "law:stop"), 2);
    // A transient until must retire it even while the earlier law is selected.
    let mut s = Sim::default();
    observe(
        &d,
        &mut s,
        1,
        json!({"first":true,"later":true,"done":true}),
    );
    observe(
        &d,
        &mut s,
        2,
        json!({"first":false,"later":true,"done":false}),
    );
    assert_eq!(reasons(&s, "law:stop"), 0);
}
#[test]
fn exhausted_later_predicate_does_not_partially_commit_law_memory() {
    let mut retiring = law();
    retiring.name = "retiring".into();
    retiring.until = Some(literal(json!(true)));
    let mut expensive = law();
    expensive.name = "expensive".into();
    expensive.until = Some(literal(json!("x".repeat(10000))));
    let d = driver(Rules {
        pinned_laws: vec![law(), retiring, expensive],
        ..Rules::default()
    });
    let mut s = Sim::default();
    tick(&d, &mut s, 1, true, false);
    let state = d.load(&mut Context::new(&mut s, 2, 2, 7)).unwrap();
    let state = serde_json::to_value(state).unwrap();
    assert_eq!(state["rules"]["law_memory"], json!({}));
    assert_eq!(actions(&s, "fixture.stop"), 0);
    assert_eq!(actions(&s, "fixture.fallback"), 0);
}
#[test]
fn unselected_large_program_is_not_charged_or_cloned() {
    let mut l = law();
    l.watch = literal(json!(false));
    l.program = vec![Step::Act {
        capability: "fixture.stop".into(),
        args: Map::from_iter([("large".into(), json!("x".repeat(1_000_000)))]),
    }];
    let mut d = driver(Rules {
        pinned_laws: vec![l],
        ..Rules::default()
    });
    d.config.tick_budget = 100;
    let mut s = Sim::default();
    tick(&d, &mut s, 1, false, false);
    assert_eq!(actions(&s, "fixture.plan"), 1);
}
