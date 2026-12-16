use coglet_surface_rust::skill_capsule::*;

fn int(n: i64) -> Value {
    Value::Integer(n)
}
fn f(k: &str, v: Value) -> Fields {
    vec![(k.into(), v)]
}
fn fixture() -> (Trace, Vec<Step>, Vec<RecordedOutcome>) {
    let trace = Trace {
        id: "archive-旅行🦀".into(),
        source_skill: "skill-配送".into(),
        parameters: f("destination", Value::Text("Paris".into())),
        calls: vec![
            ArchivedCall {
                id: "lookup".into(),
                operation: "route.lookup".into(),
                authorized: true,
                succeeded: true,
                arguments: f("city", Value::Text("Paris".into())),
                outputs: f("route", int(7)),
            },
            ArchivedCall {
                id: "describe".into(),
                operation: "route.describe".into(),
                authorized: true,
                succeeded: true,
                arguments: f("route", int(7)),
                outputs: f("ready", Value::Boolean(true)),
            },
        ],
    };
    let steps = vec![
        Step {
            call: "lookup".into(),
            operation: "route.lookup".into(),
            arguments: vec![("city".into(), Binding::Parameter("destination".into()))],
            guards: vec![Guard {
                field: "route".into(),
                equals: int(7),
            }],
            instruction: None,
        },
        Step {
            call: "describe".into(),
            operation: "route.describe".into(),
            arguments: vec![(
                "route".into(),
                Binding::Output {
                    call: "lookup".into(),
                    field: "route".into(),
                },
            )],
            guards: vec![Guard {
                field: "ready".into(),
                equals: Value::Boolean(true),
            }],
            instruction: None,
        },
    ];
    let outcomes = trace
        .calls
        .iter()
        .map(|c| RecordedOutcome {
            call: c.id.clone(),
            operation: c.operation.clone(),
            succeeded: c.succeeded,
            outputs: c.outputs.clone(),
        })
        .collect();
    (trace, steps, outcomes)
}

#[test]
fn skill_capsule_grounded_trial_immutable_unicode_and_deterministic_no_backend() {
    let (mut t, mut s, o) = fixture();
    let original = (t.clone(), s.clone(), o.clone());
    let c = Capsule::compile(&t, &s).unwrap();
    assert_eq!((t.clone(), s.clone(), o.clone()), original);
    let params = f("destination", Value::Text("東京".into()));
    let a = c.trial(&params, &o).unwrap();
    assert_eq!(a, c.trial(&params, &o).unwrap());
    assert_eq!(a.stop, Stop::Completed);
    assert_eq!(a.calls[0].arguments, f("city", Value::Text("東京".into())));
    assert_eq!(a.calls[1].arguments, f("route", int(7)));
    assert_eq!(a.trace, "archive-旅行🦀");
    assert_eq!(a.source_skill, "skill-配送");
    t.id.clear();
    s[0].call.clear();
    assert_eq!(c.trial(&params, &o).unwrap(), a);
    let mut changed = a.clone();
    changed.calls.clear();
    assert_eq!(c.trial(&params, &o).unwrap(), a);
    assert_eq!(o, original.2);
}

#[test]
fn skill_capsule_guard_refusal_and_residual_fallback_are_atomic() {
    let (t, mut s, mut o) = fixture();
    let c = Capsule::compile(&t, &s).unwrap();
    o[1].outputs[0].1 = Value::Boolean(false);
    let r = c.trial(&t.parameters, &o).unwrap();
    assert_eq!(r.calls.len(), 1);
    assert_eq!(
        r.stop,
        Stop::Fallback {
            call: "describe".into(),
            reason: FallbackReason::Guard
        }
    );
    o[0].succeeded = false;
    let r = c.trial(&t.parameters, &o).unwrap();
    assert!(r.calls.is_empty());
    assert_eq!(
        r.stop,
        Stop::Fallback {
            call: "lookup".into(),
            reason: FallbackReason::Unsuccessful
        }
    );
    assert_eq!(
        c.trial(&t.parameters, &[]).unwrap().stop,
        Stop::Fallback {
            call: "lookup".into(),
            reason: FallbackReason::MissingOutcome
        }
    );
    s[1].instruction = Some("Choose a route explanation for the traveler".into());
    let c = Capsule::compile(&t, &s).unwrap();
    assert!(matches!(
        c.trial(&t.parameters, &fixture().2).unwrap().stop,
        Stop::Residual { .. }
    ));
    s[0].guards[0].equals = int(8);
    assert_eq!(Capsule::compile(&t, &s), Err(Error::Guard));
}

