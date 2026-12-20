//! Exercise the public Cargo example as a child process, not replay helpers.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::OnceLock,
};

fn binary() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        // Reuse the caller's private target; otherwise keep this test's build
        // inside its own disposable directory, never a shared writable target.
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::temp_dir().join(format!("arc-replay-cli-{}", std::process::id()))
            });
        let target = if target.is_absolute() {
            target
        } else {
            std::env::current_dir().unwrap().join(target)
        };
        let status = Command::new(env!("CARGO"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "build",
                "--quiet",
                "--locked",
                "-p",
                "coglet-fast-loop",
                "--example",
                "arc_replay",
                "--target-dir",
            ])
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success(), "example must build");
        target.join("debug/examples/arc_replay")
    })
}
fn run(bytes: &[u8]) -> Output {
    let mut child = Command::new(binary())
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A bounded reader may close early on oversized input.
    let _ = child.stdin.take().unwrap().write_all(bytes);
    child.wait_with_output().unwrap()
}
fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/arc_replay.json")).unwrap()
}
fn success(value: &Value) -> Value {
    let output = run(&serde_json::to_vec(value).unwrap());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}
fn refused(bytes: &[u8]) {
    let output = run(bytes);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        output.stdout.is_empty(),
        "refusals must not publish partial replay"
    );
    assert!(!output.stderr.is_empty());
}
#[test]
fn recorded_arrival_replays_identical_effects_and_digest() {
    let value = fixture();
    let a = success(&value);
    assert_eq!(a, success(&value));
    assert_eq!(a["status"], "Completed");
    assert_eq!(
        a["effects"],
        json!([
            [{"Act":{"id":0,"verb":"move","args":{"to":"old"}}}],
            [{"Cancel":{"id":0}}], [],
            [{"Act":{"id":1,"verb":"move","args":{"to":"new"}}}], [], []
        ])
    );
    assert_eq!(a["digest"].as_str().unwrap().len(), 64);
    // Pin the full externally visible output, including final-state digest.
    assert_eq!(
        format!("{:x}", Sha256::digest(serde_json::to_vec(&a).unwrap())),
        "33f177803e4078b40fdd78d3b9da4130d4007992ed41ae49bd64bf64e2e6889c"
    );
    let mut changed = value;
    changed["inputs"][5]["world"] = json!({"arrived":false});
    assert_ne!(a["digest"], success(&changed)["digest"]);
    let file = Command::new(binary())
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/arc_replay.json"
        ))
        .output()
        .unwrap();
    assert!(file.status.success());
    assert_eq!(a, serde_json::from_slice::<Value>(&file.stdout).unwrap());
}
#[test]
fn stop_emits_cancel_without_executing_actions() {
    let mut value = fixture();
    value["kit"] = json!({"move":{"impact":100,"args":{"to":"String"}}});
    // If the verb were executed as a process, this would be an invalid command;
    // the only executable launched by this harness is the offline example.
    value["source"] = json!("move(\"not-an-executable\")");
    value["inputs"] = json!([
        {"world":{},"input":{"kind":"Tick"}},
        {"world":{},"input":{"kind":"Stop"}},
        {"world":{},"input":{"kind":"Arrive","source":"move(\"never\")"}},
        {"world":{},"input":{"kind":"Tick"}}
    ]);
    let result = success(&value);
    assert_eq!(result["status"], "Stopped");
    assert_eq!(
        result["effects"],
        json!([
            [{"Act":{"id":0,"verb":"move","args":{"to":"not-an-executable"}}}],
            [{"Cancel":{"id":0}}], [], []
        ])
    );
}
#[test]
fn unknown_verb_and_oversized_input_refuse_without_partial_output() {
    let mut value = fixture();
    value["source"] = json!("unknown()");
    refused(&serde_json::to_vec(&value).unwrap());
    // A bad arrival after a valid Tick must also leave stdout completely empty.
    value = fixture();
    value["inputs"][1]["input"]["source"] = json!("unknown()");
    refused(&serde_json::to_vec(&value).unwrap());
    refused(&vec![b' '; 1024 * 1024 + 1]);
    value = fixture();
    value["source"] = json!(" ".repeat(32769));
    refused(&serde_json::to_vec(&value).unwrap());
    value = fixture();
    value["inputs"] = json!(vec![json!({"world":{},"input":{"kind":"Tick"}}); 257]);
    refused(&serde_json::to_vec(&value).unwrap());
    value = fixture();
    value["fuel"] = json!(1);
    refused(&serde_json::to_vec(&value).unwrap());
    value = fixture();
    value["inputs"][5]["world"] = json!({"bad":1.5});
    refused(&serde_json::to_vec(&value).unwrap());
}
