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
struct Idle(Map<String, Value>);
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
        self.0.clone()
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
        controller: Idle(Map::new()),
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
fn request_input(input: Value, laws: Vec<Law>) -> (WatchesLoop<Idle>, Sim, Value) {
    let mut d = driver(Rules {
        pinned_watches: vec![watch()],
        pinned_laws: laws,
        ..Rules::default()
    });
    d.controller.0 = input.as_object().unwrap().clone();
    let mut s = Sim::default();
    // Wake edge independently of the law condition.
    tick(&d, &mut s, 1, true, true);
    let input = s
        .calls
        .iter()
        .find(|(op, _)| *op == Operation::Llm)
        .unwrap()
        .1["input"]
        .clone();
    (d, s, input)
}
#[test]
fn watch_split_prompt_preserves_system_and_exact_two_key_shape() {
    let system = "stable é\n exact bytes";
    let (_, _, input) = request_input(json!({"system":system,"user":"observation"}), vec![]);
    assert_eq!(input.as_object().unwrap().len(), 2);
    assert_eq!(input["system"], system);
    assert!(
        input["user"]
            .as_str()
            .unwrap()
            .starts_with("observation\n\n")
    );
    assert!(input["user"].as_str().unwrap().contains("watch:near"));
    let (_, _, input) = request_input(json!({"prompt":"original"}), vec![]);
    assert_eq!(input.as_object().unwrap().len(), 1);
    assert!(
        input["prompt"]
            .as_str()
            .unwrap()
            .starts_with("original\n\n")
    );
}
#[test]
fn watch_legacy_input_becomes_single_prompt_string() {
    let legacy = json!({"observation":{"z":1,"a":2},"goal":"home"});
    let (_, _, input) = request_input(legacy.clone(), vec![]);
    assert_eq!(input.as_object().unwrap().len(), 1);
    let text = input["prompt"].as_str().unwrap();
    assert!(text.starts_with(&serde_json::to_string(&legacy).unwrap()));
    assert!(text.contains("watch:near"));
}
#[test]
fn law_summaries_describe_condition_and_action_without_program_or_args() {
    let mut l = law();
    l.watch = Expr::Not {
        expr: Box::new(Expr::Call {
            name: "isHurt".into(),
            args: vec![literal(json!("secret predicate argument"))],
        }),
    };
    // Retire before evaluation (the kernel is deliberately absent).
    l.until = Some(literal(json!(true)));
    l.program[0] = Step::Act {
        capability: "fixture.flee".into(),
        args: Map::from_iter([("secret".into(), json!("private action argument"))]),
    };
    let (_, _, input) = request_input(json!({"prompt":"plan"}), vec![l]);
    let text = input["prompt"].as_str().unwrap();
    assert!(text.contains("stop: when not predicate isHurt, runs fixture.flee locally."));
    for hidden in [
        "secret",
        "private action argument",
        "program",
        "\"op\"",
        "\"verb\"",
        "\"args\"",
    ] {
        assert!(!text.contains(hidden), "{hidden}");
    }
}
#[test]
fn watch_reason_remains_journaled_after_prompt_normalization() {
    let (_, s, input) = request_input(json!({"system":"stable","user":"tail"}), vec![]);
    assert_eq!(reasons(&s, "watch:near"), 1);
    assert!(input.get("reason").is_none());
    let request = &s
        .calls
        .iter()
        .find(|(op, _)| *op == Operation::Llm)
        .unwrap()
        .1;
    assert!(s.calls.iter().any(|(op, v)| *op == Operation::Log
        && v["fields"]["reason"] == "watch:near"
        && v["fields"]["request_id"] == request["id"]));
}
#[test]
fn normalized_watch_prompt_replays_to_same_files_effects_and_digest() {
    let (d, mut a, _) = request_input(json!({"system":"stable","user":"tail"}), vec![]);
    let (_, mut b, _) = request_input(json!({"system":"stable","user":"tail"}), vec![]);
    for n in 2..5 {
        tick(&d, &mut a, n, true, false);
        tick(&d, &mut b, n, true, false);
    }
    assert_eq!(a.files, b.files);
    assert_eq!(a.calls, b.calls);
    assert_eq!(
        d.load(&mut Context::new(&mut a, 5, 5, 7))
            .unwrap()
            .digest()
            .unwrap(),
        d.load(&mut Context::new(&mut b, 5, 5, 7))
            .unwrap()
            .digest()
            .unwrap()
    );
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
    assert!(
        r["input"]["prompt"]
            .as_str()
            .unwrap()
            .contains("watch:near")
    );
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
fn filter(list: Expr, predicate: Expr) -> Expr {
    Expr::Filter {
        list: Box::new(list),
        predicate: Box::new(predicate),
    }
}
#[test]
fn filter_preserves_order_and_item_scope() {
    let e = filter(
        read("/items"),
        Expr::Lt {
            left: Box::new(Expr::Item {
                pointer: "/n".into(),
            }),
            right: Box::new(read("/limit")),
        },
    );
    let obs = json!({"limit":3,"items":[{"n":2},{"n":4},{"n":1},{"n":2}]});
    assert_eq!(
        e.evaluate(&obs, None, &(), &mut Budget::new(1000)).unwrap(),
        json!([{"n":2},{"n":1},{"n":2}])
    );
    assert_eq!(
        filter(literal(json!([])), read("/missing"))
            .evaluate(&obs, None, &(), &mut Budget::new(1000))
            .unwrap(),
        json!([])
    );
    let mut d = driver(Rules {
        pinned_watches: vec![Watch {
            expr: Expr::Count { list: Box::new(e) },
            epsilon: 0,
            ..watch()
        }],
        ..Rules::default()
    });
    d.config.tick_budget = 1000;
    let mut s = Sim::default();
    observe(&d, &mut s, 1, obs.clone());
    observe(&d, &mut s, 2, obs);
    assert_eq!(requests(&s), 1);
}
#[test]
fn filter_exhaustion_has_no_effects() {
    let e = filter(
        literal(json!([{"payload":"x".repeat(128)}, {"payload":"y".repeat(128)}])),
        literal(json!(true)),
    );
    let mut budget = Budget::new(10_000);
    e.evaluate(&Value::Null, None, &(), &mut budget).unwrap();
    for limit in 0..budget.used() {
        assert_eq!(
            e.evaluate(&Value::Null, None, &(), &mut Budget::new(limit)),
            Err(EvalError::Exhausted)
        );
    }
    // A law cannot consume its allowance or emit any plan/fallback on refusal.
    let mut l = law();
    l.watch = Expr::Count {
        list: Box::new(e.clone()),
    };
    l.until = None;
    l.times = Some(1);
    let mut d = driver(Rules {
        pinned_laws: vec![l],
        ..Rules::default()
    });
    let mut s = Sim::default();
    d.config.tick_budget = budget.used(); // observation + rule overhead leave too little
    observe(&d, &mut s, 1, json!({}));
    assert_eq!(actions(&s, "fixture.stop"), 0);
    assert_eq!(actions(&s, "fixture.plan"), 0);
    assert_eq!(actions(&s, "fixture.fallback"), 0);
    assert_eq!(requests(&s), 0);
    assert_eq!(reasons(&s, "law:stop"), 0);
    d.config.tick_budget = 10_000;
    observe(&d, &mut s, 2, json!({}));
    assert_eq!(actions(&s, "fixture.stop"), 1);
    // Declaration traversal must meter the Filter predicate, not only its list.
    let mut outer = law();
    outer.watch = literal(json!(true));
    outer.until = None;
    outer.program = vec![Step::Watch {
        watch: Watch {
            expr: filter(literal(json!([])), literal(json!("z".repeat(2000)))),
            ..watch()
        },
    }];
    let mut d = driver(Rules {
        pinned_laws: vec![outer],
        writable_verbs: vec!["watch".into()],
        ..Rules::default()
    });
    d.config.tick_budget = 1000;
    let mut s = Sim::default();
    observe(&d, &mut s, 1, json!({}));
    assert_eq!(reasons(&s, "law:stop"), 0);
    let state = serde_json::to_value(d.load(&mut Context::new(&mut s, 2, 2, 7)).unwrap()).unwrap();
    assert_eq!(state["rules"]["watches"], json!({}));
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
// --- #378 acceptance audit -------------------------------------------------
// Covered elsewhere in this file / law_replay_cli.rs:
//   pinned law, zero llm.complete ......... pinned_law_fires_without_llm_and_preempts_plan,
//                                           law_replay_cli::pinned_law_runs_without_model_request
//   times/rearm/until ..................... times_rearm_and_until_are_honoured,
//                                           law_replay_cli::times_rearm_and_until_survive_replay
//   pinned unlaw refused with reason ...... model_unlaw_of_pinned_law_fails_with_reason,
//                                           law_replay_cli::recorded_unlaw_cannot_remove_pinned_law
//   watch edge -> one request, watch:<n> .. watch_rising_edge_stages_exactly_one_request_with_journal_reason
//   law replay digest ..................... law_firings_replay_to_same_state_digest_and_journal
// The tests below close the remaining gaps.
fn journal_fields<'a>(s: &'a Sim, reason: &str) -> Vec<&'a Value> {
    s.calls
        .iter()
        .filter(|(o, v)| *o == Operation::Log && v["fields"]["reason"] == reason)
        .map(|(_, v)| &v["fields"])
        .collect()
}
fn digest_of(d: &WatchesLoop<Idle>, s: &mut Sim) -> String {
    d.load(&mut Context::new(s, 99, 99, 7))
        .unwrap()
        .digest()
        .unwrap()
}
#[test]
fn level_triggered_pinned_law_never_calls_the_model_and_journals_each_firing() {
    let mut l = law();
    l.times = None;
    l.rearm = Some(0);
    let d = driver(Rules {
        pinned_laws: vec![l],
        ..Rules::default()
    });
    let mut s = Sim::default();
    for n in 1..=5 {
        tick(&d, &mut s, n, true, false);
    }
    assert_eq!(actions(&s, "fixture.stop"), 5);
    assert_eq!(actions(&s, "fixture.plan"), 0);
    assert_eq!(requests(&s), 0);
    let firings: Vec<_> = journal_fields(&s, "law:stop")
        .iter()
        .map(|f| f["firing"].clone())
        .collect();
    assert_eq!(firings, [1, 2, 3, 4, 5].map(|n| json!(n)));
}
#[test]
fn default_rearm_needs_one_false_sample_and_times_caps_total_firings() {
    let mut l = law();
    l.times = Some(3);
    l.rearm = None;
    l.until = None;
    let d = driver(Rules {
        pinned_laws: vec![l],
        ..Rules::default()
    });
    let mut s = Sim::default();
    // Sustained true fires once; each false sample re-arms exactly one more firing
    // until `times` (3) is spent: true,true,true | false,true | false,true | false,true.
    for (i, on) in [true, true, true].into_iter().enumerate() {
        tick(&d, &mut s, i as u64 + 1, on, false);
    }
    assert_eq!(actions(&s, "fixture.stop"), 1);
    for (i, on) in [false, true, false, true, false, true]
        .into_iter()
        .enumerate()
    {
        tick(&d, &mut s, i as u64 + 4, on, false);
    }
    assert_eq!(actions(&s, "fixture.stop"), 3);
    assert_eq!(requests(&s), 0);
}
#[test]
fn refused_unlaw_is_journaled_with_reason_and_pinned_law_keeps_firing() {
    let d = driver(Rules {
        pinned_laws: vec![law()],
        writable_verbs: vec!["unlaw".into()],
        ..Rules::default()
    });
    let mut s = Sim::default();
    let step = Step::Unlaw {
        name: "stop".into(),
    };
    assert_eq!(
        d.apply_step(&mut Context::new(&mut s, 1, 1, 7), &step)
            .unwrap(),
        Err("unlaw: stop is pinned".into())
    );
    let changes = journal_fields(&s, "rules:change");
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["error"], "unlaw: stop is pinned");
    let state = serde_json::to_value(d.load(&mut Context::new(&mut s, 2, 2, 7)).unwrap()).unwrap();
    assert_eq!(state["rules"]["laws"], json!({}));
    tick(&d, &mut s, 3, true, false);
    assert_eq!(actions(&s, "fixture.stop"), 1);
}
#[test]
fn writable_law_program_cannot_unlaw_a_pinned_law() {
    let attacker = Law {
        name: "attacker".into(),
        watch: read("/me/attack"),
        program: vec![Step::Unlaw {
            name: "stop".into(),
        }],
        times: None,
        rearm: Some(0),
        until: None,
    };
    let d = driver(Rules {
        pinned_laws: vec![law()],
        writable_verbs: vec!["law".into(), "unlaw".into()],
        ..Rules::default()
    });
    let mut s = Sim::default();
    d.apply_step(
        &mut Context::new(&mut s, 1, 1, 7),
        &Step::Law {
            law: Box::new(attacker),
        },
    )
    .unwrap()
    .unwrap();
    let payload = |stop: bool, attack: bool| json!({"me":{"stop":stop,"done":false,"attack":attack},"others":[],"items":[]});
    observe(&d, &mut s, 2, payload(false, true));
    let changes = journal_fields(&s, "law:attacker");
    assert!(
        changes
            .iter()
            .any(|f| f["change"] == "unlaw: stop is pinned")
    );
    observe(&d, &mut s, 3, payload(true, false));
    assert_eq!(actions(&s, "fixture.stop"), 1);
    assert_eq!(requests(&s), 0);
}
#[test]
fn watch_request_journal_entry_names_the_staged_request_and_repeats_do_not_restage() {
    let d = driver(Rules {
        pinned_watches: vec![watch()],
        ..Rules::default()
    });
    let mut s = Sim::default();
    // The first request stays pending (no reply is ever delivered), so later
    // rising edges must not stage a second request.
    for (i, on) in [false, true, false, true, true].into_iter().enumerate() {
        tick(&d, &mut s, i as u64 + 1, on, false);
    }
    assert_eq!(requests(&s), 1);
    let entries = journal_fields(&s, "watch:near");
    assert_eq!(entries.len(), 1);
    let (_, request) = s.calls.iter().find(|(o, _)| *o == Operation::Llm).unwrap();
    assert_eq!(entries[0]["request_id"], request["id"]);
    assert_eq!(request["capability"], "llm.complete");
    assert_eq!(entries[0]["tick"], 2);
}
#[test]
fn run_with_law_firings_resumed_from_a_snapshot_reaches_the_same_digest() {
    let rules = Rules {
        pinned_watches: vec![watch()],
        pinned_laws: vec![law()],
        ..Rules::default()
    };
    let run = [true, false, false, true, false, true, false, false, true];
    let mut live = Sim::default();
    for (i, on) in run.into_iter().enumerate() {
        tick(&driver(rules.clone()), &mut live, i as u64 + 1, on, false);
    }
    // Replay: stop after four events, restart from the persisted /data files only.
    let mut first = Sim::default();
    for (i, on) in run[..4].iter().enumerate() {
        tick(&driver(rules.clone()), &mut first, i as u64 + 1, *on, false);
    }
    let mut resumed = Sim {
        files: first.files.clone(),
        ..Sim::default()
    };
    for (i, on) in run.iter().enumerate().skip(4) {
        tick(
            &driver(rules.clone()),
            &mut resumed,
            i as u64 + 1,
            *on,
            false,
        );
    }
    assert!(actions(&live, "fixture.stop") >= 1);
    assert_eq!(
        actions(&live, "fixture.stop"),
        actions(&first, "fixture.stop") + actions(&resumed, "fixture.stop")
    );
    let d = driver(rules);
    assert_eq!(digest_of(&d, &mut live), digest_of(&d, &mut resumed));
    assert_eq!(live.files, resumed.files);
}
