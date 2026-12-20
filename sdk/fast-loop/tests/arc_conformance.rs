use coglet_fast_loop::{Budget, State, arc::*};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn kit() -> Kit {
    BTreeMap::from([
        (
            "a".into(),
            Verb {
                impact: 200,
                args: BTreeMap::new(),
            },
        ),
        (
            "b".into(),
            Verb {
                impact: 800,
                args: BTreeMap::new(),
            },
        ),
        (
            "say".into(),
            Verb {
                impact: 0,
                args: BTreeMap::from([("text".into(), ArgType::String)]),
            },
        ),
    ])
}
fn apply(m: &mut Machine, input: Input, w: &Value) -> Vec<Effect> {
    m.apply(input, w, &kit(), 500, &(), &mut Budget::new(100_000))
        .unwrap()
}
#[derive(Deserialize)]
struct Case {
    name: String,
    program: Value,
    #[serde(default)]
    fail: Vec<String>,
    #[serde(default)]
    world: Value,
    #[serde(default)]
    trace: Vec<String>,
    #[serde(default)]
    invalid: bool,
    /// Parses, but the first tick is refused and leaves the machine unchanged.
    #[serde(default)]
    refused: bool,
}
#[test]
fn language_neutral_corpus() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("fixtures/arcs.json")).unwrap();
    assert!(cases.len() >= 40);
    assert!(cases.iter().filter(|c| c.name.starts_with("expr-")).count() >= 8);
    for c in cases {
        let text = c
            .program
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| c.program.to_string());
        let p = Program::parse(&text, &kit());
        if c.invalid {
            assert!(p.is_err(), "{} accepted", c.name);
            continue;
        }
        let mut m = Machine::new(p.unwrap_or_else(|e| panic!("{}: {e:?}", c.name)));
        if c.refused {
            let before = serde_json::to_value(&m).unwrap();
            let result = m.apply(
                Input::Tick,
                &c.world,
                &kit(),
                500,
                &(),
                &mut Budget::new(100_000),
            );
            assert!(
                matches!(result, Err(Error::Invalid(_))),
                "{}: {result:?}",
                c.name
            );
            assert_eq!(before, serde_json::to_value(&m).unwrap(), "{}", c.name);
            assert!(c.trace.is_empty(), "{}", c.name);
            continue;
        }
        let mut trace = vec![];
        for _ in 0..20 {
            let effects = apply(&mut m, Input::Tick, &c.world);
            for effect in effects {
                if let Effect::Act { id, verb, args } = effect {
                    trace.push(if verb == "say" {
                        format!("say:{}", args["text"].as_str().unwrap())
                    } else {
                        verb.clone()
                    });
                    let result = if c.fail.contains(&verb) {
                        Err("broken".into())
                    } else {
                        Ok(json!("bound"))
                    };
                    apply(&mut m, Input::Outcome { id, result }, &c.world);
                }
            }
        }
        assert_eq!(trace, c.trace, "{}", c.name);
    }
}
fn program(s: &str) -> Program {
    Program::parse(s, &kit()).unwrap()
}
#[test]
fn recorded_mid_plan_arrival_survives_state_restart_and_digest() {
    fn run(restart: bool) -> (String, Vec<Effect>) {
        let mut state: State<Machine> = State {
            plan: Some(Machine::new(program("b(); a()"))),
            ..State::default()
        };
        let mut trace = vec![];
        for input in [
            Input::Tick,
            Input::Arrive(program("say(new)")),
            Input::Tick,
            Input::Outcome {
                id: 0,
                result: Err("failed".into()),
            },
            Input::Tick,
            Input::Outcome {
                id: 1,
                result: Ok(Value::Null),
            },
            Input::Tick,
        ] {
            trace.extend(apply(state.plan.as_mut().unwrap(), input, &json!({})));
            state.tick += 1;
            if restart {
                state = serde_json::from_slice(&state.to_bytes().unwrap()).unwrap();
            }
        }
        (state.digest().unwrap(), trace)
    }
    let (digest, trace) = run(false);
    assert_eq!((digest, trace.clone()), run(true));
    assert_eq!(trace.len(), 2);
    assert!(matches!(&trace[1],Effect::Act { verb,.. } if verb == "say"));
}
#[test]
fn high_impact_waits_low_impact_cancels_and_stop_never_waits() {
    for (s, waits) in [("b()", true), ("a()", false)] {
        let mut m = Machine::new(program(s));
        apply(&mut m, Input::Tick, &Value::Null);
        let effects = apply(&mut m, Input::Arrive(program("say(new)")), &Value::Null);
        assert_eq!(effects.is_empty(), waits);
        let effects = m
            .apply(
                Input::Stop,
                &Value::Null,
                &kit(),
                u16::MAX,
                &(),
                &mut Budget::new(0),
            )
            .unwrap();
        assert_eq!(effects.len(), usize::from(waits));
        assert_eq!(m.status, Status::Stopped);
        assert!(apply(&mut m, Input::Tick, &Value::Null).is_empty());
    }
}
#[test]
fn until_requires_world_evidence_and_drop_is_not_reached() {
    let p =
        program(r#"{"body":[{"op":"FinishGoal"}],"until":{"op":"Read","pointer":"/world/done"}}"#);
    let mut m = Machine::new(p.clone());
    apply(&mut m, Input::Tick, &json!({"done":false}));
    assert_eq!(m.status, Status::Running);
    assert_eq!(m.failure().unwrap().verb, "finish_goal");
    apply(&mut m, Input::Tick, &json!({"done":true}));
    assert_eq!(m.status, Status::Reached);
    let mut m = Machine::new(program(
        r#"{"body":[{"op":"DropGoal"}],"until":{"op":"Literal","value":false}}"#,
    ));
    apply(&mut m, Input::Tick, &Value::Null);
    assert_eq!(m.status, Status::Dropped);
}
#[test]
fn when_rearm_counts_recorded_false_ticks_and_until_exits() {
    let mut m = Machine::new(program(
        r#"{"body":[{"op":"When","cond":{"op":"Read","pointer":"/world/yes"},"times":2,"rearm":2,"body":[{"op":"Act","verb":"a"}]}]}"#,
    ));
    let mut count = 0;
    for yes in [true, true, false, true, false, false, true, true] {
        for e in apply(&mut m, Input::Tick, &json!({"yes":yes})) {
            if let Effect::Act { id, .. } = e {
                count += 1;
                apply(
                    &mut m,
                    Input::Outcome {
                        id,
                        result: Ok(Value::Null),
                    },
                    &Value::Null,
                );
            }
        }
    }
    assert_eq!(count, 2);
    assert_eq!(m.status, Status::Completed);
}
#[test]
fn errors_are_transactional_and_resource_bounds_are_enforced() {
    let mut m = Machine::new(program("a()"));
    let before = serde_json::to_vec(&m).unwrap();
    assert_eq!(
        m.apply(
            Input::Tick,
            &Value::Null,
            &kit(),
            500,
            &(),
            &mut Budget::new(0)
        ),
        Err(Error::Exhausted)
    );
    assert_eq!(before, serde_json::to_vec(&m).unwrap());
    assert!(Program::parse(&"a()".repeat(257), &kit()).is_err());
    assert!(Program::parse(&" ".repeat(MAX_BYTES + 1), &kit()).is_err());
    let mut n = json!({"op":"Act","verb":"a"});
    for _ in 0..18 {
        n = json!({"op":"Group","body":[n]});
    }
    assert!(Program::parse(&json!({"body":[n]}).to_string(), &kit()).is_err());
    let mut m = Machine::new(program(
        r#"{"body":[{"op":"Act","verb":"say","args":{"text":{"op":"Read","pointer":"/world/text"}}}]}"#,
    ));
    assert!(
        m.apply(
            Input::Tick,
            &json!({"text":12}),
            &kit(),
            500,
            &(),
            &mut Budget::new(1000)
        )
        .is_err()
    );
    assert!(
        m.apply(
            Input::Tick,
            &json!({"text":"ok"}),
            &kit(),
            500,
            &(),
            &mut Budget::new(1000)
        )
        .is_ok()
    );
}
mod cold_review_regressions {
    use coglet_fast_loop::{Budget, arc::*};
    use serde_json::{Value, json};
    use std::collections::BTreeMap;
    fn kit() -> Kit {
        BTreeMap::from([(
            "a".into(),
            Verb {
                impact: 200,
                args: BTreeMap::new(),
            },
        )])
    }
    fn apply(m: &mut Machine, i: Input, w: Value, t: u16) -> Vec<Effect> {
        m.apply(i, &w, &kit(), t, &(), &mut Budget::new(1_000_000))
            .unwrap()
    }
    #[test]
    fn changed_until_never_reaches() {
        let p = Program::parse(
            &json!({"body":[],"until":{"op":"Changed","expr":{"op":"Read","pointer":"/world/x"}}})
                .to_string(),
            &kit(),
        )
        .unwrap();
        let mut m = Machine::new(p);
        apply(&mut m, Input::Tick, json!({"x":0}), 300);
        let mut m: Machine = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
        apply(&mut m, Input::Tick, json!({"x":1}), 300);
        assert_eq!(m.status, Status::Reached, "changed world must close goal");
    }
    #[test]
    fn loop_pending_impact_is_counted_twice() {
        let p = Program::parse(
            &json!({"body":[{"op":"Loop","times":2,"body":[{"op":"Act","verb":"a"}]}]}).to_string(),
            &kit(),
        )
        .unwrap();
        let mut m = Machine::new(p);
        assert_eq!(apply(&mut m, Input::Tick, Value::Null, 300).len(), 1);
        let score = m.remaining_impact();
        let effects = apply(
            &mut m,
            Input::Arrive(Program::parse("a()", &kit()).unwrap()),
            Value::Null,
            300,
        );
        assert_eq!(
            (score, effects),
            (200, vec![Effect::Cancel { id: 0 }]),
            "one loop verb counts once"
        );
    }
    #[test]
    fn false_when_until_should_not_evaluate_missing_condition() {
        let p=Program::parse(&json!({"body":[{"op":"When","times":1,"cond":{"op":"Read","pointer":"/world/missing"},"until":{"op":"Literal","value":true},"body":[{"op":"Act","verb":"a"}]}]}).to_string(),&kit()).unwrap();
        let mut m = Machine::new(p);
        let result = m.apply(
            Input::Tick,
            &json!({}),
            &kit(),
            300,
            &(),
            &mut Budget::new(1_000_000),
        );
        assert!(
            result.is_ok(),
            "until=true should exit without testing cond: {result:?}"
        );
    }
}
