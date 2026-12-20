use coglet_fast_loop::{Budget, State, arc::*};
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
fn act(verb: &str, join: &str) -> Value {
    json!({"op":"Act","verb":verb,"then":join})
}
fn apply(m: &mut Machine, input: Input, world: &Value) -> Vec<Effect> {
    m.apply(input, world, &kit(), 500, &(), &mut Budget::new(1_000_000))
        .unwrap()
}
fn run(program: Program, fail: bool, yes: bool, restart: bool) -> (Vec<Effect>, Vec<String>) {
    let mut state = State {
        plan: Some(Machine::new(program)),
        ..State::default()
    };
    let mut trace = vec![];
    let mut digests = vec![];
    let world = json!({"yes":yes});
    for _ in 0..20 {
        let effects = apply(state.plan.as_mut().unwrap(), Input::Tick, &world);
        trace.extend(effects.clone());
        state.tick += 1;
        if restart {
            state = serde_json::from_slice(&state.to_bytes().unwrap()).unwrap();
        }
        digests.push(state.digest().unwrap());
        for effect in effects {
            if let Effect::Act { id, verb, .. } = effect {
                apply(
                    state.plan.as_mut().unwrap(),
                    Input::Outcome {
                        id,
                        result: if fail && verb == "a" {
                            Err("broken".into())
                        } else {
                            Ok(json!("bound"))
                        },
                    },
                    &world,
                );
                if restart {
                    state = serde_json::from_slice(&state.to_bytes().unwrap()).unwrap();
                }
                digests.push(state.digest().unwrap());
            }
        }
    }
    (trace, digests)
}

#[test]
fn nested_control_flow_joins_failure_and_restart_match_json() {
    let text = r#"group {
        loop(2) {
            if({"op":"Read","pointer":"/world/yes"}) {
                a(); if_ok: b(); if_failed: say(recovered); always: b()
            } else { group { say(no); if(false) { a() } else { b() } } }
        }
    }"#;
    let source = json!({"body":[{"op":"Group","body":[{"op":"Loop","times":2,"body":[{
        "op":"If","cond":{"op":"Read","pointer":"/world/yes"},
        "body":[act("a","IfOk"),act("b","IfOk"),{"op":"Act","verb":"say","then":"IfFailed","args":{"text":{"op":"Literal","value":"recovered"}}},act("b","Always")],
        "otherwise":[{"op":"Group","body":[{"op":"Act","verb":"say","args":{"text":{"op":"Literal","value":"no"}}},{"op":"If","cond":{"op":"Literal","value":false},"body":[act("a","IfOk")],"otherwise":[act("b","IfOk")]}]}]
    }]}]}]});
    let text = Program::parse(text, &kit()).unwrap();
    let json = Program::parse(&source.to_string(), &kit()).unwrap();
    assert_eq!(
        serde_json::to_value(&text).unwrap(),
        serde_json::to_value(&json).unwrap()
    );
    for fail in [false, true] {
        for yes in [false, true] {
            let expected = run(json.clone(), fail, yes, false);
            assert_eq!(run(text.clone(), fail, yes, false), expected);
            assert_eq!(run(text.clone(), fail, yes, true), expected);
            assert_eq!(run(json.clone(), fail, yes, true), expected);
            assert!(!expected.0.is_empty());
        }
    }
}

#[test]
fn strict_blocks_and_kit_validation_reject_before_a_program_exists() {
    for text in [
        "a(); group { b()",
        "a(); if(true) { b()",
        "a(); loop(2) { b()",
        "if(true) a()",
        "if(true) { a() } else a()",
        "else { a() }",
        "group { a( }",
        "group { a() )) }",
        "group { a() }}",
        "group { a() } trailing",
        "if() { a() }",
        "if({}) { a() }",
        "if({\"op\":\"Eval\"}) { a() }",
        "loop() {}",
        "loop(0) {}",
        "loop(1025) {}",
        "loop(-1) {}",
        "loop(1.5) {}",
        "loop(4294967296) {}",
        "group { evil() }",
        "if(false) { evil() }",
        "if(true) {} else { evil() }",
        "a(); say()",
        "group { a({\"x\":1}) }",
        "say({\"text\":1})",
        "say({\"text\":\"ok\",\"extra\":1})",
        "sometimes: a()",
        "always: group { a() }",
        "if_failed: if(true) { a() }",
        "group { say({\"text\":\"unclosed}) }",
        "say({\"text\":[]])",
    ] {
        assert!(Program::parse(text, &kit()).is_err(), "accepted {text}");
    }
}

