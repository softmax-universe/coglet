//! Distinct entry points share one feature set, never an output-file overwrite.
#![cfg(feature = "browser-installed-host")]
use std::process::Command;

#[test]
fn helper_feature_contracts_remain_distinct() {
    let host = Command::new(env!("CARGO_BIN_EXE_browser-installed-host"))
        .arg("--features")
        .output()
        .unwrap();
    assert!(host.status.success());
    let features: serde_json::Value = serde_json::from_slice(&host.stdout).unwrap();
    assert_eq!(features["browser_installed_host"], true);
    assert_eq!(features["native_engine"], "wamr");
    let receiver = Command::new(env!("CARGO_BIN_EXE_coglet-router-receiver"))
        .arg("--features")
        .output()
        .unwrap();
    assert!(receiver.status.success());
    assert_eq!(
        String::from_utf8(receiver.stdout).unwrap().trim(),
        "engine=wamr device=true validator=coglet-runtime-git-validator"
    );
}

#[test]
fn helpers_reject_each_others_entry_modes() {
    for (binary, args) in [
        (
            env!("CARGO_BIN_EXE_browser-installed-host"),
            vec!["--router-service", "absent"],
        ),
        (
            env!("CARGO_BIN_EXE_browser-installed-host"),
            vec!["--remote-receiver", "absent", "absent"],
        ),
        (
            env!("CARGO_BIN_EXE_coglet-router-receiver"),
            vec!["--config", "absent"],
        ),
    ] {
        let output = Command::new(binary).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .starts_with("usage:")
        );
    }
}
