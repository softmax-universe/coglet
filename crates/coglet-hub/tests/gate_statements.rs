#![cfg(feature = "optimizer-operator")]
#[path = "gate_support/mod.rs"]
mod common;
use coglet_hub::gate::statements::*;
use common::*;
use serde_json::json;
#[test]
fn formal_rule_pass_fail_scoring() {
    let rules = [rule()];
    let pass = score_statements(&rules, &[step(0, 0), step(1, 2)]);
    assert!(pass.passed());
    assert_eq!(pass.rules[0].passed, 1);
    let fail = score_statements(&rules, &[step(0, 0), step(1, 0)]);
    assert_eq!(fail.rules[0].failed, 1);
    assert_eq!(fail.rules[0].failed_steps, vec![1]);
    assert_eq!(fail.rules[0].not_triggered, 1);
}
#[test]
fn missing_float_gap_and_policy_changes_never_pass() {
    for trace in [
        vec![step(0, 0)],
        vec![step(0, 0), step(2, 2)],
        vec![
            step(0, 0),
            TraceStep {
                observation: json!({}),
                ..step(1, 2)
            },
        ],
        vec![
            step(0, 0),
            TraceStep {
                observation: json!({"x":1.5}),
                ..step(1, 2)
            },
        ],
        vec![
            step(0, 0),
            TraceStep {
                policy_version: "other".into(),
                ..step(1, 2)
            },
        ],
    ] {
        assert!(!score_statements(&[rule()], &trace).passed());
    }
}
#[test]
fn unless_changed_interrupts_and_checked_delta_does_not_overflow() {
    let mut r = rule();
    r.unless_changed = vec![reading()];
    assert_eq!(
        score_statements(&[r], &[step(0, 0), step(1, 2)]).rules[0].inconclusive,
        1
    );
    assert!(score_statements(&[rule()], &[step(0, i64::MIN), step(1, i64::MAX)]).passed());
}
#[test]
fn transitions_and_repeated_event_ids_open_only_once() {
    let mut r = rule();
    r.start = Start::WhenBecomesTrue;
    r.when = vec![Predicate {
        reading: reading(),
        op: Operator::AtLeast,
        value: Scalar::Integer(1),
    }];
    r.expect[0].op = Operator::AtLeast;
    let trace = [
        step(0, 0),
        step(1, 1),
        step(2, 1),
        step(3, 0),
        step(4, 1),
        step(5, 1),
    ];
    let card = score_statements(&[r.clone()], &trace);
    assert_eq!(card.rules[0].passed, 2);
    r.start = Start::EventChanged(reading());
    r.when.clear();
    let card = score_statements(&[r], &[step(0, 1), step(1, 1), step(2, 1)]);
    assert_eq!(card.rules[0].passed, 1);
    assert_eq!(card.rules[0].not_triggered, 2);
}
#[test]
fn scalar_fact_roundtrip_and_invalid_predicates() {
    assert!(serde_json::from_value::<Scalar>(json!(1.25)).is_err());
    let fact = Statement::Fact(Fact {
        reading: reading(),
        value: Scalar::Integer(2),
        provenance: Provenance {
            episode: "recorded-run/episode-1".into(),
            step: 7,
            pointer: "/x".into(),
        },
    });
    assert_eq!(
        serde_json::from_slice::<Statement>(&serde_json::to_vec(&fact).unwrap()).unwrap(),
        fact
    );
    let mut r = rule();
    r.expect[0].value = Scalar::Bool(true);
    assert!(r.validate().is_err());
    r = rule();
    r.expect[0].reading.pointer = "/bad~2".into();
    assert!(r.validate().is_err());
}
