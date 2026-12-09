use coglet_factory_host::patch_only::{
    BuildRequest, Failure, Outcome, PatchOnly, Profile, Refusal, Target, TicketResult,
};
use coglet_gate::{prediction::TryPrediction, rehearsal::Episode};
use coglet_runtime::{NativeEngine, Runtime, cbor, digest};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs};

const OWNER: &str = "optimizer-local";
const GOOD: &str =
    "local.get 2 i64.eqz if i32.const 0 i32.const #len# call $emit drop end i32.const 0";
fn source(body: &str) -> String {
    let action = cbor(
        &json!({"id":"4".repeat(32), "coglet":"coglet:".to_owned()+&"1".repeat(64),
        "capability":"motor.move", "args":{"x":1}, "deadline":100,
        "correlation_id":"4".repeat(32)}),
    )
    .unwrap();
    let body = body.replace("#len#", &action.len().to_string());
    let data: String = action.iter().map(|b| format!("\\{b:02x}")).collect();
    format!(
        r#"(module (import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
      (memory (export "memory") 1 2) (data (i32.const 0) "{data}")
      (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
      (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) {body}))"#
    )
}
// Record fresh native episodes from authorized schema fixture inputs. These are
// actual WAMR executions, not self-authored pass reports or mock gate booleans.
fn episode(code: &[u8]) -> (Episode, Value) {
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
    let mut engine =
        NativeEngine::new(code.to_vec(), &manifest["budgets"], 8_388_608, 65_536).unwrap();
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
        let actual = runtime.step(&inputs, &mut engine).unwrap();
        assert_eq!(actual["journal"]["status"], "committed");
        assert_eq!(
            actual["journal"]["actions"].as_array().unwrap().len(),
            usize::from(step == 0)
        );
    }
    (
        Episode {
            archive: runtime.export_trace(&archive["trace_id"]).unwrap(),
            readings: vec![],
            expected: vec![],
        },
        manifest,
    )
}
fn prediction() -> TryPrediction {
    serde_json::from_value(json!({"policy_version":"fsf-engineering", "within_steps":1,
        "max_surprise_rate":0, "expect":[{"id":"sensor-input-retained", "start":"TryStart",
        "when":[], "expect":[{"reading":{"field":"tick", "pointer":"/events/0/kind"},
        "op":"Equals", "value":"sensor.tick"}], "within_steps":1, "unless_changed":[]}]}))
    .unwrap()
}
struct Fixture {
    root: tempfile::TempDir,
    service: PatchOnly,
    submit: Value,
    wasm: Vec<u8>,
}
fn fixture(body: &str) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let (corpus, manifest) = episode(&wat::parse_str(source(GOOD)).unwrap());
    let source = source(body);
    let wasm = wat::parse_str(&source).unwrap();
    let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
    fs::write(root.path().join("guest.wat"), &source).unwrap();
    fs::write(root.path().join("manifest.json"), &manifest_bytes).unwrap();
    let files: BTreeMap<String, String> = [
        ("guest.wat".into(), hex::encode(&source)),
        ("manifest.json".into(), hex::encode(&manifest_bytes)),
    ]
    .into();
    let target = manifest["id"].as_str().unwrap().to_owned();
    let base = "b".repeat(64);
    let service = PatchOnly::new(
        OWNER.into(),
        base.clone(),
        Target {
            source_root: root.path().to_owned(),
            coglet: target.clone(),
            device: "d".repeat(64),
        },
        Profile::integer_wat(
            "reviewed",
            digest(source.as_bytes()),
            digest(&manifest_bytes),
            digest(&wasm),
        ),
        BuildRequest {
            source_tree: coglet_proto::manage_patch::code_tree_hash(&files).unwrap(),
            profile_id: "reviewed".into(),
        },
        vec![corpus],
        prediction(),
    )
    .unwrap();
    Fixture {
        root,
        service,
        wasm,
        submit: json!({"ticket":"1".repeat(32),
        "purpose":"engineering", "target":target, "base":base,
        "goal":"Repair a reusable installed skill; return a tested patch only"}),
    }
}
fn request(v: &Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}
fn submit<'a>(s: &'a mut PatchOnly, v: &Value) -> &'a TicketResult {
    s.handle(OWNER, "ticket.submit", &request(v)).unwrap()
}

