//! Both pure byte-boundary tests and actual process stdout/stderr acceptance.
#[allow(dead_code)]
#[path = "../examples/belief_apply.rs"]
mod cli;

use coglet_memory::belief::{Ledger, Resolution};
use serde_json::{Value, json};
use std::io::{self, Read};
use std::process::Command;
use std::sync::OnceLock;

const FIXTURE: &[u8] = include_bytes!("fixtures/belief_apply.json");

fn request() -> Value {
    serde_json::from_slice(FIXTURE).unwrap()
}

fn run(request: &Value) -> Value {
    serde_json::from_slice(&cli::apply(&serde_json::to_vec(request).unwrap()).unwrap()).unwrap()
}

fn error(request: &Value) -> Value {
    serde_json::to_value(cli::apply(&serde_json::to_vec(request).unwrap()).unwrap_err()).unwrap()
}

fn reload(report: &Value) -> Ledger {
    Ledger::reload(report["successor_snapshot"].as_str().unwrap().as_bytes()).unwrap()
}

fn binary() -> &'static std::path::PathBuf {
    static BINARY: OnceLock<std::path::PathBuf> = OnceLock::new();
    BINARY.get_or_init(|| {
        let output = Command::new(env!("CARGO"))
            .args([
                "build",
                "--locked",
                "-p",
                "coglet-memory",
                "--example",
                "belief_apply",
                "--message-format=json",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| {
                let message: Value = serde_json::from_str(line).ok()?;
                (message["reason"] == "compiler-artifact"
                    && message["target"]["name"] == "belief_apply")
                    .then(|| message["executable"].as_str().map(std::path::PathBuf::from))
                    .flatten()
            })
            .next()
            .expect("Cargo must report the example executable")
    })
}

#[test]
fn failed_cash_out_emits_no_successor_snapshot() {
    let mut req = request();
    // A valid first batch precedes a rejected second batch. Old is now retired,
    // so make the second batch's new observation itself verified.
    let mut batch = req["batches"][0].clone();
    batch["observations"][0]["id"] = json!("third");
    batch["observations"][0]["verified"] = json!({"check":"new-check", "expected":"ok"});
    batch["edges"] = json!([]);
    batch["cash_out"] = json!([{"claim":"third", "check":"new-check", "result":"bad"}]);
    req["batches"].as_array_mut().unwrap().push(batch);
    let err = error(&req);
    assert_eq!(err["stage"], "append");
    assert_eq!(err["batch_index"], 1);
    assert_eq!(
        err["error"],
        json!({"kind":"cash_out_failed", "claim":"third"})
    );
    assert!(err.get("successor_snapshot").is_none());
    // Exercise the real process without creating another input file: on Linux,
    // /dev/stdin is a caller-owned read-only stream.
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::process::Stdio;
        let mut child = Command::new(binary())
            .arg("/dev/stdin")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&req).unwrap())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stderr).unwrap(),
            err
        );
    }
}

#[test]
fn explicit_supersession_preserves_both_sources() {
    let report = run(&request());
    assert_eq!(
        report["cash_out_basis"],
        "caller_recorded_not_sensor_verification"
    );
    let ledger = reload(&report);
    assert_eq!(ledger.observations().len(), 2);
    assert_eq!(ledger.observations()[0].source, "local-log:old");
    assert_eq!(ledger.observations()[1].source, "local-log:new");
    assert!(
        matches!(ledger.resolve(Some("device:42"), "room", 10), Resolution::Belief(v) if v[0].id == "old")
    );
    assert!(
        matches!(ledger.resolve(Some("device:42"), "room", 20), Resolution::Belief(v) if v[0].id == "new")
    );
    assert_eq!(
        report["density"],
        json!({"at":20, "conflicting":0, "active":1})
    );
    assert_eq!(
        report["resolutions"][2]["resolution"],
        json!({"kind":"abstain", "reason":{"kind":"identity_required"}})
    );
}

#[test]
fn unresolved_conflict_returns_typed_abstention() {
    let mut req = request();
    req["batches"][0]["edges"] = json!([]);
    req["batches"][0]["cash_out"] = json!([{"claim":"old", "check":"consistency", "result":"ok"}]);
    let report = run(&req);
    let result = &report["resolutions"][1]["resolution"];
    assert_eq!(
        result,
        &json!({"kind":"abstain", "reason":{"kind":"conflict", "observation_ids":["new","old"]}})
    );
    assert_eq!(
        report["density"],
        json!({"at":20, "conflicting":2, "active":2})
    );
    assert_eq!(reload(&report).observations().len(), 2);
}

