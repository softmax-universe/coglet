use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};

fn executable() -> &'static PathBuf {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        // Ask Cargo for the artifact path; build-dir layouts differ by version.
        let build = Command::new(env!("CARGO"))
            .args([
                "build",
                "--locked",
                "-p",
                "coglet-surface-rust",
                "--example",
                "last_seen_replay",
                "--message-format=json",
            ])
            .current_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        String::from_utf8(build.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|message| {
                message["reason"] == "compiler-artifact"
                    && message["target"]["name"] == "last_seen_replay"
                    && message["executable"].is_string()
            })
            .map(|message| PathBuf::from(message["executable"].as_str().unwrap()))
            .expect("Cargo must publish the example executable")
    })
}

fn run(bytes: &[u8]) -> Output {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let exe = executable();
    let path = exe.parent().unwrap().join(format!(
        "last-seen-input-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, bytes).unwrap();
    let output = Command::new(exe).arg(&path).output().unwrap();
    std::fs::remove_file(path).unwrap();
    output
}

fn replay(records: &[Value]) -> Value {
    let input = records
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let output = run(input.as_bytes());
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
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(output.stderr.starts_with(b"last-seen replay: "));
    assert!(output.stderr.len() < 100);
    assert!(!String::from_utf8_lossy(&output.stderr).contains("PRIVATE"));
}

fn obs(reader: &str, thing: &str, state: Option<&str>, sequence: u64) -> Value {
    json!({"reader":reader,"thing":thing,"state":state,"sequence":sequence})
}

#[test]
fn cli_change_and_disappearance_once() {
    let result = replay(&[
        obs("alice", "chest", Some("full"), 0),
        obs("alice", "chest", Some("empty"), 1),
        obs("alice", "chest", Some("empty"), 2),
        obs("alice", "other", Some("untouched"), 3),
        obs("alice", "chest", None, 4),
        obs("alice", "chest", None, 5),
    ]);
    assert_eq!(
        result,
        json!({"diffs":[
        {"reader":"alice","thing":"chest","sequence":1,"was":"full","now":"empty"},
        {"reader":"alice","thing":"chest","sequence":4,"was":"empty","now":null}
    ],"snapshot":[{"reader":"alice","thing":"other","state":"untouched","sequence":3}]})
    );
    let fixture = include_bytes!("fixtures/last_seen_replay.jsonl");
    assert_eq!(run(fixture).stdout, run(fixture).stdout);
    assert!(run(fixture).status.success());
}

#[test]
fn cli_readers_remain_isolated() {
    let result = replay(&[
        obs("bob", "chest", Some("full"), 10),
        obs("alice", "z", Some(""), 11),
        obs("alice", "chest", Some("empty"), 12),
        obs("bob", "chest", None, 13),
    ]);
    assert_eq!(
        result["diffs"],
        json!([{"reader":"bob","thing":"chest","sequence":13,"was":"full","now":null}])
    );
    assert_eq!(
        result["snapshot"],
        json!([
            {"reader":"alice","thing":"chest","state":"empty","sequence":12},
            {"reader":"alice","thing":"z","state":"","sequence":11}
        ])
    );
}

#[test]
fn cli_reappearance_establishes_baseline() {
    let result = replay(&[
        obs("a", "x", None, 0),
        obs("a", "x", Some("old"), 1),
        obs("a", "x", None, 2),
        obs("a", "x", Some("new"), 3),
        obs("a", "x", Some("new"), 4),
        obs("a", "x", Some("last"), 5),
    ]);
    assert_eq!(
        result["diffs"],
        json!([
            {"reader":"a","thing":"x","sequence":2,"was":"old","now":null},
            {"reader":"a","thing":"x","sequence":5,"was":"new","now":"last"}
        ])
    );
    assert_eq!(result["snapshot"][0]["sequence"], 5);
    assert_eq!(replay(&[]), json!({"diffs":[],"snapshot":[]}));
}

#[test]
fn cli_sequence_and_utf8_bounds() {
    replay(&[obs(
        &"é".repeat(64),
        &"界".repeat(42),
        Some(&"é".repeat(1024)),
        u64::MAX,
    )]);
    for record in [
        obs(&"é".repeat(65), "x", Some("PRIVATE"), 0),
        obs("a", &"界".repeat(43), Some("PRIVATE"), 0),
        obs("a", "x", Some(&"é".repeat(1025)), 0),
        obs("", "x", Some("PRIVATE"), 0),
        obs("a\n", "x", Some("PRIVATE"), 0),
    ] {
        refused(record.to_string().as_bytes());
    }
    for seq in [0, 1] {
        let input = format!(
            "{}\n{}",
            obs("a", "x", Some("PRIVATE"), 1),
            obs("b", "y", None, seq)
        );
        refused(input.as_bytes());
    }
    for sequence in ["-1", "1.0", "18446744073709551616", "\"1\""] {
        refused(
            format!(
                "{{\"reader\":\"a\",\"thing\":\"x\",\"state\":\"PRIVATE\",\"sequence\":{sequence}}}"
            )
            .as_bytes(),
        );
    }
    refused(b"\xffPRIVATE");
    let records: Vec<_> = (0..4096).map(|seq| obs("a", "x", None, seq)).collect();
    replay(&records);
    let mut lines = records
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    lines.push_str(&format!("\n{}", obs("a", "x", None, 4096)));
    refused(lines.as_bytes());
    refused(&vec![b' '; 4 * 1024 * 1024 + 1]);
    refused(&vec![b' '; 16 * 1024 + 1]);
    let mut at_limit = obs("a", "x", None, 0).to_string();
    at_limit.push_str(&" ".repeat(16 * 1024 - at_limit.len()));
    assert!(run(at_limit.as_bytes()).status.success());
}

#[test]
fn cli_malformed_tail_has_no_output() {
    let prefix = format!(
        "{}\n{}\n",
        obs("a", "x", Some("PRIVATE-old"), 0),
        obs("a", "x", Some("PRIVATE-new"), 1)
    );
    for tail in [
        "{PRIVATE",
        "",
        "[]",
        "null",
        "{}",
        "{\"reader\":\"a\",\"thing\":\"x\",\"sequence\":2}",
        "{\"reader\":\"a\",\"thing\":\"x\",\"state\":null,\"sequence\":2,\"extra\":1}",
        "{\"reader\":\"a\",\"reader\":\"b\",\"thing\":\"x\",\"state\":null,\"sequence\":2}",
        "{\"reader\":\"a\",\"thing\":\"x\",\"state\":{},\"sequence\":2}",
        "{\"reader\":\"a\",\"thing\":\"x\",\"state\":[[[[[[[[[]]]]]]]]],\"sequence\":2}",
        "{} {}",
    ] {
        // Empty tail here is an explicit blank record, not just the final newline.
        refused(format!("{prefix}{tail}\n").as_bytes());
    }
}