#[test]
fn engineering_ticket_returns_native_tested_candidate_without_live_or_self_apply_authority() {
    let mut f = fixture(GOOD);
    let original_source = fs::read(f.root.path().join("guest.wat")).unwrap();
    let result = submit(&mut f.service, &f.submit);
    assert_eq!(result.kind, "ticket.result");
    assert_eq!(result.ticket, f.submit["ticket"]);
    assert_eq!(result.target, f.submit["target"]);
    assert_eq!(result.base, f.submit["base"]);
    let Outcome::Ok(candidate) = &result.outcome else {
        panic!("native build/gate rejected good source")
    };
    assert_eq!(candidate.compiled().wasm(), f.wasm);
    assert_eq!(candidate.evidence.candidate_hash(), digest(&f.wasm));
    assert_eq!(candidate.provenance()["rewritten_sha256"], digest(&f.wasm));
    assert_eq!(candidate.revision.len(), 64);
    assert_eq!(candidate.signing_invocations(), 0);
    let corpus = candidate.evidence.corpus_hash().to_owned();
    assert_eq!(
        fs::read(f.root.path().join("guest.wat")).unwrap(),
        original_source
    );
    // Exact retry/result read does not compile again, even when source disappears.
    fs::remove_file(f.root.path().join("guest.wat")).unwrap();
    for (method, payload) in [
        ("ticket.submit", f.submit.clone()),
        ("ticket.result", json!({"ticket":f.submit["ticket"]})),
    ] {
        let result = f.service.handle(OWNER, method, &request(&payload)).unwrap();
        let Outcome::Ok(c) = &result.outcome else {
            panic!("lost original result")
        };
        assert_eq!(c.evidence.corpus_hash(), corpus);
        assert_eq!(c.signing_invocations(), 0);
    }
}

#[test]
fn traps_and_changed_source_never_publish_tested_candidates_or_retry_to_green() {
    let mut f = fixture("unreachable");
    let result = submit(&mut f.service, &f.submit);
    assert!(matches!(result.outcome, Outcome::Err(Failure::Rehearsal)));
    fs::write(f.root.path().join("guest.wat"), source(GOOD)).unwrap();
    let result = submit(&mut f.service, &f.submit);
    assert!(matches!(result.outcome, Outcome::Err(Failure::Rehearsal)));
    f.submit["ticket"] = json!("2".repeat(32));
    let result = submit(&mut f.service, &f.submit);
    assert!(matches!(result.outcome, Outcome::Err(Failure::Build)));
}

#[test]
fn engineering_entry_refuses_world_tools_self_apply_untrusted_sources_and_conflicting_retries() {
    let mut f = fixture(GOOD);
    assert!(matches!(
        f.service
            .handle("world-worker", "ticket.submit", &request(&f.submit)),
        Err(Refusal::Unauthorized)
    ));
    for method in "factory.ticket mc.place manage.patch manage.write ticket.done".split_whitespace()
    {
        assert!(matches!(
            f.service.handle(OWNER, method, &request(&f.submit)),
            Err(Refusal::Invalid)
        ));
    }
    for (key, value) in [
        ("purpose", json!("world_job")),
        ("target", json!("coglet:".to_owned() + &"a".repeat(64))),
        ("base", json!("a".repeat(64))),
        ("ticket", json!("ABC")),
        ("tools", json!(["mc.place"])),
        ("apply", json!(true)),
        ("source_root", json!("/live")),
        ("passed", json!(true)),
    ] {
        let mut altered = f.submit.clone();
        altered[key] = value;
        assert!(
            matches!(
                f.service.handle(OWNER, "ticket.submit", &request(&altered)),
                Err(Refusal::Invalid)
            ),
            "{key}"
        );
    }
    submit(&mut f.service, &f.submit);
    f.submit["goal"] = json!("Different engineering goal");
    assert!(matches!(
        f.service
            .handle(OWNER, "ticket.submit", &request(&f.submit)),
        Err(Refusal::Conflict)
    ));
    assert!(matches!(
        f.service.handle(
            "world-worker",
            "ticket.result",
            &request(&json!({"ticket":f.submit["ticket"]}))
        ),
        Err(Refusal::Unauthorized)
    ));
}
