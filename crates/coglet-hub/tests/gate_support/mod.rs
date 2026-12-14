#![allow(dead_code)]
use coglet_hub::gate::{prediction::TryPrediction, statements::*};
use serde_json::json;
pub fn reading() -> Reading {
    Reading {
        field: "position".into(),
        pointer: "/x".into(),
    }
}
pub fn rule() -> Rule {
    Rule {
        id: "moves".into(),
        start: Start::TryStart,
        when: vec![],
        expect: vec![Predicate {
            reading: reading(),
            op: Operator::ChangeAtLeast,
            value: Scalar::Integer(1),
        }],
        within_steps: 1,
        unless_changed: vec![],
    }
}
pub fn prediction() -> TryPrediction {
    TryPrediction {
        policy_version: "policy-2".into(),
        expect: vec![rule()],
        within_steps: 1,
        max_surprise_rate: 0,
    }
}
pub fn step(step: u64, x: i64) -> TraceStep {
    TraceStep {
        episode: "run-1/episode-1".into(),
        step,
        policy_version: "policy-2".into(),
        observation: json!({"x":x}),
    }
}
