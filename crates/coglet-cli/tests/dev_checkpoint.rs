use coglet_cli::dev_surface::Session;
use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

fn fixture() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "llm")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["guest_script"]["calls"][0]["argument"]["input"] =
        json!({"prompt":"PRIVATE checkpoint input"});
    setup["guest_script"]["writes"] = json!({"/data/dev-head":"010203"});
    setup
}
fn write_json(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}
fn redigest(value: &mut Value) {
    use sha2::{Digest, Sha256};
    value["sha256"] = json!(hex::encode(Sha256::digest(
        serde_json::to_vec(&(
            value["version"].clone(),
            value["fixture"].clone(),
            value["records"].clone()
        ))
        .unwrap()
    )));
}
fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
fn process(
    fixture: &Path,
    resume: Option<&Path>,
    out: Option<&Path>,
    grant: bool,
    calls: &[(&str, Value)],
) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_coglet"));
    cmd.arg("dev-mcp").arg("--fixture").arg(fixture);
    if grant {
        cmd.arg("--dev-grant");
    }
    if let Some(path) = resume {
        cmd.arg("--resume").arg(path);
    }
    if let Some(path) = out {
        cmd.arg("--checkpoint-out").arg(path);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for (i, (name, args)) in calls.iter().enumerate() {
        writeln!(input, "{}", json!({"jsonrpc":"2.0","id":i,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap();
    }
    drop(input); // Real EOF, not an in-process session snapshot.
    child.wait_with_output().unwrap()
}
fn results(output: Output) -> Vec<Value> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains("PRIVATE"));
    text.lines()
        .map(|line| {
            let response: Value = serde_json::from_str(line).unwrap();
            assert_eq!(response["result"]["isError"], false, "{response}");
            serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap()
        })
        .collect()
}
fn initial(fixture: &Path, out: &Path, steps: usize) -> Vec<Value> {
    let mut calls = vec![("load", json!({}))];
    calls.extend((0..steps).map(|_| ("force_think", json!({}))));
    results(process(fixture, None, Some(out), true, &calls))
}
#[test]
fn checkpoint_survives_eof_and_resumes_in_new_process() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("fixture.json");
    let cp = dir.path().join("checkpoint.json");
    write_json(&f, &fixture());
    initial(&f, &cp, 2);
    let before = std::fs::read(&cp).unwrap();
    let out = results(process(
        &f,
        Some(&cp),
        None,
        true,
        &[("read_ai_log", json!({}))],
    ));
    assert_eq!(out[0]["rows"].as_array().unwrap().len(), 2);
    assert_eq!(std::fs::read(&cp).unwrap(), before);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&cp).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
