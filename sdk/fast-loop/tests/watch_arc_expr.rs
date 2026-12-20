//! The same integer AST fixtures run as watch expressions and real Arc arguments.
use coglet_fast_loop::{
    Budget,
    arc::*,
    watches::{EvalError, Expr},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Case {
    name: String,
    observation: Value,
    expr: Expr,
    expected: Value,
    invalid: bool,
}

#[test]
fn shared_expression_corpus_matches_watch_and_arc() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("fixtures/exprs.json")).unwrap();
    assert!(cases.len() >= 13);
    for c in cases {
        let mut budget = Budget::new(100_000);
        let watch = c.expr.evaluate(&c.observation, None, &(), &mut budget);
        let used = budget.used();
        let mut replay_budget = Budget::new(100_000);
        assert_eq!(
            watch,
            c.expr
                .evaluate(&c.observation, None, &(), &mut replay_budget),
            "{}",
            c.name
        );
        assert_eq!(used, replay_budget.used());
        let kind = match &c.expected {
            Value::Array(_) => ArgType::Array,
            Value::Object(_) => ArgType::Object,
            Value::Bool(_) => ArgType::Boolean,
            _ => ArgType::Integer,
        };
        let kit = BTreeMap::from([(
            "capture".into(),
            Verb {
                impact: 0,
                args: BTreeMap::from([("value".into(), kind)]),
            },
        )]);
        let source = json!({"body":[{"op":"Act","verb":"capture","args":{"value":c.expr}}]});
        let program = Program::parse(&source.to_string(), &kit);
        if c.invalid {
            assert_eq!(watch, Err(EvalError::Invalid), "{}", c.name);
            if let Ok(program) = program {
                let mut machine = Machine::new(program);
                let before = serde_json::to_value(&machine).unwrap();
                assert!(
                    machine
                        .apply(
                            Input::Tick,
                            &c.observation["world"],
                            &kit,
                            500,
                            &(),
                            &mut Budget::new(100_000)
                        )
                        .is_err(),
                    "{}",
                    c.name
                );
                assert_eq!(before, serde_json::to_value(machine).unwrap(), "{}", c.name);
            }
            continue;
        }
        assert_eq!(watch.unwrap(), c.expected, "{}", c.name);
        let program = program.unwrap();
        let mut machine = Machine::new(program.clone());
        let mut arc_budget = Budget::new(100_000);
        let effects = machine
            .apply(
                Input::Tick,
                &c.observation["world"],
                &kit,
                500,
                &(),
                &mut arc_budget,
            )
            .unwrap();
        assert!(
            matches!(&effects[..], [Effect::Act { verb, args, .. }] if verb == "capture" && args["value"] == c.expected),
            "{}: {effects:?}",
            c.name
        );
        // Every insufficient budget refuses transactionally, including output copies.
        for limit in 0..arc_budget.used() {
            let mut machine = Machine::new(program.clone());
            let before = serde_json::to_value(&machine).unwrap();
            assert_eq!(
                machine.apply(
                    Input::Tick,
                    &c.observation["world"],
                    &kit,
                    500,
                    &(),
                    &mut Budget::new(limit)
                ),
                Err(Error::Exhausted),
                "{} budget {limit}",
                c.name
            );
            assert_eq!(before, serde_json::to_value(machine).unwrap());
        }
    }
}
