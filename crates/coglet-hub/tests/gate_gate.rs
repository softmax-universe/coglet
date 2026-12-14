#![cfg(feature = "optimizer-operator")]
use coglet_hub::gate::{Candidate, Gate, GateFailure, GateVerdict};

#[test]
fn missing_prediction_is_rejected() {
    let gate = Gate::new(vec![]).unwrap();
    let verdict = gate.admit_candidate(Candidate {
        wasm: &[],
        prediction: None,
        rehearsal: None,
    });
    assert!(
        matches!(verdict, GateVerdict::Rejected(f) if f.contains(&GateFailure::MissingPrediction))
    );
}

#[test]
fn prediction_without_rehearsal_is_rejected() {
    let gate = Gate::new(vec![]).unwrap();
    let prediction = common::prediction();
    let verdict = gate.admit_candidate(Candidate {
        wasm: &[],
        prediction: Some(&prediction),
        rehearsal: None,
    });
    assert!(
        matches!(verdict, GateVerdict::Rejected(f) if f.contains(&GateFailure::MissingRehearsal))
    );
}

#[test]
fn invalid_prediction_is_rejected_before_rehearsal() {
    let gate = Gate::new(vec![]).unwrap();
    let mut prediction = common::prediction();
    prediction.max_surprise_rate = 1000;
    assert!(
        matches!(gate.admit_candidate(Candidate { wasm: &[], prediction: Some(&prediction), rehearsal: None }),
        GateVerdict::Rejected(f) if f.iter().any(|f| matches!(f, GateFailure::InvalidPrediction(_))))
    );
    assert!(gate.rehearse(&[], &prediction).is_err());
}

#[path = "gate_support/mod.rs"]
mod common;
