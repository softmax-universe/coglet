//! Exercise the shipped example as a subprocess, not an imitation projector.
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::{Command, Output},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

fn binary() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let result = Command::new(env!("CARGO"))
            .args([
                "build",
                "--locked",
                "--example",
                "grounding_replay",
                "--manifest-path",
            ])
            .arg(manifest.join("Cargo.toml"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let metadata = Command::new(env!("CARGO"))
            .args([
                "metadata",
                "--no-deps",
                "--format-version",
                "1",
                "--manifest-path",
            ])
            .arg(manifest.join("Cargo.toml"))
            .output()
            .unwrap();
        assert!(metadata.status.success());
        let m: Value = serde_json::from_slice(&metadata.stdout).unwrap();
        PathBuf::from(m["target_directory"].as_str().unwrap())
            .join("debug/examples")
            .join(format!("grounding_replay{}", std::env::consts::EXE_SUFFIX))
    })
}
fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/grounding_replay.json")).unwrap()
}
fn run_raw(raw: &[u8]) -> Output {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "face-replay-{}-{}.json",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    // create_new protects any preexisting caller file, even in test scratch.
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    file.write_all(raw).unwrap();
    drop(file);
    let output = Command::new(binary()).arg(&path).output().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), raw, "input was overwritten");
    std::fs::remove_file(path).unwrap();
    output
}
fn run(v: &Value) -> Vec<Value> {
    let out = run_raw(&serde_json::to_vec(v).unwrap());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}
fn failed(raw: &[u8]) {
    let out = run_raw(raw);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert_eq!(out.stderr, b"grounding replay failed\n");
}
fn chat(row: &Value) -> Vec<&str> {
    row["proposed_actions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["capability"] == "face.chat")
        .map(|a| a["args"]["text"].as_str().unwrap())
        .collect()
}
#[test]
fn grounded_has_zero_clarification_turns() {
    let mut f = fixture();
    f["batches"].as_array_mut().unwrap().truncate(1);
    f["batches"][0]["events"][1]["payload"]["grounding"] =
        json!({"state":"grounded", "request":"11111111111111111111111111111111"});
    let rows = run(&f);
    assert_eq!(rows[0]["status"], "working");
    assert!(rows[0]["question"].is_null());
    assert_eq!(chat(&rows[0]), ["Working on: Deliver the package."]);
}
#[test]
fn repeated_question_is_emitted_once() {
    let rows = run(&fixture());
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["status"], "needs_help");
    assert_eq!(
        rows[0]["question"],
        "Which destination: \"North\", \"South\"?"
    );
    assert_eq!(chat(&rows[0]), ["Which destination: \"North\", \"South\"?"]);
    assert!(rows[1]["proposed_actions"].as_array().unwrap().is_empty());
    assert_eq!(rows[1]["status"], "needs_help");
}
#[test]
fn typed_answer_resumes_exact_pending_slot() {
    for (kind, candidates, value) in [
        ("text", json!(["North", "South"]), json!("South")),
        ("integer", json!([]), json!(42)),
        ("boolean", json!([]), json!(false)),
    ] {
        let mut f = fixture();
        for i in 0..2 {
            let g =
                &mut f["batches"][i]["events"][if i == 0 { 1 } else { 0 }]["payload"]["grounding"];
            g["state"] = json!(if candidates.as_array().unwrap().is_empty() {
                "missing"
            } else {
                "ambiguous"
            });
            g["slot"]["expected_type"] = json!(kind);
            g["slot"]["candidates"] = candidates.clone();
        }
        f["batches"][2]["events"][0]["payload"]["grounding"]["answer"]["value"] = value;
        let rows = run(&f);
        assert_eq!(rows[2]["status"], "working");
        assert!(rows[2]["question"].is_null());
        assert_eq!(chat(&rows[2]), ["Working on: Deliver the package."]);
    }
}
#[test]
fn unoffered_or_stale_answer_does_not_resume() {
    for variant in 0..5 {
        let mut f = fixture();
        let e = &mut f["batches"][2]["events"][0];
        match variant {
            0 => e["payload"]["grounding"]["answer"]["value"] = json!("East"),
            1 => e["payload"]["grounding"]["request"] = json!("22222222222222222222222222222222"),
            2 => e["payload"]["grounding"]["answer"]["slot_name"] = json!("other"),
            3 => e["payload"]["grounding"]["answer"]["value"] = json!(1),
            _ => e["seq"] = json!(1),
        }
        let rows = run(&f);
        assert_eq!(rows[2]["status"], "needs_help");
        assert_eq!(rows[2]["question"], rows[0]["question"]);
        assert!(rows[2]["proposed_actions"].as_array().unwrap().is_empty());
    }
}
#[test]
fn emit_refusal_rolls_back_wake() {
    let mut f = fixture();
    // Refuse after snapshot writes and one accepted emit. No reports, including
    // reports from earlier successful wakes, may escape a failed replay.
    f["batches"][2]["refuse_emit"] = json!(2);
    failed(&serde_json::to_vec(&f).unwrap());
}
#[test]
fn malformed_final_batch_emits_no_report() {
    let mut f = fixture();
    f["batches"][2]["events"][0]["seq"] = json!("private-invalid-payload");
    failed(&serde_json::to_vec(&f).unwrap());
    failed(b"{private malformed");
}
#[test]
fn repeated_replay_has_identical_digests() {
    let f = fixture();
    let a = run(&f);
    assert_eq!(a, run(&f));
    for r in a {
        assert!(r["state_digest"].as_str().unwrap().starts_with("fnv1a64:"));
    }
}
#[test]
fn finite_limits_and_payload_free_errors() {
    failed(&vec![b' '; 262_145]);
    let mut f = fixture();
    f["batches"] = json!(vec![f["batches"][0].clone(); 33]);
    failed(&serde_json::to_vec(&f).unwrap());
    let mut f = fixture();
    f["batches"][2]["step"] = json!(1);
    failed(&serde_json::to_vec(&f).unwrap());
    let mut f = fixture();
    f["batches"][2]["events"] = json!(vec![f["batches"][2]["events"][0].clone(); 33]);
    failed(&serde_json::to_vec(&f).unwrap());
    let mut f = fixture();
    f["batches"][2]["events"][0]["payload"]["private"] = json!("x".repeat(8192));
    failed(&serde_json::to_vec(&f).unwrap());
    let mut f = fixture();
    f["batches"][2]["logical_time"] = json!(u64::MAX);
    failed(&serde_json::to_vec(&f).unwrap());
}
#[test]
fn speech_is_a_proposal_not_playback() {
    let mut f = fixture();
    f["config"]["voice"] = json!("full_duplex");
    let rows = run(&f);
    assert!(
        rows[0]["proposed_actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["capability"] == "speech.speak_chunk")
    );
    assert_eq!(rows[0]["status"], "needs_help");
}
