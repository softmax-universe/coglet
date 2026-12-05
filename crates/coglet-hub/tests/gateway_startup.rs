//! Actual production binary lifecycle controls. No runtime/provider qualification.
#![cfg(target_os = "linux")]
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn settings() -> Value {
    json!({"device":iroh::SecretKey::generate().public().to_string(),"actor":format!("hub:{}","1".repeat(64)),
        "origin":{"trace_id":"ab".repeat(16),"coglet":format!("coglet:{}","2".repeat(64)),"code_hash":"a".repeat(64),"manifest_hash":"b".repeat(64),"code_tree_hash":"c".repeat(64)},
        "authority_file":"/synthetic/authority.db","readiness_socket":"/synthetic/ready.sock","runtime_uid":unsafe{libc::geteuid()},
        "grant_generation":1,"delegation_generation":1,"budget":2000,"route":"fixture","provider":"pool",
        "endpoint":"http://127.0.0.1:1/v1/chat/completions","model":"fixture","secret_name":"fixture","aws_secret_id":"synthetic",
        "ceiling":1026,"max_output_tokens":1,"max_prompt_bytes":1,"input_micro_per_token":1,"output_micro_per_token":1})
}
fn start(root: &Path, config: &Value) -> ChildGuard {
    let path = root.join("config.json");
    fs::write(&path, serde_json::to_vec(config).unwrap()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let out = fs::File::create(root.join("bootstrap.json")).unwrap();
    let err = fs::File::create(root.join("stderr.txt")).unwrap();
    // A relative state root keeps the real AF_UNIX path short even when the
    // owning workspace is long. No outside-workspace fixture or alias is used.
    ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
            .current_dir(root)
            .args(["serve", ".", "config.json"])
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .spawn()
            .unwrap(),
    )
}
fn wait(child: &mut ChildGuard) -> ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            return status;
        }
        assert!(Instant::now() < deadline, "child did not stop");
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn booted(root: &Path, child: &mut ChildGuard) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "child exited before bootstrap: {}",
            fs::read_to_string(root.join("stderr.txt")).unwrap()
        );
        if fs::read_to_string(root.join("bootstrap.json"))
            .is_ok_and(|s| serde_json::from_str::<Value>(&s).is_ok())
        {
            return;
        }
        assert!(Instant::now() < deadline, "bootstrap deadline");
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn interrupt(child: &ChildGuard) {
    assert_eq!(unsafe { libc::kill(child.0.id() as i32, libc::SIGINT) }, 0);
}
fn status(root: &Path, child: &ChildGuard) {
    // Connect through the live child's cwd to keep the actual socket pathname short.
    let path = PathBuf::from(format!("/proc/{}/cwd/operator.sock", child.0.id()));
    let mut stream = UnixStream::connect(path).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let bytes=serde_json::to_vec(&json!({"version":"local-1","operation_id":"ab".repeat(16),"op":"status","timeout_ms":100,"params":{"device":"11".repeat(32),"target":format!("coglet:{}","22".repeat(32))}})).unwrap();
    stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&bytes).unwrap();
    let mut n = [0; 4];
    stream.read_exact(&mut n).unwrap();
    let n = u32::from_be_bytes(n);
    assert!(n < 65536);
    let mut reply = vec![0; n as usize];
    stream.read_exact(&mut reply).unwrap();
    let reply: Value = serde_json::from_slice(&reply).unwrap();
    // Unprovisioned service must answer; this does not claim runtime status success.
    assert!(!reply.is_null());
    assert!(root.join("kernel.db").exists());
}
#[test]
fn configured_worker_wait_is_owned_and_sigint_joins_without_network_effects() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = json!({"gateway":settings()});
    let mut child = start(root, &config);
    booted(root, &mut child);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let ready = rusqlite::Connection::open_with_flags(
            root.join("llm-gateway.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .and_then(|db| {
            db.query_row("SELECT COUNT(*) FROM gateway_host_policy", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .ok()
            == Some(1);
        if ready {
            break;
        }
        assert!(Instant::now() < deadline, "policy did not commit");
        std::thread::sleep(Duration::from_millis(5));
    }
    status(root, &child);
    interrupt(&child);
    assert!(wait(&mut child).success());
    assert!(
        fs::read_to_string(root.join("stderr.txt"))
            .unwrap()
            .is_empty()
    );
    // Exact configuration restart is accepted before enrollment; the worker
    // still performs no secret lookup, HTTP, or compiled guest execution.
    let mut child = start(root, &config);
    booted(root, &mut child);
    status(root, &child);
    interrupt(&child);
    assert!(wait(&mut child).success());
}
#[test]
fn configured_worker_failure_stops_daemon_and_does_not_rebind_retained_policy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = json!({"gateway":settings()});
    let mut child = start(root, &config);
    booted(root, &mut child);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !root.join("llm-gateway.db").exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    interrupt(&child);
    assert!(wait(&mut child).success());
    let db = rusqlite::Connection::open(root.join("llm-gateway.db")).unwrap();
    let original: Vec<u8> = db
        .query_row("SELECT policy FROM gateway_host_policy", [], |r| r.get(0))
        .unwrap();
    drop(db);
    let mut changed = config.clone();
    changed["gateway"]["route"] = json!("different");
    let mut child = start(root, &changed);
    assert!(!wait(&mut child).success());
    assert!(
        fs::read_to_string(root.join("stderr.txt"))
            .unwrap()
            .contains("gateway worker stopped; operator reconciliation required")
    );
    let db = rusqlite::Connection::open(root.join("llm-gateway.db")).unwrap();
    let retained: Vec<u8> = db
        .query_row("SELECT policy FROM gateway_host_policy", [], |r| r.get(0))
        .unwrap();
    assert_eq!(original, retained);
}
#[test]
fn malformed_gateway_is_rejected_before_bootstrap_or_ledger_creation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut s = settings();
    s["endpoint"] = json!("http://localhost:1/complete");
    let mut child = start(root, &json!({"gateway":s}));
    assert!(!wait(&mut child).success());
    assert!(fs::read(root.join("bootstrap.json")).unwrap().is_empty());
    assert!(!root.join("llm-gateway.db").exists());
}

#[test]
fn console_cleanup_failure_refuses_before_starting_gateway_owner() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // An operator-owned non-file entry cannot be removed as a stale export.
    // Startup must fail before spawning a blocking worker that waits forever
    // for enrollment, not release StateLock while that worker still owns I/O.
    fs::create_dir(root.join("console.json")).unwrap();
    let mut child = start(root, &json!({"gateway":settings()}));
    assert!(!wait(&mut child).success());
    assert!(fs::read(root.join("bootstrap.json")).unwrap().is_empty());
    assert!(!root.join("kernel.db").exists());
    assert!(!root.join("operator.sock").exists());
    assert!(!root.join("llm-gateway.db").exists());
    assert!(root.join("console.json").is_dir());
}
