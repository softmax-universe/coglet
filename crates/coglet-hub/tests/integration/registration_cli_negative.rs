//! File and method rejection before any Kernel registration is retained.
use iroh::SecretKey;
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    process::Command,
};

#[test]
fn retained_registration_rejects_hex_device_keys_symlinks_and_expired_proofs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    let hub = SecretKey::generate();
    let device = SecretKey::generate();
    let guest = SecretKey::generate();
    for (name, bytes) in [
        ("hub.key", hex::encode(hub.to_bytes()).into_bytes()),
        ("device.key", hex::encode(device.to_bytes()).into_bytes()),
        ("guest.key", guest.to_bytes().to_vec()),
    ] {
        fs::write(root.join(name), bytes).unwrap();
        fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o600)).unwrap();
    }
    let mut config = json!({"hub":hub.public().to_string(),"device":device.public().to_string(),
        "coglet":format!("coglet:{}", guest.public()),"device_key_path":root.join("device.key"),
        "coglet_key_path":root.join("guest.key"),"grant_generation":1,"delegation_generation":1,
        "expires":u64::MAX,"methods":["manage.patch"],"events":[],"actions":[]});
    let path = root.join("config.json");
    let invoke = |value: &serde_json::Value| {
        fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
            .arg("register-coglet")
            .arg(root)
            .arg(&path)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(!root.join("kernel.db").exists());
    };
    invoke(&config); // CLI device identities are exactly raw bytes.
    for length in [0, 31, 33] {
        fs::write(root.join("device.key"), vec![0; length]).unwrap();
        invoke(&config);
    }
    fs::write(root.join("device.key"), device.to_bytes()).unwrap();
    fs::set_permissions(root.join("device.key"), fs::Permissions::from_mode(0o644)).unwrap();
    invoke(&config);
    fs::set_permissions(root.join("device.key"), fs::Permissions::from_mode(0o600)).unwrap();
    config["device"] = json!(SecretKey::generate().public().to_string());
    invoke(&config);
    config["device"] = json!(device.public().to_string());
    symlink(root.join("device.key"), root.join("device-link.key")).unwrap();
    config["device_key_path"] = json!(root.join("device-link.key"));
    invoke(&config);
    config["device_key_path"] = json!(root.join("device.key"));
    symlink(root.join("guest.key"), root.join("link.key")).unwrap();
    config["coglet_key_path"] = json!(root.join("link.key"));
    invoke(&config);
    config["coglet_key_path"] = json!(root.join("guest.key"));
    config["expires"] = json!(1);
    invoke(&config);
    config["expires"] = json!(u64::MAX);
    config["methods"] = json!(["invented.authority"]);
    invoke(&config);
}
