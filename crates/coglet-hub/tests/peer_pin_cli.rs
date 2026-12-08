//! Explicit local pinning exercises the actual operator binary and retained key.
use coglet_hub::Store;
use coglet_proto::authority::EnrollmentPin;
use iroh::SecretKey;
use std::{os::unix::fs::PermissionsExt, process::Command};
#[test]
fn peer_pin_cli_preserves_identity_and_refuses_foreign_local() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("home");
    let identity = Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
        .arg("identity")
        .arg(&root)
        .output()
        .unwrap();
    assert!(identity.status.success());
    let original = std::fs::read(root.join("hub.key")).unwrap();
    let key = SecretKey::from_bytes(&hex::decode(&original).unwrap().try_into().unwrap());
    let remote = SecretKey::generate().public();
    let mut pin = EnrollmentPin {
        household: "77".repeat(16),
        local_router: format!("hub:{}", key.public()),
        remote_router: format!("hub:{remote}"),
        attending: format!("hub:{}", key.public()),
    };
    let file = root.join("pin.json");
    std::fs::write(&file, serde_json::to_vec(&pin).unwrap()).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
        .arg("pin-peer")
        .arg(&root)
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Store::open(root.join("kernel.db"))
        .unwrap()
        .peering_verify_enroll(&pin.remote_router, &pin.local_router, &pin.request(false))
        .unwrap();
    assert_eq!(std::fs::read(root.join("hub.key")).unwrap(), original);
    pin.local_router = pin.remote_router.clone();
    std::fs::write(&file, serde_json::to_vec(&pin).unwrap()).unwrap();
    let refused = Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
        .arg("pin-peer")
        .arg(&root)
        .arg(&file)
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("retained router identity"));
}