#[test]
fn skill_capsule_empty_malformed_duplicates_and_mismatched_evidence() {
    let (t, s, o) = fixture();
    let c = Capsule::compile(&t, &s).unwrap();
    assert_eq!(Capsule::compile(&t, &[]), Err(Error::Malformed));
    let mut bad = t.clone();
    bad.calls.clear();
    assert_eq!(Capsule::compile(&bad, &s), Err(Error::Malformed));
    let mut bad = t.clone();
    bad.parameters.clear();
    assert_eq!(Capsule::compile(&bad, &s), Err(Error::Malformed));
    for field in [0, 1, 2, 3, 4, 5, 6] {
        let mut bad = t.clone();
        match field {
            0 => bad.id = " \n".into(),
            1 => bad.calls[1].id = bad.calls[0].id.clone(),
            2 => bad.calls[0].authorized = false,
            3 => bad.calls[0].succeeded = false,
            4 => bad.calls[0].arguments[0].1 = int(9),
            5 => bad.parameters.push(bad.parameters[0].clone()),
            _ => {
                let duplicate = bad.calls[0].outputs[0].clone();
                bad.calls[0].outputs.push(duplicate);
            }
        }
        assert!(Capsule::compile(&bad, &s).is_err(), "field {field}");
    }
    let mut bad = s.clone();
    bad[1].call = "other".into();
    assert_eq!(Capsule::compile(&t, &bad), Err(Error::Evidence));
    let mut bad = s.clone();
    bad[0].arguments[0].1 = Binding::Output {
        call: "describe".into(),
        field: "ready".into(),
    };
    assert_eq!(Capsule::compile(&t, &bad), Err(Error::Binding));
    let mut bad = s.clone();
    bad[1].guards.clear();
    assert_eq!(Capsule::compile(&t, &bad), Err(Error::Guard));
    let mut bad = o.clone();
    bad[1].call = "lookup".into();
    assert_eq!(c.trial(&t.parameters, &bad), Err(Error::Evidence));
    let mut residual = s.clone();
    residual[0].instruction = Some("Review".into());
    assert_eq!(
        Capsule::compile(&t, &residual)
            .unwrap()
            .trial(&t.parameters, &bad),
        Err(Error::Evidence)
    );
    assert_eq!(c.trial(&f("destination", int(1)), &o), Err(Error::Binding));
    assert_eq!(c.trial(&vec![], &o), Err(Error::Binding));
}

fn large_fixture(
    calls: usize,
    count: usize,
    text_len: usize,
) -> (Trace, Vec<Step>, Vec<RecordedOutcome>) {
    let params: Fields = (0..count)
        .map(|i| (format!("p{i}"), Value::Text("x".repeat(text_len))))
        .collect();
    let mut t = Trace {
        id: "t".into(),
        source_skill: "s".into(),
        parameters: params.clone(),
        calls: vec![],
    };
    let mut steps = vec![];
    for i in 0..calls {
        t.calls.push(ArchivedCall {
            id: format!("c{i}"),
            operation: "demo.check".into(),
            authorized: true,
            succeeded: true,
            arguments: params.clone(),
            outputs: vec![],
        });
        steps.push(Step {
            call: format!("c{i}"),
            operation: "demo.check".into(),
            arguments: params
                .iter()
                .map(|(k, _)| (k.clone(), Binding::Parameter(k.clone())))
                .collect(),
            guards: vec![],
            instruction: None,
        });
    }
    let outcomes = t
        .calls
        .iter()
        .map(|c| RecordedOutcome {
            call: c.id.clone(),
            operation: c.operation.clone(),
            succeeded: true,
            outputs: vec![],
        })
        .collect();
    (t, steps, outcomes)
}

#[test]
fn skill_capsule_max_and_over_call_parameter_string_and_identity_bounds() {
    for (calls, params, len) in [
        (MAX_CALLS, 1, 1),
        (1, MAX_PARAMETERS, 1),
        (1, 1, MAX_STRING_BYTES),
    ] {
        let (t, s, o) = large_fixture(calls, params, len);
        let c = Capsule::compile(&t, &s).unwrap();
        assert_eq!(c.trial(&t.parameters, &o).unwrap().stop, Stop::Completed);
    }
    for (calls, params, len) in [
        (MAX_CALLS + 1, 1, 1),
        (1, MAX_PARAMETERS + 1, 1),
        (1, 1, MAX_STRING_BYTES + 1),
    ] {
        let (t, s, _) = large_fixture(calls, params, len);
        assert_eq!(Capsule::compile(&t, &s), Err(Error::Bounds));
    }
    let (mut t, s, _) = fixture();
    t.id = "🦀".repeat(MAX_ID_BYTES / 4);
    assert!(Capsule::compile(&t, &s).is_ok());
    t.id.push('x');
    assert_eq!(Capsule::compile(&t, &s), Err(Error::Bounds));
    let (t, s, mut o) = large_fixture(1, 1, 1);
    let c = Capsule::compile(&t, &s).unwrap();
    o[0].outputs = (0..MAX_FIELDS).map(|i| (format!("f{i}"), int(0))).collect();
    assert!(c.trial(&t.parameters, &o).is_ok()); // guard fallback, within shape bound
    o[0].outputs.push(("over".into(), int(0)));
    assert_eq!(c.trial(&t.parameters, &o), Err(Error::Bounds));
}

#[test]
fn skill_capsule_trace_budget_and_output_expansion_overflow_before_result() {
    let (t, s, _) = large_fixture(MAX_CALLS, MAX_PARAMETERS, MAX_STRING_BYTES);
    assert_eq!(Capsule::compile(&t, &s), Err(Error::Bounds));
    // Small archive and plan; legal larger replay parameter expands once per call.
    let (t, s, o) = large_fixture(MAX_CALLS, 3, 1);
    let c = Capsule::compile(&t, &s).unwrap();
    let params = (0..3)
        .map(|i| (format!("p{i}"), Value::Text("x".repeat(MAX_STRING_BYTES))))
        .collect();
    assert_eq!(c.trial(&params, &o), Err(Error::Bounds));
    assert_eq!(c.trial(&t.parameters, &o).unwrap().calls.len(), MAX_CALLS);
}
