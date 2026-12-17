//! Configured process-lifetime listeners are tested in finite reaped children.
use super::*;

#[test]
fn incoming_action_device_config_adapter_both_listeners() {
    // Acquisition is not device latency; build before the finite child deadline.
    runtime_binary("cogletd");
    for name in [
        "incoming_action_real_adapter_accept_outcome_replay_conflict_restart",
        "incoming_action_reference_listener_accept_outcome_replay_conflict_restart",
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("configured.log");
        let log = std::fs::File::create(&path).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                &format!("receiver_tests::incoming_adapter::{name}"),
                "--exact",
                "--nocapture",
            ])
            .env("COGLET_INCOMING_CONFIGURED", "1")
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap();
        let mut child = ChildGuard(child);
        let start = std::time::Instant::now();
        let status = loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                break status;
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "configured child timed out: {}",
                std::fs::read_to_string(&path).unwrap()
            );
            std::thread::sleep(Duration::from_millis(25));
        };
        let output = std::fs::read_to_string(path).unwrap();
        assert!(status.success(), "{output}");
        assert!(
            output.contains("1 passed; 0 failed; 0 ignored"),
            "zero-test or failed child: {output}"
        );
    }
}
