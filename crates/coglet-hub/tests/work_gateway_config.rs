//! Actual CLI refusal before Work epochs, registry or gateway ledger mutation.
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn gateway(coglet: char, actor: char) -> Value {
    json!({
        "device":iroh::SecretKey::generate().public().to_string(),
        "actor":format!("hub:{}", actor.to_string().repeat(64)),
        "origin":{"trace_id":"ab".repeat(16),"coglet":format!("coglet:{}", coglet.to_string().repeat(64)),
            "code_hash":"a".repeat(64),"manifest_hash":"b".repeat(64),"code_tree_hash":"c".repeat(64)},
        "authority_file":"/synthetic/authority.db","readiness_socket":"/synthetic/ready.sock","runtime_uid":1000,
        "grant_generation":1,"delegation_generation":1,"budget":2000,"route":"fixture","provider":"pool",
        "endpoint":"http://127.0.0.1:1/v1/chat/completions","model":"fixture","secret_name":"fixture","aws_secret_id":"synthetic",
        "ceiling":1026,"max_output_tokens":1,"max_prompt_bytes":1,"input_micro_per_token":1,"output_micro_per_token":1
    })
}
fn adapter() -> Value {
    json!({"role":"Executor","surface":format!("surface:{}","c".repeat(64)),
        "coglet":format!("coglet:{}","3".repeat(64)),"socket":"/synthetic/work.sock","runtime_uid":1000,
        "adapter_clock_at_start_us":1,"runtime_epoch_at_start_us":1,"grant_expires_us":1_000_001,"lifetime_s":1})
}
fn private(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
fn refused(config: &Value, message: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("hub");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let legacy = root.join("llm-gateway.db");
    let original = b"retained original custody sentinel";
    private(&legacy, original);
    let path = dir.path().join("config.json");
    private(&path, &serde_json::to_vec(config).unwrap());
    let mut child = Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
        .arg("serve")
        .arg(&root)
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("startup refusal exceeded bounded subprocess lifetime");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(message),
        "{:?}",
        output
    );
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read(legacy).unwrap(), original);
    assert!(!root.join("kernel.db").exists());
    assert!(!root.join("operator.sock").exists());
    assert!(
        !root
            .join(format!("llm-work-gateway-{}.db", "3".repeat(64)))
            .exists()
    );
}

fn refused_retained_work_policy(router_sender: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("hub");
    let identity = Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
        .args(["identity", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(identity.status.success());
    let hub: Value = serde_json::from_slice(&identity.stdout).unwrap();
    let original = gateway('2', '1');
    let work = gateway('3', '4');
    let legacy = root.join("llm-gateway.db");
    let additive = root.join(format!("llm-work-gateway-{}.db", "3".repeat(64)));
    for (path, settings) in [(&legacy, &original), (&additive, &work)] {
        let db = rusqlite::Connection::open(path).unwrap();
        db.execute_batch(
            "CREATE TABLE gateway_host_policy(singleton INTEGER PRIMARY KEY, policy BLOB NOT NULL)",
        )
        .unwrap();
        let policy =
            serde_json::to_vec(&json!({"version":1,"hub":hub["hub"],"settings":settings})).unwrap();
        db.execute("INSERT INTO gateway_host_policy VALUES(1,?1)", [&policy])
            .unwrap();
    }
    let before = [fs::read(&legacy).unwrap(), fs::read(&additive).unwrap()];
    let mut changed = work;
    let expected = if router_sender {
        changed["actor"] = json!(format!("hub:{}", hub["hub"].as_str().unwrap()));
        "gateway requires a dedicated non-router sender"
    } else {
        changed["route"] = json!("edited-route");
        "gateway retained Work host policy mismatch"
    };
    let path = dir.path().join("config.json");
    private(
        &path,
        &serde_json::to_vec(
            &json!({"gateway":original,"work_gateway":changed,"work_adapter":adapter()}),
        )
        .unwrap(),
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
        .arg("serve")
        .arg(&root)
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("retained Work policy refusal exceeded subprocess lifetime");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(expected),
        "{output:?}"
    );
    assert!(output.stdout.is_empty());
    assert!(
        !root.join("kernel.db").exists(),
        "Work admitted before policy refusal"
    );
    assert!(!root.join("operator.sock").exists());
    assert_eq!(fs::read(legacy).unwrap(), before[0]);
    assert_eq!(fs::read(additive).unwrap(), before[1]);
}

#[test]
fn cli_existing_work_policy_mismatch_refuses_before_admission() {
    refused_retained_work_policy(false);
}

#[test]
fn cli_work_router_sender_refuses_before_admission() {
    refused_retained_work_policy(true);
}

#[test]
fn cli_foreign_nested_gateway_origin_refuses_before_admission() {
    refused(
        &json!({"gateway":gateway('2','1'),"work_gateway":gateway('4','5'),"work_adapter":adapter()}),
        "Work executor and gateway origin mismatch",
    );
}

#[test]
fn cli_shared_original_sender_refuses_without_touching_legacy_ledger() {
    refused(
        &json!({"gateway":gateway('2','1'),"work_gateway":gateway('3','1'),"work_adapter":adapter()}),
        "Work gateway collides with original gateway custody",
    );
}

#[test]
fn cli_work_gateway_requires_executor_adapter() {
    refused(
        &json!({"work_gateway":gateway('3','4')}),
        "Work gateway requires an executor adapter",
    );
    let mut a = adapter();
    a["role"] = json!("Origin");
    refused(
        &json!({"work_gateway":gateway('3','4'),"work_adapter":a}),
        "Work executor and gateway origin mismatch",
    );
}

#[test]
fn cli_valid_composition_with_invalid_original_custody_refuses_before_admission() {
    refused(
        &json!({"gateway":gateway('2','1'),"work_gateway":gateway('3','4'),"work_adapter":adapter()}),
        "Work gateway original custody unavailable",
    );
}