#[test]
fn successor_reload_is_canonical_and_inputs_unchanged() {
    let before = FIXTURE.to_vec();
    let output = cli::apply(FIXTURE).unwrap();
    assert_eq!(cli::apply(FIXTURE).unwrap(), output);
    assert_eq!(FIXTURE, before);
    let report: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(
        reload(&report).snapshot().unwrap(),
        report["successor_snapshot"].as_str().unwrap().as_bytes()
    );
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/belief_apply.json");
    let input_before = std::fs::read(&path).unwrap();
    let result = Command::new(binary()).arg(&path).output().unwrap();
    assert!(result.status.success());
    assert!(result.stderr.is_empty());
    assert_eq!(result.stdout, output);
    assert_eq!(std::fs::read(path).unwrap(), input_before);
}

#[test]
fn malformed_trailing_and_unknown_fields_never_emit_report() {
    let mut bytes = FIXTURE.to_vec();
    bytes.extend_from_slice(b" garbage");
    assert!(cli::apply(&bytes).is_err());
    let mut req = request();
    req["unexpected"] = json!(true);
    assert_eq!(error(&req)["error"]["kind"], "malformed_input");
    req = request();
    req["batches"][0]["unexpected"] = json!(true);
    assert_eq!(error(&req)["error"]["kind"], "malformed_input");
    req = request();
    req["batches"]
        .as_array_mut()
        .unwrap()
        .push(json!({"observations":[],"edges":[],"cash_out":[]}));
    assert_eq!(error(&req)["batch_index"], 1);
}

#[test]
fn missing_cash_out_and_invalid_snapshot_are_typed_failures() {
    let mut req = request();
    req["batches"][0]["edges"] = json!([]);
    assert_eq!(
        error(&req)["error"],
        json!({"kind":"cash_out_required", "claim":"old"})
    );
    req["snapshot"] = json!("{\"version\":2,\"batches\":[]}");
    assert_eq!(error(&req)["stage"], "snapshot");
    assert_eq!(error(&req)["error"]["kind"], "snapshot");
}

#[test]
fn byte_count_and_query_limits_are_finite() {
    let oversized = vec![b' '; cli::MAX_INPUT_BYTES + 1];
    assert!(cli::apply(&oversized).is_err());
    let mut req = request();
    req["batches"] = json!(vec![req["batches"][0].clone(); cli::MAX_BATCHES + 1]);
    assert_eq!(error(&req)["error"]["kind"], "request_limit");
    req = request();
    req["queries"] = json!(vec![req["queries"][0].clone(); cli::MAX_QUERIES + 1]);
    assert_eq!(error(&req)["error"]["kind"], "request_limit");
    req = request();
    req["queries"][0]["predicate"] = json!("x".repeat(129));
    assert_eq!(error(&req)["error"]["kind"], "invalid_query");
    // Exactly the byte limit is accepted when the extra bytes are whitespace.
    let mut exact = FIXTURE.to_vec();
    exact.resize(cli::MAX_INPUT_BYTES, b' ');
    assert!(cli::apply(&exact).is_ok());
}

#[test]
fn bounded_reader_stops_after_limit_plus_one_and_propagates_read_failure() {
    struct Endless(usize);
    impl Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0 += buf.len();
            assert!(self.0 <= cli::MAX_INPUT_BYTES + 1);
            buf.fill(b' ');
            Ok(buf.len())
        }
    }
    assert!(cli::read_and_apply(Endless(0)).is_err());
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("test read failure"))
        }
    }
    let err = serde_json::to_value(cli::read_and_apply(Broken).unwrap_err()).unwrap();
    assert_eq!(err["error"]["kind"], "read");
}

#[test]
fn empty_transaction_list_returns_normalized_snapshot_and_no_evidence() {
    let mut req = request();
    req["snapshot"] = json!(" { \"batches\": [], \"version\": 1 } ");
    req["batches"] = json!([]);
    let report = run(&req);
    assert_eq!(
        report["successor_snapshot"],
        "{\"version\":1,\"batches\":[]}"
    );
    assert_eq!(
        report["density"],
        json!({"at":20,"conflicting":0,"active":0})
    );
    assert_eq!(
        report["resolutions"][0]["resolution"]["reason"]["kind"],
        "no_evidence"
    );
}
