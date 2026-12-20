//! Every shared `exprs.json` case is routed through an Arc `If` condition, so watch and Arc
//! expression semantics cannot drift: the branch taken must equal `Expr::evaluate`'s truthiness,
//! and anything that is not a boolean (including invalid expressions) must be refused by Arc.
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
    #[allow(dead_code)]
    expected: Value,
    invalid: bool,
}

fn kit() -> Kit {
    BTreeMap::from([
        (
            "ok".into(),
            Verb {
                impact: 0,
                args: BTreeMap::new(),
            },
        ),
        (
            "fail".into(),
            Verb {
                impact: 0,
                args: BTreeMap::new(),
            },
        ),
    ])
}

fn run(machine: &mut Machine, world: &Value, budget: u64) -> Result<Vec<Effect>, Error> {
    machine.apply(
        Input::Tick,
        world,
        &kit(),
        500,
        &(),
        &mut Budget::new(budget),
    )
}

#[test]
fn every_shared_expression_decides_an_arc_if_identically() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("fixtures/exprs.json")).unwrap();
    assert!(cases.len() >= 13);
    let total = cases.len();
    let mut covered = 0;
    for c in cases {
        let watch = c
            .expr
            .evaluate(&c.observation, None, &(), &mut Budget::new(100_000));
        assert_eq!(watch.is_err(), c.invalid, "{}", c.name);
        let source = json!({"body":[{
            "op":"If","cond":c.expr,
            "body":[{"op":"Act","verb":"ok"}],
            "otherwise":[{"op":"Act","verb":"fail"}]
        }]});
        let program = match Program::parse(&source.to_string(), &kit()) {
            Ok(program) => program,
            // Parse-time refusal (e.g. float literals) is an acceptable way to refuse an invalid case.
            Err(e) => {
                assert!(c.invalid, "{}: valid case refused: {e:?}", c.name);
                covered += 1;
                continue;
            }
        };
        let world = &c.observation["world"];
        let mut machine = Machine::new(program);
        let before = serde_json::to_value(&machine).unwrap();
        let result = run(&mut machine, world, 100_000);
        match watch {
            Ok(Value::Bool(truth)) => {
                let effects = result.unwrap_or_else(|e| panic!("{}: {e:?}", c.name));
                let want = if truth { "ok" } else { "fail" };
                assert!(
                    matches!(&effects[..], [Effect::Act { verb, .. }] if verb == want),
                    "{}: {effects:?}",
                    c.name
                );
            }
            // A non-boolean condition is refused, transactionally, exactly like an invalid one.
            other => {
                assert!(
                    !matches!(other, Err(EvalError::Exhausted)),
                    "{}: unexpected exhaustion",
                    c.name
                );
                assert!(
                    matches!(result, Err(Error::Invalid(_))),
                    "{}: {result:?}",
                    c.name
                );
                assert_eq!(
                    before,
                    serde_json::to_value(&machine).unwrap(),
                    "{}",
                    c.name
                );
            }
        }
        covered += 1;
    }
    assert_eq!(covered, total, "every exprs.json case must be covered");
}
