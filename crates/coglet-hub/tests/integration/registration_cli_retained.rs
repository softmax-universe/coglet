//! Stopped-router registration with a non-exportable, already enrolled device.
use coglet_hub::Store;
use coglet_proto::{authority::Authority, signing};
use iroh::{EndpointId, SecretKey};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
    time::Duration,
};

struct Fixture {
    root: tempfile::TempDir,
    device: EndpointId,
    config: Value,
}

fn private_file(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let hub = SecretKey::generate();
        let guest = SecretKey::generate();
        // Retain only the device's public identity: there is no exportable key.
        let device = SecretKey::generate().public();
        private_file(
            &root.path().join("hub.key"),
            hex::encode(hub.to_bytes()).as_bytes(),
        );
        private_file(&root.path().join("guest.key"), &guest.to_bytes());
        let config = json!({
            "hub": hub.public().to_string(), "device": device.to_string(),
            "coglet": format!("coglet:{}", guest.public()),
            "coglet_key_path": root.path().join("guest.key"),
            "grant_generation": 1, "delegation_generation": 1,
            "expires": u64::MAX, "methods": ["manage.patch"],
            "events": [], "actions": []
        });
        Self {
            root,
            device,
            config,
        }
    }

    fn authority(&self) -> Authority {
        let db = self.root.path().join("kernel.db");
        // Production's canonical Store must own schema validation first.
        drop(Store::open(&db).unwrap());
        Authority::open(db).unwrap()
    }

    fn enroll(&self) -> Authority {
        let authority = self.authority();
        authority.open_window(Duration::from_secs(60)).unwrap();
        let invite = authority
            .issue_invite(self.device, Duration::from_secs(60), vec![])
            .unwrap();
        authority.enroll(self.device, Some(&invite)).unwrap();
        authority.close_window().unwrap();
        authority
    }

    fn invoke(&self) -> Output {
        let path = self.root.path().join("registration.json");
        private_file(&path, &serde_json::to_vec(&self.config).unwrap());
        Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
            .arg("register-coglet")
            .arg(self.root.path())
            .arg(path)
            .output()
            .unwrap()
    }

    fn count(&self, table: &str) -> i64 {
        Connection::open(self.root.path().join("kernel.db"))
            .unwrap()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    fn assert_refused(&self) {
        let output = self.invoke();
        assert!(!output.status.success(), "unexpected success: {:?}", output);
        assert!(output.stdout.is_empty());
        if self.root.path().join("kernel.db").exists() {
            let db = Connection::open(self.root.path().join("kernel.db")).unwrap();
            for table in ["registry", "provisioning", "proto_delegations"] {
                let exists: bool = db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                        [table],
                        |row| row.get(0),
                    )
                    .unwrap();
                if exists {
                    assert_eq!(self.count(table), 0, "refusal persisted {table}");
                }
            }
        }
        self.assert_no_device_file();
    }

    fn assert_no_device_file(&self) {
        let mut keys: Vec<_> = fs::read_dir(self.root.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| Path::new(name).extension().is_some_and(|ext| ext == "key"))
            .collect();
        keys.sort();
        assert_eq!(keys, ["guest.key", "hub.key"]);
    }
}

#[test]
fn enrolled_device_registers_without_device_file_and_retries_with_null_path() {
    let mut fixture = Fixture::new();
    drop(fixture.enroll()); // Prove durable enrollment, not a live enrollment window.
    let output = fixture.invoke();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["registration"]["device"], fixture.device.to_string());
    assert_eq!(result["peer"]["device"], fixture.device.to_string());
    assert_eq!(result["enrollment_grants_installed"], false);
    assert_eq!(result["runtime_authority_installed"], false);
    let proof = &result["registration"]["delegation"];
    assert_eq!(
        proof["signer"],
        fixture.config["coglet"]
            .as_str()
            .unwrap()
            .strip_prefix("coglet:")
            .unwrap()
    );
    signing::delegation_methods(proof, proof["signer"].as_str().unwrap(), Some(1)).unwrap();
    let db = Connection::open(fixture.root.path().join("kernel.db")).unwrap();
    let stored: String = db
        .query_row(
            "SELECT config FROM registry WHERE target=?1",
            [fixture.config["coglet"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&stored).unwrap(),
        result["registration"]
    );
    assert_eq!(fixture.count("proto_peers"), 1);
    assert_eq!(fixture.count("proto_grants"), 0);
    assert_eq!(fixture.count("proto_delegations"), 1);
    assert_eq!(fixture.count("provisioning"), 0);
    fixture.assert_no_device_file();

    fixture.config["device_key_path"] = Value::Null;
    let retry = fixture.invoke();
    assert!(
        retry.status.success(),
        "{}",
        String::from_utf8_lossy(&retry.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&retry.stdout).unwrap(),
        result
    );
    assert_eq!(fixture.count("registry"), 1);
    assert_eq!(fixture.count("proto_peers"), 1);
    assert_eq!(fixture.count("proto_grants"), 0);
    fixture.assert_no_device_file();
}

