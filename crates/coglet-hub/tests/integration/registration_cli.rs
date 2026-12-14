//! Actual CLI proof: retained keys -> signed registration -> sole Kernel Store.
use coglet_proto::{authority::Authority, signing};
use iroh::SecretKey;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

fn private(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
fn run(root: &Path, config: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
        .arg("register-coglet")
        .arg(root)
        .arg(config)
        .output()
        .unwrap()
}
fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
struct Fixture {
    _temp: tempfile::TempDir,
    root: std::path::PathBuf,
    file: std::path::PathBuf,
    hub: SecretKey,
    device: SecretKey,
    coglet: SecretKey,
    config: Value,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("router");
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let hub = SecretKey::generate();
        let device = SecretKey::generate();
        let coglet = SecretKey::generate();
        private(&root.join("hub.key"), hex::encode(hub.to_bytes()));
        private(&root.join("device.key"), device.to_bytes());
        private(&root.join("guest.key"), hex::encode(coglet.to_bytes()));
        let expires = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3600;
        let config = json!({"hub":hub.public().to_string(),
            "device":device.public().to_string(),"coglet":format!("coglet:{}",coglet.public()),
            "device_key_path":root.join("device.key"),"coglet_key_path":root.join("guest.key"),
            "grant_generation":1,"delegation_generation":1,"expires":expires,
            "methods":["manage.patch","hub.install","hub.start","hub.status"],
            "events":[],"actions":[]});
        let file = root.join("registration.json");
        private(&file, serde_json::to_vec(&config).unwrap());
        Self {
            _temp: temp,
            root,
            file,
            hub,
            device,
            coglet,
            config,
        }
    }
    fn write(&self) {
        private(&self.file, serde_json::to_vec(&self.config).unwrap());
    }
    fn count(&self) -> i64 {
        rusqlite::Connection::open(self.root.join("kernel.db"))
            .unwrap()
            .query_row("SELECT count(*) FROM registry", [], |r| r.get(0))
            .unwrap()
    }
}
#[test]
fn retained_pair_registers_deterministically_without_enrollment_or_runtime_authority() {
    let f = Fixture::new();
    let key_before = fs::read(f.root.join("hub.key")).unwrap();
    let first = success(run(&f.root, &f.file));
    assert_eq!(first, success(run(&f.root, &f.file)));
    let registration = &first["registration"];
    assert_eq!(registration["device"], f.device.public().to_string());
    assert_eq!(registration["coglet"], f.config["coglet"]);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    signing::delegation_methods(
        &registration["delegation"],
        &f.coglet.public().to_string(),
        Some(now),
    )
    .unwrap();
    let db = rusqlite::Connection::open(f.root.join("kernel.db")).unwrap();
    let saved: String = db
        .query_row(
            "SELECT config FROM registry WHERE target=?1",
            [f.config["coglet"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&saved).unwrap(),
        *registration
    );
    assert_eq!(f.count(), 1);
    let peers: i64 = db
        .query_row("SELECT count(*) FROM proto_peers", [], |r| r.get(0))
        .unwrap();
    assert_eq!(peers, 0, "registration is not enrollment");
    assert_eq!(first["enrollment_grants_installed"], false);
    assert_eq!(first["runtime_authority_installed"], false);
    assert_eq!(fs::read(f.root.join("hub.key")).unwrap(), key_before);
    // A second compiled guest can register on the same retained device, with no
    // invented principal and no access to the first guest's signing key.
    let second_key = SecretKey::generate();
    private(&f.root.join("second.key"), second_key.to_bytes());
    let mut second = f.config.clone();
    second["coglet"] = json!(format!("coglet:{}", second_key.public()));
    second["coglet_key_path"] = json!(f.root.join("second.key"));
    private(&f.file, serde_json::to_vec(&second).unwrap());
    let result = success(run(&f.root, &f.file));
    assert_eq!(result["registration"]["device"], registration["device"]);
    assert_eq!(f.count(), 2);
}
#[test]
fn startup_requires_one_peer_and_preserves_combined_guest_and_existing_grants() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::time::Duration;
    struct Serving(std::process::Child);
    impl Drop for Serving {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let f = Fixture::new();
    let first = success(run(&f.root, &f.file));
    let second_key = SecretKey::generate();
    private(&f.root.join("second.key"), second_key.to_bytes());
    let mut config = f.config.clone();
    config["coglet"] = json!(format!("coglet:{}", second_key.public()));
    config["coglet_key_path"] = json!(f.root.join("second.key"));
    private(&f.file, serde_json::to_vec(&config).unwrap());
    let second = success(run(&f.root, &f.file));
    let startup = f.root.join("startup.json");
    private(
        &startup,
        serde_json::to_vec(&json!({
            "peers":[first["peer"],second["peer"]],"coglets":[]
        }))
        .unwrap(),
    );
    let refused = Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
        .arg("serve")
        .arg(&f.root)
        .arg(&startup)
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("one entry per device"));
    let db = rusqlite::Connection::open(f.root.join("kernel.db")).unwrap();
    let invites: i64 = db
        .query_row("SELECT count(*) FROM proto_invites", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        invites, 0,
        "duplicate refusal must not issue any invitation"
    );

    // Combine before first enrollment, retaining existing exact grant values.
    let mut grants = vec![json!({"method":"hub.health","target":null,
        "expires":f.config["expires"],"generation":1})];
    grants.extend(first["peer"]["grants"].as_array().unwrap().iter().cloned());
    grants.extend(second["peer"]["grants"].as_array().unwrap().iter().cloned());
    private(
        &startup,
        serde_json::to_vec(&json!({"peers":[{
        "device":f.device.public().to_string(),"grants":grants
    }],"coglets":[]}))
        .unwrap(),
    );
    let mut child = Serving(
        Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
            .arg("serve")
            .arg(&f.root)
            .arg(&startup)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (send, recv) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
        let _ = send.send(result);
    });
    let line = recv.recv_timeout(Duration::from_secs(20));
    drop(child);
    reader.join().unwrap();
    let ready: Value = serde_json::from_str(&line.unwrap().unwrap()).unwrap();
    assert!(ready["invites"][f.device.public().to_string()].is_string());
    let saved: String = db
        .query_row("SELECT grants FROM proto_invites", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&saved).unwrap(),
        json!(grants)
    );
    assert_eq!(f.count(), 2);
    let peers: i64 = db
        .query_row("SELECT count(*) FROM proto_peers", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        peers, 0,
        "issuing the combined invite is still not enrollment"
    );
}

