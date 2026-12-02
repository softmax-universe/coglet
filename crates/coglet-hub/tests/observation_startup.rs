//! Binary startup custody only; actual CLI/runtime qualification is separate.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn start(root: &Path, config: &Path) -> (Running, String) {
    let mut child = Running(
        Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
            .args(["serve", root.to_str().unwrap(), config.to_str().unwrap()])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line);
        let _ = send.send((result, line));
    });
    let (result, line) = receive
        .recv_timeout(Duration::from_secs(15))
        .expect("bounded startup");
    result.unwrap();
    (child, line)
}
fn write_config(path: &Path, v: &Value) {
    std::fs::write(path, serde_json::to_vec(v).unwrap()).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}
fn rejected(root: &Path, config: &Path) {
    let (mut child, line) = start(root, config);
    assert!(
        line.is_empty(),
        "must reject before bootstrap disclosure: {line}"
    );
    assert!(!child.0.wait().unwrap().success());
    assert!(!root.join("operator.sock").exists());
}

#[test]
fn observation_startup_config_requires_private_owned_regular_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("state");
    let config = dir.path().join("config.json");
    write_config(&config, &json!({}));
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o644)).unwrap();
    rejected(&root, &config);
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.path().join("link.json");
    std::os::unix::fs::symlink(&config, &link).unwrap();
    rejected(&root, &link);
    // A private regular file remains a supported legacy config.
    let (_child, line) = start(&root, &config);
    assert!(serde_json::from_str::<Value>(&line).unwrap()["hub"].is_string());
}

#[test]
fn observation_startup_absence_retires_persisted_policy_before_socket() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("state");
    let config = dir.path().join("config.json");
    write_config(&config, &json!({}));
    let (child, _) = start(&root, &config);
    drop(child);
    // Seed only the previous active-mapping table to observe binary retirement.
    // Private-payload transactional purge is separately tested through Service.
    let uid = std::fs::metadata(&root).unwrap().uid();
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    db.execute(
        "INSERT INTO operator_observation_policy VALUES(?1,'old-device','old-target','old-digest')",
        [uid],
    )
    .unwrap();
    let (_child, line) = start(&root, &config);
    assert!(!line.is_empty());
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM operator_observation_policy WHERE uid=?1",
            [uid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0, "no observation config is explicit retirement");
}

#[test]
fn observation_startup_invalid_policy_never_exposes_socket() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("state");
    let config = dir.path().join("config.json");
    let uid = std::fs::metadata(dir.path()).unwrap().uid();
    write_config(
        &config,
        &json!({"observation":{"uid":uid,"actor":format!("coglet:{}","33".repeat(32)),"quota_bytes":16777216,"max_workers":17,"mappings":[]}}),
    );
    rejected(&root, &config);
}

#[test]
fn observation_startup_provisions_exact_mapping_after_registration() {
    use coglet_proto::signing;
    use iroh::SecretKey;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("state");
    let config = dir.path().join("config.json");
    let identity = Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
        .args(["identity", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(identity.status.success());
    let hub: Value = serde_json::from_slice(&identity.stdout).unwrap();
    let device = SecretKey::generate().public().to_string();
    let key = SecretKey::generate();
    let target = format!("coglet:{}", key.public());
    let actor = format!("coglet:{}", "33".repeat(32));
    let uid = std::fs::metadata(&root).unwrap().uid();
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let statement = json!({"purpose":"delegation","hub":hub["hub"],"device":device,
        "coglet":target,"generation":1,"expires":expires,"methods":["manage.read","manage.tail_log"]});
    let signature = key.sign(&signing::preimage("delegation", &statement).unwrap());
    let proof = json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())});
    write_config(
        &config,
        &json!({"coglets":[{"coglet":target,"device":device,"grant_generation":1,"delegation":proof,"events":[],"actions":[]}],
        "observation":{"uid":uid,"actor":actor,"quota_bytes":16777216,"max_workers":1,
        "mappings":[{"device":device,"target":target,"read_paths":["/logs/a.jsonl"],"tail":false,"max_expires_unix_s":expires}]}}),
    );
    let (child, line) = start(&root, &config);
    assert!(!line.is_empty(), "valid observation startup failed");
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let active: (String, String) = db
        .query_row(
            "SELECT device,target FROM operator_observation_policy WHERE uid=?1",
            [uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(active, (device.clone(), target.clone()));
    let scopes: Vec<String> = db
        .prepare("SELECT method FROM proto_scopes WHERE actor=?1")
        .unwrap()
        .query_map([&actor], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(scopes, vec!["manage.read"], "read does not imply tail");
    drop(child);
    write_config(&config, &json!({}));
    let (_child, line) = start(&root, &config);
    assert!(!line.is_empty());
    let n: i64 = db
        .query_row(
            "SELECT count(*) FROM operator_observation_policy",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);
}
