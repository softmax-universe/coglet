//! Actual executable startup/config/termination proof; no live vendor call.
#![cfg(unix)]
use serde_json::json;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
struct ChildGuard(std::process::Child);
impl std::ops::Deref for ChildGuard {
    type Target = std::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for ChildGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn config(directory: &std::path::Path) -> std::path::PathBuf {
    fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
    let key = directory.join("vendor.key");
    fs::write(&key, "test-key-must-not-appear-in-output").unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let path = directory.join("gateway.json");
    fs::write(&path, serde_json::to_vec(&json!({
        "bind":"127.0.0.1:0", "public_gateway_url":"https://hub.test/mcp/v1/gateway",
        "composio_api_base_url":"https://vendor.invalid", "vendor_key_file":key,
        "node_credential_sha256":{"node":"4f3c260d81790826ad0c55496923c001a6f9bc51f0a364be52e0cc65f3451d4f"},
        "servers":{}, "lease_ttl_secs":60, "cleanup_directory":directory
    })).unwrap()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    path
}
#[test]
fn executable_refuses_duplicate_node_credentials_before_listening() {
    let directory = tempfile::tempdir().unwrap();
    let path = config(directory.path());
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    value["node_credential_sha256"]["other"] = value["node_credential_sha256"]["node"].clone();
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_coglet-mcp-gateway"))
        .arg(&path)
        .env_clear()
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("duplicate node credential"));
}

#[test]
fn executable_serves_refusal_and_cleans_listener_on_sigterm() {
    let directory = tempfile::tempdir().unwrap();
    let path = config(directory.path());
    let mut child = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_coglet-mcp-gateway"))
            .arg(&path)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let value: serde_json::Value = serde_json::from_str(&line).unwrap();
    let addr: std::net::SocketAddr = value["listening"].as_str().unwrap().parse().unwrap();
    let mut socket = TcpStream::connect(addr).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let body = br#"{"adapter":"SoftmaxMCPHost","server":"gmail","account":"work"}"#;
    write!(socket, "POST /v1/mcp/lease HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer unknown-node\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
    socket.write_all(body).unwrap();
    let mut reply = String::new();
    socket.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 401"), "{reply}");
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let _ = child.wait();
            panic!("gateway did not terminate");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(TcpStream::connect(addr).is_err());
    let mut errors = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut errors)
        .unwrap();
    assert!(!format!("{line}{reply}{errors}").contains("test-key-must-not-appear-in-output"));
}
#[test]
fn executable_rejects_nonprivate_or_symlinked_config_before_listening() {
    let directory = tempfile::tempdir().unwrap();
    let path = config(directory.path());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_coglet-mcp-gateway"))
        .arg(&path)
        .env_clear()
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let link = directory.path().join("symlink.json");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_coglet-mcp-gateway"))
        .arg(&link)
        .env_clear()
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}