#[test]
fn registration_refuses_key_mismatch_unknown_fields_and_nonprivate_inputs_before_store() {
    let mut f = Fixture::new();
    for field in ["hub", "device", "coglet"] {
        let original = f.config[field].clone();
        f.config[field] = json!("wrong");
        f.write();
        assert!(!run(&f.root, &f.file).status.success());
        assert!(!f.root.join("kernel.db").exists());
        f.config[field] = original;
    }
    f.config["browser_process"] = json!(true);
    f.write();
    assert!(!run(&f.root, &f.file).status.success());
    assert!(!f.root.join("kernel.db").exists());
    f.config.as_object_mut().unwrap().remove("browser_process");
    f.write();
    fs::set_permissions(f.root.join("device.key"), fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!run(&f.root, &f.file).status.success());
    assert!(!f.root.join("kernel.db").exists());
}
#[test]
fn registration_never_creates_keys_or_replaces_registered_policy() {
    let mut f = Fixture::new();
    fs::remove_file(f.root.join("hub.key")).unwrap();
    assert!(!run(&f.root, &f.file).status.success());
    assert!(!f.root.join("hub.key").exists());
    private(&f.root.join("hub.key"), hex::encode(f.hub.to_bytes()));
    success(run(&f.root, &f.file));
    f.config["expires"] = json!(f.config["expires"].as_u64().unwrap() + 1);
    f.write();
    assert!(!run(&f.root, &f.file).status.success());
    assert_eq!(f.count(), 1);
    f.config["expires"] = json!(f.config["expires"].as_u64().unwrap() - 1);
    f.write();
    // A tombstoned delegation cannot be resurrected by an identical registration.
    let authority = Authority::open(f.root.join("kernel.db")).unwrap();
    authority
        .revoke_delegation(f.hub.public(), f.config["coglet"].as_str().unwrap())
        .unwrap();
    success(run(&f.root, &f.file));
    assert!(
        authority
            .authorize_delegation(
                f.hub.public(),
                f.device.public(),
                f.config["coglet"].as_str().unwrap(),
                "manage.patch",
                || Some(1),
                1
            )
            .is_err()
    );
}
