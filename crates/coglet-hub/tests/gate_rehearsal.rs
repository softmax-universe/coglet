#![cfg(feature = "optimizer-operator")]
#[path = "gate_support/mod.rs"]
mod common;
use coglet_hub::gate::rehearsal::Episode;
use coglet_hub::gate::statements::{Operator, Reading, Scalar};
use coglet_hub::gate::{Candidate, Gate, GateFailure, GateVerdict};
use coglet_runtime::{NativeEngine, Runtime, cbor, digest};
use serde_json::{Value, json};

fn wasm(body: &str) -> Vec<u8> {
    wat::parse_str(format!(
        r#"(module
        (memory (export "memory") 1 2)
        (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
        (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) {body}))"#
    ))
    .unwrap()
}
// Use the existing ABI fixture as a schema-valid setup seed, then RECORD fresh
// real native episodes. No hand-authored success reports or output injection.
fn corpus(code: &[u8]) -> Episode {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../conformance/abi/executable-archive.json"
    ))
    .unwrap();
    let archive = &cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "executable-provenance-control")
        .unwrap()["steps"][0]["send"]["trace"];
    let raw = hex::decode(
        archive["blobs"][archive["manifest_hash"].as_str().unwrap()]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let manifest: Value = coglet_types::decode("manifest", &raw)
        .unwrap()
        .deserialized()
        .unwrap();
    let mut setup = json!({"manifest":manifest});
    for k in [
        "initial_files",
        "initial_effect_ids",
        "initial_actions",
        "initial_inbox_wakes",
        "initial_timers",
        "initial_llm_requests",
    ] {
        setup[k] = archive[k].clone();
    }
    let raw = hex::decode(
        setup["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut provenance: Value = coglet_types::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap();
    provenance["rewritten_sha256"] = json!(digest(code));
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(code));
    setup["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(cbor(&provenance).unwrap()));
    let mut runtime = Runtime::from_fixture(&setup).unwrap();
    let mut engine = NativeEngine::new(
        code.to_vec(),
        &setup["manifest"]["budgets"],
        8_388_608,
        65_536,
    )
    .unwrap();
    for step in 0..3 {
        let mut inputs = json!({});
        for k in [
            "trace_id", "coglet", "engine", "budgets", "grants", "events", "boundary",
        ] {
            inputs[k] = archive["records"][0][k].clone();
        }
        inputs["step"] = json!(step);
        inputs["seed"] = json!(7);
        inputs["logical_time"] = json!(10 + step);
        inputs["events"][0]["logical_time"] = json!(10 + step);
        inputs["events"][0]["seq"] = json!(step);
        inputs["previous"] = runtime
            .records()
            .last()
            .map(|r| r["record_hash"].clone())
            .unwrap_or(Value::Null);
        runtime.step(&inputs, &mut engine).unwrap();
    }
    let trace = runtime.export_trace(&archive["trace_id"]).unwrap();
    Runtime::import_trace(&trace).unwrap();
    Episode {
        archive: trace,
        readings: vec![],
        expected: vec![],
    }
}
fn prediction() -> coglet_hub::gate::prediction::TryPrediction {
    let mut p = common::prediction();
    p.expect[0].expect[0].reading = Reading {
        field: "tick".into(),
        pointer: "/events/0/kind".into(),
    };
    p.expect[0].expect[0].op = Operator::Equals;
    p.expect[0].expect[0].value = Scalar::String("sensor.tick".into());
    p
}
#[test]
fn real_replay_rehearsal_catches_trapping_candidate_wasm() {
    let good = wasm("i32.const 0");
    let broken = wasm("unreachable");
    let gate = Gate::new(vec![corpus(&good)]).unwrap();
    let p = prediction();
    let evidence = gate.rehearse(&good, &p).unwrap();
    assert!(evidence.scorecard().passed(), "{:?}", evidence.scorecard());
    let verdict = gate.admit_candidate(Candidate {
        wasm: &good,
        prediction: Some(&p),
        rehearsal: Some(&evidence),
    });
    let GateVerdict::Approved(attestation) = verdict else {
        panic!("good wasm rejected: {verdict:?}")
    };
    assert_eq!(attestation.candidate_hash(), digest(&good));
    assert_eq!(attestation.prediction_hash().len(), 64);
    assert_eq!(attestation.corpus_hash().len(), 64);
    assert_eq!(attestation.scorecard_hash().len(), 64);
    let evidence = gate.rehearse(&broken, &p).unwrap();
    assert!(
        evidence
            .scorecard()
            .episodes
            .iter()
            .flat_map(|e| &e.failures)
            .any(|f| matches!(f, GateFailure::GuestFailure { .. })),
        "{:?}",
        evidence.scorecard()
    );
    assert!(matches!(
        gate.admit_candidate(Candidate {
            wasm: &broken,
            prediction: Some(&p),
            rehearsal: Some(&evidence)
        }),
        GateVerdict::Rejected(_)
    ));
}
#[test]
fn evidence_is_bound_to_wasm_prediction_and_operator_corpus() {
    let good = wasm("i32.const 0");
    let episode = corpus(&good);
    let gate = Gate::new(vec![episode.clone()]).unwrap();
    let p = prediction();
    let evidence = gate.rehearse(&good, &p).unwrap();
    assert!(evidence.scorecard().passed());
    let changed = wasm("i32.const 1");
    let mut changed_p = p.clone();
    changed_p.policy_version = "policy-3".into();
    for (g, w, pred) in [
        (&gate, changed.as_slice(), &p),
        (&gate, good.as_slice(), &changed_p),
    ] {
        assert!(
            matches!(g.admit_candidate(Candidate {wasm:w,prediction:Some(pred),rehearsal:Some(&evidence)}),GateVerdict::Rejected(f) if f.contains(&GateFailure::RehearsalBindingMismatch))
        );
    }
    let other = Gate::new(vec![episode.clone(), episode]).unwrap();
    assert!(
        matches!(other.admit_candidate(Candidate {wasm:&good,prediction:Some(&p),rehearsal:Some(&evidence)}),GateVerdict::Rejected(f) if f.contains(&GateFailure::RehearsalBindingMismatch))
    );
}
#[test]
fn missing_readings_compute_regressions_and_statement_mismatches_reject() {
    let good = wasm("i32.const 0");
    let mut episode = corpus(&good);
    episode.readings.push(Reading {
        field: "missing".into(),
        pointer: "/events/0/payload/missing".into(),
    });
    let mut r = prediction().expect.remove(0);
    r.expect[0].value = Scalar::String("wrong-event".into());
    episode.expected.push(r);
    let gate = Gate::new(vec![episode]).unwrap();
    let p = prediction();
    let evidence = gate.rehearse(&good, &p).unwrap();
    let failures = &evidence.scorecard().episodes[0].failures;
    assert!(
        failures
            .iter()
            .any(|f| matches!(f, GateFailure::MissingReading { .. }))
    );
    assert!(failures.contains(&GateFailure::StatementMismatch));
    let gate = Gate::new(vec![corpus(&good)]).unwrap();
    let expensive = wasm(
        "(local $n i32) i32.const 20 local.set $n (loop $again local.get $n i32.const 1 i32.sub local.tee $n br_if $again) i32.const 0",
    );
    let evidence = gate.rehearse(&expensive, &p).unwrap();
    assert!(
        evidence.scorecard().episodes[0]
            .failures
            .iter()
            .any(|f| matches!(f, GateFailure::ComputeRegression { .. })),
        "{:?}",
        evidence.scorecard()
    );
}
#[test]
fn real_guest_changed_action_is_an_expected_result_mismatch() {
    let good = wasm("i32.const 0");
    let action = json!({"id":"5".repeat(32),"coglet":format!("coglet:{}", "1".repeat(64)),
        "capability":"motor.move","args":{"x":9},"deadline":100,"correlation_id":"5".repeat(32)});
    let raw = cbor(&action).unwrap();
    let data: String = raw.iter().map(|b| format!("\\{b:02x}")).collect();
    let changed = wat::parse_str(format!(
        r#"(module
        (import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
        (memory (export "memory") 1 2)
        (data (i32.const 0) "{data}")
        (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
        (func (export "handle") (param i32 i32) (param $step i64) (param i64 i64) (result i32)
          local.get $step i64.eqz if i32.const 0 i32.const {} call $emit drop end i32.const 0))"#,
        raw.len()
    ))
    .unwrap();
    let gate = Gate::new(vec![corpus(&good)]).unwrap();
    let p = prediction();
    let evidence = gate.rehearse(&changed, &p).unwrap();
    assert!(
        evidence.scorecard().episodes[0]
            .failures
            .contains(&GateFailure::ExpectedResultMismatch { step: 0 })
    );
    assert!(matches!(
        gate.admit_candidate(Candidate {
            wasm: &changed,
            prediction: Some(&p),
            rehearsal: Some(&evidence)
        }),
        GateVerdict::Rejected(_)
    ));
}
#[test]
fn empty_corrupt_and_invalid_module_corpora_never_approve() {
    let good = wasm("i32.const 0");
    let mut episode = corpus(&good);
    episode.archive["final_hash"] = json!("0".repeat(64));
    let p = prediction();
    for corpus in [vec![], vec![episode]] {
        let gate = Gate::new(corpus).unwrap();
        let evidence = gate.rehearse(&good, &p).unwrap();
        assert!(!evidence.scorecard().passed());
    }
    let gate = Gate::new(vec![self::corpus(&good)]).unwrap();
    let evidence = gate.rehearse(b"invalid wasm", &p).unwrap();
    assert!(!evidence.scorecard().passed());
}