#[test]
fn raw_device_file_preserves_registration_without_enrolling_peer() {
    let mut fixture = Fixture::new();
    let device = SecretKey::generate();
    let path = fixture.root.path().join("device.key");
    private_file(&path, &device.to_bytes());
    fixture.config["device"] = json!(device.public().to_string());
    fixture.config["device_key_path"] = json!(path);
    let output = fixture.invoke();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fixture.count("registry"), 1);
    assert_eq!(fixture.count("proto_peers"), 0);
    assert_eq!(fixture.count("proto_grants"), 0);
}

#[test]
fn unknown_device_is_not_enrolled_by_registration() {
    let fixture = Fixture::new();
    let authority = fixture.authority();
    let other = SecretKey::generate().public();
    authority.open_window(Duration::from_secs(60)).unwrap();
    let invite = authority
        .issue_invite(other, Duration::from_secs(60), vec![])
        .unwrap();
    authority.enroll(other, Some(&invite)).unwrap();
    authority.close_window().unwrap();
    fixture.assert_refused();
    assert_eq!(fixture.count("proto_peers"), 1);
    assert!(authority.enroll(fixture.device, None).is_err());
    assert!(authority.enroll(other, None).is_ok());
}

#[test]
fn unconsumed_invitation_is_not_device_enrollment() {
    let fixture = Fixture::new();
    let authority = fixture.authority();
    authority.open_window(Duration::from_secs(60)).unwrap();
    let invite = authority
        .issue_invite(fixture.device, Duration::from_secs(60), vec![])
        .unwrap();
    fixture.assert_refused();
    assert_eq!(fixture.count("proto_peers"), 0);
    let db = Connection::open(fixture.root.path().join("kernel.db")).unwrap();
    let used: i64 = db
        .query_row("SELECT used FROM proto_invites", [], |row| row.get(0))
        .unwrap();
    assert_eq!(used, 0);
    // The refusal has not consumed the still-live invitation.
    authority.enroll(fixture.device, Some(&invite)).unwrap();
}

#[test]
fn revoked_device_cannot_register_without_device_file() {
    let fixture = Fixture::new();
    let authority = fixture.enroll();
    authority.revoke_peer(fixture.device).unwrap();
    fixture.assert_refused();
    assert_eq!(fixture.count("proto_peers"), 0);
}

#[test]
fn missing_canonical_database_cannot_enroll_device() {
    let fixture = Fixture::new();
    fixture.assert_refused();
    assert_eq!(fixture.count("proto_peers"), 0);
}

#[test]
fn malformed_device_pin_is_rejected_before_database_creation() {
    for device in ["", "not-an-endpoint", "coglet:bad", &"00".repeat(31)] {
        let mut fixture = Fixture::new();
        fixture.config["device"] = json!(device);
        fixture.assert_refused();
        assert!(!fixture.root.path().join("kernel.db").exists());
    }
}

#[test]
fn split_authority_is_not_accepted_as_canonical_enrollment() {
    let fixture = Fixture::new();
    let authority = Authority::open(fixture.root.path().join("authority.db")).unwrap();
    authority.open_window(Duration::from_secs(60)).unwrap();
    let invite = authority
        .issue_invite(fixture.device, Duration::from_secs(60), vec![])
        .unwrap();
    authority.enroll(fixture.device, Some(&invite)).unwrap();
    fixture.assert_refused();
    assert!(!fixture.root.path().join("kernel.db").exists());
}

#[test]
fn supplied_device_path_never_falls_back_to_existing_enrollment() {
    let mut fixture = Fixture::new();
    drop(fixture.enroll());
    fixture.config["device_key_path"] = json!(fixture.root.path().join("absent-device.key"));
    fixture.assert_refused();
    assert_eq!(fixture.count("proto_peers"), 1);
}
