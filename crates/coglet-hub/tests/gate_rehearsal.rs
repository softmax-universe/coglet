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
    corpus_with_files(code, json!({}))
}
fn corpus_with_files(code: &[u8], files: Value) -> Episode {
    corpus_with_pool(code, files, 8_388_608, None)
}
fn corpus_with_pool(code: &[u8], files: Value, pool: u32, pages: Option<u64>) -> Episode {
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
    let mut manifest: Value = coglet_types::decode("manifest", &raw)
        .unwrap()
        .deserialized()
        .unwrap();
    if code.len() > 100_000 {
        manifest["budgets"]["memory_pages"] = json!(256);
        manifest["budgets"]["compute"] = json!(100_000_000);
    }
    if let Some(pages) = pages {
        manifest["budgets"]["memory_pages"] = json!(pages);
    }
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
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .extend(files.as_object().unwrap().clone());
    let mut runtime = Runtime::from_fixture(&setup).unwrap();
    let mut engine =
        NativeEngine::new(code.to_vec(), &setup["manifest"]["budgets"], pool, 65_536).unwrap();
    for step in 0..3 {
        let mut inputs = json!({});
        for k in [
            "trace_id", "coglet", "engine", "budgets", "grants", "events", "boundary",
        ] {
            inputs[k] = archive["records"][0][k].clone();
        }
        inputs["budgets"] = setup["manifest"]["budgets"].clone();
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
        world: None,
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
// A real WASI observation, with its result deliberately ignored: differential
// poisoning would miss this read, but the native read guard must not.
fn stat_guest(path: &str) -> Vec<u8> {
    wat::parse_str(format!(
        r#"(module
      (import "wasi_snapshot_preview1" "path_filestat_get"
        (func $stat (param i32 i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1 2)
      (data (i32.const 0) "{path}")
      (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
      (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
        i32.const 4 i32.const 0 i32.const 0 i32.const {} i32.const 1024
        call $stat drop i32.const 0))"#,
        path.len()
    ))
    .unwrap()
}

#[test]
fn undeclared_existing_and_absent_reads_trap_even_when_result_is_ignored() {
    use coglet_hub::gate::rehearsal::World;
    for path in ["sensor", "absent"] {
        let code = stat_guest(path);
        let mut episode = corpus_with_files(&code, json!({"/data/sensor":"6162"}));
        episode.world = Some(World::default());
        let evidence = Gate::new(vec![episode.clone()])
            .unwrap()
            .rehearse(&code, &prediction())
            .unwrap();
        assert!(
            evidence.scorecard().episodes[0]
                .failures
                .iter()
                .any(|f| matches!(f, GateFailure::UndeclaredRead { .. })),
            "{:?}",
            evidence.scorecard()
        );
        episode
            .world
            .as_mut()
            .unwrap()
            .declared_reads
            .push(format!("/data/{path}"));
        let evidence = Gate::new(vec![episode])
            .unwrap()
            .rehearse(&code, &prediction())
            .unwrap();
        assert!(evidence.scorecard().passed(), "{:?}", evidence.scorecard());
    }
}

#[test]
fn counterfactual_runs_native_behavior_and_scores_changed_world() {
    use coglet_hub::gate::rehearsal::{Counterfactual, World};
    use std::collections::BTreeMap;
    // File size influences the guest's return. The baseline commits at size 2;
    // the altered world aborts at size 1, despite the unchanged recorded inputs.
    let code = wat::parse_str(
        r#"(module
      (import "wasi_snapshot_preview1" "path_filestat_get"
        (func $stat (param i32 i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1 2)
      (data (i32.const 0) "sensor")
      (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
      (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
        i32.const 4 i32.const 0 i32.const 0 i32.const 6 i32.const 1024
        call $stat drop
        i32.const 1056 i64.load i64.const 2 i64.ne))"#,
    )
    .unwrap();
    let mut rule = prediction().expect.remove(0);
    rule.expect[0].reading.pointer = "/files/~1data~1sensor".into();
    rule.expect[0].value = Scalar::String("61".into());
    let mut episode = corpus_with_files(&code, json!({"/data/sensor":"6162"}));
    episode.world = Some(World {
        declared_reads: vec!["/data/sensor".into()],
        counterfactuals: vec![Counterfactual {
            id: "short-sensor".into(),
            overrides: BTreeMap::from([("/data/sensor".into(), "61".into())]),
            expect: vec![rule],
        }],
    });
    let evidence = Gate::new(vec![episode.clone()])
        .unwrap()
        .rehearse(&code, &prediction())
        .unwrap();
    assert!(
        evidence.scorecard().episodes[0]
            .failures
            .iter()
            .any(|f| matches!(f, GateFailure::GuestFailure { .. })),
        "{:?}",
        evidence.scorecard()
    );
    // A read-only guest succeeds in both worlds. A wrong expectation still fails.
    let code = stat_guest("sensor");
    episode.archive = corpus_with_files(&code, json!({"/data/sensor":"6162"})).archive;
    let gate = Gate::new(vec![episode.clone()]).unwrap();
    assert!(
        gate.rehearse(&code, &prediction())
            .unwrap()
            .scorecard()
            .passed()
    );
    episode.world.as_mut().unwrap().counterfactuals[0].expect[0].expect[0].value =
        Scalar::String("wrong".into());
    let evidence = Gate::new(vec![episode])
        .unwrap()
        .rehearse(&code, &prediction())
        .unwrap();
    assert!(evidence.scorecard().episodes[0].failures.contains(
        &GateFailure::CounterfactualMismatch {
            id: "short-sensor".into()
        }
    ));
}
// Reproduce product-sized module admission: the engine caps module bytes at
// one quarter of its allocator pool, independently of guest linear memory.
#[test]
fn product_sized_replay_preserves_manifest_bounds() {
    let mut code = wat::parse_str(
        r#"(module
        (memory (export "memory") 256 256)
        (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
        (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))"#,
    )
    .unwrap();
    // A valid custom section models retained product metadata without changing
    // execution, and deterministically crosses the old 2 MiB admission limit.
    code.extend_from_slice(&[0, 0x81, 0x80, 0x80, 0x01, 0]);
    code.resize(code.len() + 2 * 1024 * 1024, 0);
    let budgets = json!({"compute":100_000_000,"memory_pages":256,"host_bytes":1_000_000,"wall_time_us":5_000_000,"max_events":16,"compute_mode":"wamr-2.4.3-fast-cumulative-v1"});
    assert_eq!(
        NativeEngine::new(code.clone(), &budgets, 8_388_608, 65_536)
            .err()
            .unwrap(),
        "MemoryExhausted"
    );
    let episode = corpus_with_pool(&code, json!({}), 32 * 1024 * 1024, Some(256));
    assert!(
        episode.archive["records"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["status"] == "committed")
    );
    let gate = Gate::new(vec![episode]).unwrap();
    let evidence = gate.rehearse(&code, &prediction()).unwrap();
    assert!(evidence.scorecard().passed(), "{:?}", evidence.scorecard());
    assert!(matches!(
        gate.admit_candidate(Candidate {
            wasm: &code,
            prediction: Some(&prediction()),
            rehearsal: Some(&evidence),
        }),
        GateVerdict::Approved(_)
    ));

    // More allocator headroom is not permission to exceed linear-memory limits.
    let small = wasm("i32.const 0");
    let episode = corpus_with_pool(&small, json!({}), 32 * 1024 * 1024, Some(2));
    let gate = Gate::new(vec![episode]).unwrap();
    let evidence = gate.rehearse(&code, &prediction()).unwrap();
    assert!(!evidence.scorecard().passed());
    assert!(matches!(
        gate.admit_candidate(Candidate {
            wasm: &code,
            prediction: Some(&prediction()),
            rehearsal: Some(&evidence),
        }),
        GateVerdict::Rejected(_)
    ));
}
#[test]
fn standalone_role_wasm_executes_its_own_entrypoint() {
    let Ok(dir) = std::env::var("COGLET_ROLE_GUESTS") else {
        // Ordinary gate tests use tiny WAT; work_execution.py requires all built guests.
        return;
    };
    for role in ["fast-loop-ask", "mission", "many-bodies", "body-worker"] {
        let code = std::fs::read(std::path::Path::new(&dir).join(format!("{role}.wasm"))).unwrap();
        let episode = corpus_with_files(&code, json!({}));
        assert!(
            episode.archive["records"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["status"] == "committed"),
            "{role}: {:?}",
            episode.archive["records"]
        );
        // Each config is intentionally malformed. Only the selected role may parse it.
        let config = match role {
            "fast-loop-ask" => "/code/fast-loop/work.json",
            "mission" => "/code/slow-loop.json",
            "many-bodies" => "/code/many-bodies.json",
            _ => "/code/body-worker.json",
        };
        let episode = corpus_with_files(&code, json!({config:"ff"}));
        assert!(
            episode.archive["records"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["status"] == "aborted"),
            "{role} did not parse its config: {:?}",
            episode.archive["records"]
        );
    }
}
