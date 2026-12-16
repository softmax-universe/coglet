//! Run: cargo run --locked -p coglet-surface-rust --example skill_capsule
//! Inert archive trial only: no backend, provider, grants, IO or persistence.
use coglet_surface_rust::skill_capsule::*;
fn main() {
    let city = Value::Text("Paris".into());
    let route = Value::Integer(7);
    let trace = Trace {
        id: "authorized-archive-42".into(),
        source_skill: "travel-skill-revision-3".into(),
        parameters: vec![("destination".into(), city.clone())],
        calls: vec![
            ArchivedCall {
                id: "lookup".into(),
                operation: "route.lookup".into(),
                authorized: true,
                succeeded: true,
                arguments: vec![("city".into(), city)],
                outputs: vec![("route".into(), route.clone())],
            },
            ArchivedCall {
                id: "explain".into(),
                operation: "route.explain".into(),
                authorized: true,
                succeeded: true,
                arguments: vec![("route".into(), route.clone())],
                outputs: vec![],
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
                equals: route.clone(),
            }],
            instruction: None,
        },
        Step {
            call: "explain".into(),
            operation: "route.explain".into(),
            arguments: vec![(
                "route".into(),
                Binding::Output {
                    call: "lookup".into(),
                    field: "route".into(),
                },
            )],
            guards: vec![],
            instruction: Some("Explain route tradeoffs in the traveler's language".into()),
        },
    ];
    let capsule = Capsule::compile(&trace, &steps).expect("grounded authorized archive");
    let parameters = vec![("destination".into(), Value::Text("東京".into()))];
    let mut recording = vec![RecordedOutcome {
        call: "lookup".into(),
        operation: "route.lookup".into(),
        succeeded: true,
        outputs: vec![("route".into(), route)],
    }];
    let residual = capsule.trial(&parameters, &recording).unwrap();
    assert_eq!(residual.calls.len(), 1);
    assert!(matches!(residual.stop, Stop::Residual { .. }));
    println!(
        "Grounded lookup retained; judgment remains residual: {:?}",
        residual.stop
    );
    recording[0].outputs[0].1 = Value::Integer(99);
    let fallback = capsule.trial(&parameters, &recording).unwrap();
    assert!(fallback.calls.is_empty());
    assert!(matches!(
        fallback.stop,
        Stop::Fallback {
            reason: FallbackReason::Guard,
            ..
        }
    ));
    println!(
        "Changed route refuses lookup atomically; source {}: {:?}",
        fallback.source_skill, fallback.stop
    );
}