#[test]
fn resumed_force_think_matches_uninterrupted_recording() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("fixture.json");
    let cp = dir.path().join("split.json");
    let full = dir.path().join("full.json");
    write_json(&f, &fixture());
    initial(&f, &cp, 2);
    let resumed = results(process(
        &f,
        Some(&cp),
        Some(&cp),
        true,
        &[("force_think", json!({})), ("read_ai_log", json!({}))],
    ));
    let uninterrupted = initial(&f, &full, 3);
    assert_eq!(resumed[0], uninterrupted[3]);
    assert_eq!(std::fs::read(&cp).unwrap(), std::fs::read(&full).unwrap());
    let log = results(process(
        &f,
        Some(&full),
        None,
        true,
        &[("read_ai_log", json!({}))],
    ));
    assert_eq!(resumed[1], log[0]);
}
#[test]
fn checkpoint_fixture_mismatch_is_refused_before_adoption() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("fixture.json");
    let cp = dir.path().join("checkpoint.json");
    write_json(&f, &fixture());
    initial(&f, &cp, 1);
    let before = std::fs::read(&cp).unwrap();
    let mut other = fixture();
    other["guest_script"]["calls"][0]["argument"]["input"] = json!({"prompt":"different"});
    write_json(&f, &other);
    let out = process(&f, Some(&cp), Some(&cp), true, &[]);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("fixture mismatch"));
    assert_eq!(std::fs::read(&cp).unwrap(), before);
}
#[test]
fn tampered_checkpoint_preserves_existing_session() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("fixture.json");
    let cp = dir.path().join("checkpoint.json");
    let bad = dir.path().join("bad.json");
    write_json(&f, &fixture());
    initial(&f, &cp, 2);
    let before = std::fs::read(&cp).unwrap();
    let mut edited = read_json(&cp);
    edited["records"][0]["output_hash"] = json!("00".repeat(32));
    redigest(&mut edited); // Replay must reject even with a recomputed public checksum.
    write_json(&bad, &edited);
    let mut session = Session::new(fixture(), true).unwrap();
    session.call("load", json!({})).unwrap();
    session.call("force_think", json!({})).unwrap();
    let head = session.trace().unwrap();
    session.checkpoint_out(&cp);
    assert!(session.resume_checkpoint(&bad).is_err());
    assert_eq!(session.trace().unwrap(), head);
    let out = process(&f, Some(&bad), Some(&cp), true, &[]);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert_eq!(std::fs::read(&cp).unwrap(), before);
}
#[test]
fn scrub_checkpoint_contains_no_discarded_future() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("fixture.json");
    let cp = dir.path().join("checkpoint.json");
    let prefix = dir.path().join("prefix.json");
    write_json(&f, &fixture());
    initial(&f, &prefix, 1);
    initial(&f, &cp, 4);
    let future = read_json(&cp)["records"][3].clone();
    results(process(
        &f,
        Some(&cp),
        Some(&cp),
        true,
        &[("scrub", json!({"steps":1}))],
    ));
    assert_eq!(std::fs::read(&cp).unwrap(), std::fs::read(&prefix).unwrap());
    assert!(
        !std::fs::read_to_string(&cp)
            .unwrap()
            .contains(future["record_hash"].as_str().unwrap())
    );
    let out = results(process(
        &f,
        Some(&cp),
        Some(&cp),
        true,
        &[("force_think", json!({})), ("read_ai_log", json!({}))],
    ));
    assert_eq!(out[0]["step"], 1);
    assert_eq!(out[1]["rows"].as_array().unwrap().len(), 2);
}
#[test]
fn resume_still_requires_explicit_supervisor_dev_grant() {
    let dir = tempfile::tempdir().unwrap();
    let cp = dir.path().join("checkpoint.json");
    let out = process(
        Path::new("/nonexistent-fixture"),
        Some(&cp),
        Some(&cp),
        false,
        &[],
    );
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(!cp.exists());
    assert!(String::from_utf8_lossy(&out.stderr).contains("dev grant required"));
}
#[test]
fn checkpoint_errors_preserve_disk_and_runtime_heads() {
    let dir = tempfile::tempdir().unwrap();
    let cp = dir.path().join("checkpoint.json");
    let mut session = Session::new(fixture(), true).unwrap();
    session.checkpoint_out(&cp);
    session.call("load", json!({})).unwrap();
    session.call("force_think", json!({})).unwrap();
    let before = std::fs::read(&cp).unwrap();
    let head = session.trace().unwrap();
    assert!(session.call("scrub", json!({"steps":2})).is_err());
    assert!(session.call("load", json!({"resume":"other"})).is_err());
    assert_eq!(std::fs::read(&cp).unwrap(), before);
    assert_eq!(session.trace().unwrap(), head);
    session.checkpoint_out(&dir.path().join("absent").join("out"));
    assert!(session.call("force_think", json!({})).is_err());
    assert_eq!(session.trace().unwrap(), head);
    assert_eq!(std::fs::read(&cp).unwrap(), before);
}
#[test]
fn checkpoint_checksum_and_private_file_policy_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("fixture.json");
    let cp = dir.path().join("checkpoint.json");
    write_json(&f, &fixture());
    initial(&f, &cp, 2);
    let original = read_json(&cp);
    let mut truncated = original.clone();
    truncated["records"].as_array_mut().unwrap().pop();
    write_json(&cp, &truncated);
    let out = process(&f, Some(&cp), None, true, &[]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("digest mismatch"));
    write_json(&cp, &original);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        std::fs::set_permissions(&cp, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!process(&f, Some(&cp), None, true, &[]).status.success());
        std::fs::set_permissions(&cp, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.path().join("link.json");
        symlink(&cp, &link).unwrap();
        assert!(!process(&f, Some(&link), None, true, &[]).status.success());
        let before = std::fs::read(&cp).unwrap();
        let out = process(&f, None, Some(&link), true, &[("load", json!({}))]);
        assert!(out.status.success());
        let response: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(response["result"]["isError"], true);
        assert_eq!(std::fs::read(&cp).unwrap(), before);
    }
    let before = std::fs::read(&f).unwrap();
    assert!(!process(&f, None, Some(&f), true, &[]).status.success());
    assert_eq!(std::fs::read(&f).unwrap(), before);
}

#[test]
fn oversized_noncommitted_and_overbudget_recordings_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let cp = dir.path().join("checkpoint.json");
    let mut session = Session::new(fixture(), true).unwrap();
    session.checkpoint_out(&cp);
    session.call("load", json!({})).unwrap();
    let zero = read_json(&cp);
    for records in [
        json!([{"status":"failed"}]),
        json!(vec![json!({"status":"committed"}); 33]),
    ] {
        let mut edited = zero.clone();
        edited["records"] = records;
        redigest(&mut edited);
        write_json(&cp, &edited);
        assert!(session.resume_checkpoint(&cp).is_err());
    }
    std::fs::write(&cp, vec![b' '; 16 * 1024 * 1024 + 1]).unwrap();
    assert!(session.resume_checkpoint(&cp).is_err());
    assert_eq!(session.trace().unwrap()["records"], json!([]));
    let mut setup = fixture();
    setup["guest_script"]["usage"]["compute"] = json!(u64::MAX);
    let mut failed = Session::new(setup, true).unwrap();
    failed.checkpoint_out(&cp);
    failed.call("load", json!({})).unwrap();
    let before = std::fs::read(&cp).unwrap();
    assert!(failed.call("force_think", json!({})).is_err());
    assert_eq!(std::fs::read(&cp).unwrap(), before);
    assert_eq!(failed.trace().unwrap()["records"], json!([]));
}