#[test]
fn byte_depth_node_and_emitted_instruction_bounds() {
    assert!(Program::parse(&" ".repeat(MAX_BYTES + 1), &kit()).is_err());
    let too_long_prefix = format!("{}</think>a()", "x".repeat(MAX_BYTES));
    assert!(Program::parse(&too_long_prefix, &kit()).is_err());
    let nested = |n| format!("{}a(){}", "group {".repeat(n), "}".repeat(n));
    assert!(Program::parse(&nested(16), &kit()).is_ok());
    assert!(Program::parse(&nested(17), &kit()).is_err());
    assert!(Program::parse(&"group {}".repeat(257), &kit()).is_err());
    assert!(Program::parse(&"a()".repeat(256), &kit()).is_ok());
    assert!(Program::parse(&"a()".repeat(257), &kit()).is_err());
    // 86 AST nodes, but 258 compiled instructions: check compiler overhead too.
    assert!(Program::parse(&"if(true) { a() }".repeat(86), &kit()).is_err());
    assert!(Program::parse("loop(1024) {}", &kit()).is_ok());
    assert!(
        Program::parse(
            &format!("say({}0{})", "[".repeat(65), "]".repeat(65)),
            &kit()
        )
        .is_err()
    );
}

#[test]
fn legacy_kit_names_and_control_keywords_remain_callable() {
    let mut kit = kit();
    for verb in [
        "speech.speak",
        "move-to",
        "if",
        "loop",
        "group",
        "else",
        "été",
        "two words",
    ] {
        kit.insert(
            verb.into(),
            Verb {
                impact: 0,
                args: BTreeMap::new(),
            },
        );
        for text in [
            format!("{verb}()"),
            format!("{verb}("),
            format!("always: {verb}()"),
            format!("group {{ {verb}() }}"),
        ] {
            let parsed = Program::parse(&text, &kit).unwrap_or_else(|e| panic!("{text}: {e:?}"));
            let expected =
                Program::parse(&json!({"body":[act(verb,"Always")]}).to_string(), &kit).unwrap();
            // Group lowers transparently; default IfOk differs from Always only in code.
            let mut machine = Machine::new(parsed);
            let mut expected = Machine::new(expected);
            let tick = |m: &mut Machine| {
                m.apply(
                    Input::Tick,
                    &Value::Null,
                    &kit,
                    500,
                    &(),
                    &mut Budget::new(100_000),
                )
                .unwrap()
            };
            assert_eq!(tick(&mut machine), tick(&mut expected), "{text}");
        }
    }
    assert!(Program::parse("if(true) { loop(2) { group { a() } } }", &kit).is_ok());
}

#[test]
fn forgiving_calls_and_quoted_delimiters_are_preserved() {
    for text in [
        "a(",
        "a()),;",
        "a() b()",
        "<think>ignore</think>a()",
        "say(hello)",
        "say(\"hello\",)",
        "say({\"text\":\"hello\"})",
    ] {
        assert!(Program::parse(text, &kit()).is_ok(), "{text}");
    }
    let p = Program::parse(
        r#"group { say({"text":"braces } [ ( ) ; and \\\" quoted"}) }"#,
        &kit(),
    )
    .unwrap();
    let (trace, _) = run(p, false, true, true);
    assert_eq!(trace.len(), 1);
    assert!(matches!(&trace[0], Effect::Act {verb, ..} if verb == "say"));
}
