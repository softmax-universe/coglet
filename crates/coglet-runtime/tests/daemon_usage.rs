#![cfg(feature = "device")]

#[test]
fn daemon_usage_advertises_current_manage_interface() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_cogletd"))
        .arg("--unknown-option")
        .output()
        .expect("run actual cogletd usage path");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let usage = String::from_utf8(output.stderr).unwrap();
    assert!(usage.contains("--router-service CONFIG.json"));
    assert!(usage.contains("manage.patch/tail_log/read/write/pause/step"));
    assert!(usage.contains("hub.install/start/stop/status/receipt/inbox/cancel"));
    assert!(usage.contains("native-engine feature"));
    assert!(usage.contains("without a connected adapter session"));
    assert_eq!(
        usage
            .split("then serves ")
            .nth(1)
            .unwrap()
            .split(" It does not ")
            .next()
            .unwrap(),
        "manage.patch/tail_log/read/write/pause/step and hub.install/start/stop/status/receipt/inbox/cancel/actions."
    );
}

#[cfg(all(unix, feature = "native-engine"))]
#[test]
fn daemon_refuses_abi_1_2_before_opening_runtime_wal_or_surface() {
    use serde_json::{Value, json};
    let dir = tempfile::tempdir().unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["version"] = json!("1.2");
    setup["manifest"]["execution_profile"] = json!("guest-read-1.2");
    coglet_runtime::Runtime::from_fixture(&setup).unwrap();
    let setup_file = dir.path().join("setup.json");
    std::fs::write(&setup_file, serde_json::to_vec(&setup).unwrap()).unwrap();
    let binding_file = dir.path().join("binding.json");
    std::fs::write(
        &binding_file,
        serde_json::to_vec(&json!({"surface":format!("surface:{}", "b".repeat(64)),
            "permitted_coglets":[setup["manifest"]["id"]]}))
        .unwrap(),
    )
    .unwrap();
    let wal = dir.path().join("state.wal");
    // A nonexistent parent also bounds the test if a regression reaches bind.
    let socket = dir.path().join("absent/surface.sock");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_cogletd"))
        .arg("--surface-service-socket")
        .arg(&socket)
        .arg(&binding_file)
        .arg("0")
        .arg(&wal)
        .arg(&setup_file)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("guest-read-1.2 production activation is disabled"),
        "{stderr}"
    );
    assert!(!wal.exists());
    assert!(!socket.exists());
}
