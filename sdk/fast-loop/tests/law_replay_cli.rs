//! Black-box CLI checks. Only the executable reads the temporary recording.
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};

const FIXTURE: &str = include_str!("fixtures/law_replay.json");
static NEXT: AtomicUsize = AtomicUsize::new(0);
fn binary() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        // The test executable is target/<profile>/deps/test-hash, including when
        // callers choose a private CARGO_TARGET_DIR or run release tests.
        let exe = std::env::current_exe().unwrap();
        let profile = exe
            .ancestors()
            .find(|p| {
                matches!(
                    p.file_name().and_then(|n| n.to_str()),
                    Some("debug" | "release")
                )
            })
            .expect("Cargo profile directory")
            .to_owned();
        let target = profile.parent().unwrap();
        let mut cmd = Command::new(env!("CARGO"));
        cmd.current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "build",
                "--locked",
                "-p",
                "coglet-fast-loop",
                "--example",
                "law_replay",
                "--message-format=json",
                "--target-dir",
            ])
            .arg(target);
        if profile.file_name().unwrap() == "release" {
            cmd.arg("--release");
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|v| {
                v["reason"] == "compiler-artifact"
                    && v["target"]["name"] == "law_replay"
                    && v["executable"].is_string()
            })
            .and_then(|v| v["executable"].as_str().map(PathBuf::from))
            .expect("Cargo example artifact")
    })
}
fn run_bytes(bytes: &[u8]) -> Output {
    let dir = std::env::temp_dir().join(format!(
        "law-replay-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("recording.json");
    std::fs::write(&path, bytes).unwrap();
    let out = Command::new(binary()).arg(&path).output().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    out
}
fn run(v: &Value) -> Value {
    let out = run_bytes(&serde_json::to_vec(v).unwrap());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    serde_json::from_slice(&out.stdout).unwrap()
}
fn fixture() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}
fn observe(stop: bool, done: bool) -> Value {
    json!({"kind":"observe","observation":{"me":{"stop":stop,"done":done}}})
}
fn count(report: &Value, kind: &str) -> usize {
    report["host_records"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["kind"] == kind)
        .count()
}
fn rejected(v: &Value) {
    let out = run_bytes(&serde_json::to_vec(v).unwrap());
    assert!(!out.status.success());
    assert!(
        out.stdout.is_empty(),
        "partial report: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(!out.stderr.is_empty());
}
#[test]
fn pinned_law_runs_without_model_request() {
    let mut input = fixture();
    input["records"] = json!([observe(true, false)]);
    let out = run(&input);
    assert_eq!(count(&out, "proposed_action"), 1);
    assert_eq!(count(&out, "model_request"), 0);
    let action = out["host_records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "proposed_action")
        .unwrap();
    assert_eq!(action["value"]["capability"], "fixture.stop");
    assert_eq!(out["final_state"]["fast"]["stats"]["actions"], 1);
    assert_eq!(out["final_digest"].as_str().unwrap().len(), 64);
}
#[test]
fn recorded_unlaw_cannot_remove_pinned_law() {
    let mut input = fixture();
    input["records"] = json!([
        {"kind":"mutate","step":{"verb":"Unlaw","name":"stop"}},
        {"kind":"mutate","step":{"verb":"Law","law":input["trusted_rules"]["pinned_laws"][0]}},
        observe(true, false)
    ]);
    let out = run(&input);
    assert_eq!(out["mutations"][0]["accepted"], false);
    assert_eq!(out["mutations"][0]["refusal"], "unlaw: stop is pinned");
    assert_eq!(out["mutations"][1]["refusal"], "law: stop is pinned");
    assert_eq!(count(&out, "proposed_action"), 1);
}
#[test]
fn times_rearm_and_until_survive_replay() {
    let mut input = fixture();
    input["records"] = [
        true, true, false, true, false, false, true, false, false, true,
    ]
    .into_iter()
    .map(|on| observe(on, false))
    .collect();
    let first = run_bytes(&serde_json::to_vec(&input).unwrap());
    let second = run_bytes(&serde_json::to_vec(&input).unwrap());
    assert!(first.status.success());
    assert_eq!(first.stdout, second.stdout);
    let out: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(count(&out, "proposed_action"), 2);
    assert_eq!(
        out["final_state"]["rules"]["law_memory"]["stop"]["fired"],
        2
    );
    input["trusted_rules"]["pinned_laws"][0]["times"] = Value::Null;
    input["trusted_rules"]["pinned_laws"][0]["rearm"] = json!(0);
    input["records"] = json!([
        observe(true, false),
        observe(true, false),
        observe(true, true),
        observe(true, false)
    ]);
    let out = run(&input);
    assert_eq!(count(&out, "proposed_action"), 2);
    assert_eq!(
        out["final_state"]["rules"]["law_memory"]["stop"]["retired"],
        true
    );
}
#[test]
fn invalid_recording_emits_no_partial_report() {
    let mut input = fixture();
    input["records"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":"mutate","step":{"verb":"Bogus"}}));
    rejected(&input);
    let out = run_bytes(b"{broken");
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let out = run_bytes(&vec![b' '; 1_048_577]);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    // A valid earlier action must not escape if a later expression fails at runtime.
    let mut input = fixture();
    input["records"] = json!([observe(true,false),{"kind":"observe","observation":{}}]);
    rejected(&input);
}
#[test]
fn watches_record_requests_without_dispatch_or_synthetic_replies() {
    let mut input = fixture();
    input["trusted_rules"]["pinned_laws"] = json!([]);
    input["trusted_rules"]["pinned_watches"] = json!([
        {"name":"near","expr":{"op":"Read","pointer":"/me/stop"},"every":1,"epsilon":500}
    ]);
    input["records"] = json!([
        observe(false, false),
        observe(true, false),
        observe(true, false)
    ]);
    let out = run(&input);
    assert_eq!(count(&out, "model_request"), 1);
    assert_eq!(count(&out, "proposed_action"), 0);
    assert_eq!(out["final_state"]["fast"]["stats"]["plans_applied"], 0);
    assert!(out["final_state"]["fast"]["pending"].is_object());
}
#[test]
fn writable_changes_persist_and_missing_grants_are_reported() {
    let mut input = fixture();
    let mut law = input["trusted_rules"]["pinned_laws"][0].clone();
    law["name"] = json!("writable");
    input["trusted_rules"]["pinned_laws"] = json!([]);
    input["records"] = json!([
        {"kind":"mutate","step":{"verb":"Law","law":law}},observe(true,false),
        {"kind":"mutate","step":{"verb":"Unlaw","name":"writable"}},observe(true,false)
    ]);
    let out = run(&input);
    assert_eq!(count(&out, "proposed_action"), 1);
    assert_eq!(out["mutations"][0]["accepted"], true);
    assert_eq!(out["mutations"][1]["accepted"], true);
    assert_eq!(out["final_state"]["rules"]["laws"], json!({}));
    input["trusted_rules"]["writable_verbs"] = json!([]);
    let out = run(&input);
    assert_eq!(out["mutations"][0]["refusal"], "law: kit grant missing");
    assert_eq!(count(&out, "proposed_action"), 0);
}
#[test]
fn positional_objects_and_duplicate_keys_are_not_recordings() {
    let input = fixture();
    rejected(&json!([1, input["trusted_rules"], input["records"]]));
    let mut positional = input.clone();
    positional["trusted_rules"] = json!([[], [], []]);
    rejected(&positional);
    let l = &input["trusted_rules"]["pinned_laws"][0];
    let array_law = json!([
        l["name"],
        l["watch"],
        l["program"],
        l["times"],
        l["rearm"],
        l["until"]
    ]);
    let mut positional = input.clone();
    positional["trusted_rules"]["pinned_laws"][0] = array_law.clone();
    rejected(&positional);
    let mut positional = input;
    positional["records"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":"mutate","step":{"verb":"Law","law":array_law}}));
    rejected(&positional);
    for bytes in [
        FIXTURE.replacen('{', "{\"version\":255,", 1),
        FIXTURE.replace("\"stop\": true", "\"stop\": false,\"stop\":true"),
        FIXTURE.replace("\"done\": false", "\"done\":true,\"done\":false"),
    ] {
        let out = run_bytes(bytes.as_bytes());
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
}
#[test]
fn strict_schema_and_finite_limits_reject_before_reporting() {
    let mut input = fixture();
    input["unexpected"] = json!(true);
    rejected(&input);
    let mut input = fixture();
    input["records"] = json!(vec![observe(false, false); 257]);
    rejected(&input);
    let mut input = fixture();
    input["trusted_rules"]["pinned_laws"] =
        json!(vec![input["trusted_rules"]["pinned_laws"][0].clone(); 33]);
    rejected(&input);
    let mut input = fixture();
    input["trusted_rules"]["pinned_laws"][0]["program"] = json!([]);
    rejected(&input);
    let mut input = fixture();
    input["records"][0]["observation"]["float"] = json!(0.1);
    rejected(&input);
    let mut input = fixture();
    input["records"][0]["observation"]["large"] = json!("x".repeat(4097));
    rejected(&input);
    let mut input = fixture();
    input["trusted_rules"]["pinned_laws"][0]["watch"] =
        json!({"op":"Call","name":"missing","args":[]});
    rejected(&input);
    let out = Command::new(binary()).output().unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
}
// #378 audit: pinned-law, times/rearm and unlaw refusal are covered above; the
// tests below add the watch journal reason and digest-through-replay checks.
fn records(report: &Value, kind: &str) -> Vec<Value> {
    report["host_records"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["kind"] == kind)
        .map(|r| r["value"].clone())
        .collect()
}
#[test]
fn watch_edge_journals_reason_and_names_the_single_recorded_request() {
    let mut input = fixture();
    input["trusted_rules"]["pinned_laws"] = json!([]);
    input["trusted_rules"]["pinned_watches"] = json!([
        {"name":"near","expr":{"op":"Read","pointer":"/me/stop"},"every":1,"epsilon":500}
    ]);
    input["records"] = json!([
        observe(false, false),
        observe(true, false),
        observe(false, false),
        observe(true, false)
    ]);
    let out = run(&input);
    let requests = records(&out, "model_request");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["capability"], "llm.complete");
    let journal: Vec<_> = records(&out, "journal")
        .into_iter()
        .filter(|v| v["fields"]["reason"] == "watch:near")
        .collect();
    assert_eq!(journal.len(), 1);
    assert_eq!(journal[0]["fields"]["request_id"], requests[0]["id"]);
}
#[test]
fn law_firings_replay_to_a_stable_digest_that_tracks_the_recording() {
    let mut input = fixture();
    input["records"] = json!([
        observe(true, false),
        observe(false, false),
        observe(false, false),
        observe(true, false)
    ]);
    let first = run(&input);
    let second = run(&input);
    assert_eq!(count(&first, "proposed_action"), 2);
    assert!(
        records(&first, "journal")
            .iter()
            .any(|v| v["fields"]["reason"] == "law:stop")
    );
    assert_eq!(first["final_digest"], second["final_digest"]);
    assert_eq!(first["final_state"], second["final_state"]);
    // A different run (one fewer firing) must not collide.
    input["records"].as_array_mut().unwrap().pop();
    let shorter = run(&input);
    assert_eq!(count(&shorter, "proposed_action"), 1);
    assert_ne!(first["final_digest"], shorter["final_digest"]);
}
