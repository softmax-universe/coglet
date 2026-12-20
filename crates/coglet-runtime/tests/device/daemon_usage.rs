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

#[cfg(all(
    any(target_os = "linux", target_os = "macos"),
    feature = "native-engine"
))]
#[path = "../support/daemon_guest_read.rs"]
mod guest_read;
