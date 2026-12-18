//! Black-box tests of the compiled example's stdin/stdout contract.
use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;

fn binary() -> &'static PathBuf {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY.get_or_init(|| {
        let built = Command::new(env!("CARGO"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "build",
                "--locked",
                "-p",
                "coglet-guest-rust",
                "--example",
                "tool_overhead_report",
                "--message-format=json",
            ])
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        String::from_utf8(built.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find_map(|v| {
                (v["reason"] == "compiler-artifact"
                    && v["target"]["name"] == "tool_overhead_report")
                    .then(|| v["executable"].as_str().map(PathBuf::from))
                    .flatten()
            })
            .expect("compiled example executable")
    })
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/tool_overhead_recording.json")).unwrap()
}

fn run_bytes(input: &[u8], args: &[&str]) -> Output {
    let mut child = Command::new(binary())
        .arg("-")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Oversize input may be refused before the writer finishes.
    let _ = child.stdin.take().unwrap().write_all(input);
    child.wait_with_output().unwrap()
}

fn run(input: &Value, args: &[&str]) -> Output {
    run_bytes(&serde_json::to_vec(input).unwrap(), args)
}

fn report(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn refused(output: Output, reason: &str) {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "refusal emitted partial report");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(reason),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn unused_exposures_are_counted_per_request_not_per_tool() {
    let output = run(&fixture(), &[]);
    let r = report(&output);
    assert_eq!(
        r["totals"],
        json!({
            "exposures": 4, "invocations": 2, "requests_with_invocation": 1,
            "unused_exposures": 3, "supplied_schema_tokens": 32,
            "unused_supplied_schema_tokens": 20,
        })
    );
    assert_eq!(r["tools"][0]["tool_id"], "search:v1");
    assert_eq!(r["tools"][0]["counts"]["unused_exposures"], 1);
    assert_eq!(r["tools"][1]["counts"]["unused_exposures"], 2);
    assert_eq!(
        r["completeness"],
        json!({"catalog_complete": true, "invocations_complete": true})
    );
    assert_eq!(output.stdout, run(&fixture(), &[]).stdout);
    let mut reordered = fixture();
    reordered["requests"][0]["tools"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert_eq!(output.stdout, run(&reordered, &[]).stdout);
    let from_file = Command::new(binary())
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/tool_overhead_recording.json"
        ))
        .output()
        .unwrap();
    assert_eq!(report(&from_file), r);
    assert_eq!(from_file.stdout, output.stdout);
}

#[test]
fn incomplete_history_returns_error_and_no_report() {
    for field in ["catalog_complete", "invocations_complete"] {
        let mut input = fixture();
        input["requests"][0][field] = json!(false);
        refused(
            run(&input, &["--window", "20", "30"]),
            "IncompleteObservation",
        );
        input["requests"][0].as_object_mut().unwrap().remove(field);
        refused(run(&input, &[]), "invalid recording JSON or fields");
    }
}

#[test]
fn window_selection_preserves_unknown_savings_and_basis() {
    let r = report(&run(&fixture(), &["--window", "20", "30"]));
    assert_eq!(r["validated_requests"], 2);
    assert_eq!(r["selected_requests"], 1);
    assert_eq!(r["scope_id"], "recorded-session:1");
    assert_eq!(r["token_count_basis"], "caller-tokenizer:v1");
    assert_eq!(
        r["window"],
        json!({"start_inclusive": 20, "end_exclusive": 30})
    );
    assert_eq!(r["accounting_basis"], "caller_supplied_schema_token_counts");
    assert!(
        r.as_object()
            .unwrap()
            .contains_key("measured_provider_savings")
    );
    assert_eq!(r["measured_provider_savings"], Value::Null);
    assert_eq!(r["totals"]["unused_supplied_schema_tokens"], 4);
    let empty = report(&run(&fixture(), &["--window", "30", "40"]));
    assert_eq!(empty["selected_requests"], 0);
    assert_eq!(empty["measured_provider_savings"], Value::Null);
    assert_eq!(empty["tools"], json!([]));
    refused(run(&fixture(), &["--window", "30", "30"]), "InvalidWindow");
}

#[test]
fn duplicate_invocation_outside_window_still_refuses() {
    let mut input = fixture();
    input["requests"][0]["invocations"] = json!([
        {"invocation_id": "call:1", "tool_id": "search:v1"}
    ]);
    refused(
        run(&input, &["--window", "20", "30"]),
        "DuplicateInvocation",
    );
}

#[test]
fn strict_bounded_ingestion_refuses_without_echoing_input() {
    refused(
        run_bytes(b"{secret-input", &[]),
        "invalid recording JSON or fields",
    );
    let output = run_bytes(b"{secret-input", &[]);
    assert!(!String::from_utf8_lossy(&output.stderr).contains("secret-input"));
    let mut input = fixture();
    input["extra"] = json!(true);
    refused(run(&input, &[]), "invalid recording JSON or fields");
    let mut input = fixture();
    input["requests"][0]["tools"] = json!(vec![json!({"tool_id": "x", "schema_tokens": 1}); 129]);
    refused(run(&input, &[]), "LimitExceeded");
    refused(
        run_bytes(&vec![b' '; 8 * 1024 * 1024 + 1], &[]),
        "8 MiB limit",
    );
    let output = Command::new(binary()).output().unwrap();
    refused(output, "usage:");
}
