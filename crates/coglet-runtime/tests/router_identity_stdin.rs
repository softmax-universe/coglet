//! Actual daemon ingress over inherited anonymous stdin pipes, not parser mocks.
#![cfg(all(unix, feature = "device"))]
use coglet_mock::hub::MockHub;
use coglet_proto::authority::Grant;
use iroh::SecretKey;
use serde_json::{Value, json};
use std::{
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn config(root: &Path, key: &SecretKey) -> Value {
    json!({"hub":SecretKey::from_bytes(&[71;32]).public().to_string(),
        "device":key.public().to_string(),"identity_stdin":true,
        "authority_path":root.join("authority.db"),"validator_path":root.join("no-validator"),
        "wal_root":root.join("wal"),"quarantine":root.join("quarantine"),
        "catalog":[],"grants":{},"hub_addr":"127.0.0.1:1","targets":{}})
}
fn spawn(root: &Path, config: &Value, stdin: Stdio) -> Daemon {
    let path = root.join("router.json");
    std::fs::write(&path, serde_json::to_vec(config).unwrap()).unwrap();
    Daemon(
        Command::new(env!("CARGO_BIN_EXE_cogletd"))
            .arg("--router-service")
            .arg(path)
            .env("TOKIO_WORKER_THREADS", "2")
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    )
}
fn send(child: &mut Daemon, frame: &[u8]) {
    let mut input = child.0.stdin.take().unwrap();
    // Early source rejection can legitimately close the pipe before the write.
    let _ = input.write_all(frame);
}
fn finish(mut child: Daemon) -> Output {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if child.0.try_wait().unwrap().is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "identity ingress did not fail promptly"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    use std::io::Read;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    child
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut stdout)
        .unwrap();
    child
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_end(&mut stderr)
        .unwrap();
    Output {
        status: child.0.wait().unwrap(),
        stdout,
        stderr,
    }
}
fn refused(root: &Path, output: Output, expected: &str) {
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(expected), "unexpected diagnostic: {stderr}");
    assert!(
        !root.join("authority.db").exists(),
        "identity rejection created authority"
    );
    assert!(
        !root.join("wal").exists(),
        "identity rejection created runtime state"
    );
    assert!(!root.join("quarantine").exists());
    // Deterministic fixture bytes must never appear in diagnostics or stdout.
    assert!(!stderr.contains(&"5b".repeat(32)));
    assert!(!String::from_utf8_lossy(&output.stdout).contains(&"5b".repeat(32)));
    assert!(!output.stderr.windows(32).any(|bytes| bytes == [91; 32]));
    assert!(!output.stdout.windows(32).any(|bytes| bytes == [91; 32]));
}

#[test]
fn pipe_mismatch_rejected_before_authority_creation() {
    let root = tempfile::tempdir().unwrap();
    let value = config(root.path(), &SecretKey::from_bytes(&[90; 32]));
    let mut child = spawn(root.path(), &value, Stdio::piped());
    send(&mut child, &[91; 32]);
    refused(
        root.path(),
        finish(child),
        "identity does not match pinned device",
    );
}

#[test]
fn malformed_and_oversized_pipe_frames_fail_before_authority_creation() {
    let frames = vec![
        vec![],
        vec![91; 31],
        vec![91; 33],
        vec![91; 63],
        vec![b'z'; 64],
        vec![b'a'; 65],
        vec![b'a'; 66],
        vec![b'a'; 4096],
        format!("{}\r\n", "5b".repeat(32)).into_bytes(),
        format!(" {}", "5b".repeat(32)).into_bytes(),
        format!("{}\nX", "5b".repeat(32)).into_bytes(),
    ];
    for frame in frames {
        let root = tempfile::tempdir().unwrap();
        let value = config(root.path(), &SecretKey::from_bytes(&[91; 32]));
        let mut child = spawn(root.path(), &value, Stdio::piped());
        send(&mut child, &frame);
        refused(root.path(), finish(child), "invalid identity pipe frame");
    }
}

#[test]
fn oversized_pipe_rejected_without_waiting_for_writer_eof() {
    let root = tempfile::tempdir().unwrap();
    let value = config(root.path(), &SecretKey::from_bytes(&[91; 32]));
    let mut child = spawn(root.path(), &value, Stdio::piped());
    child
        .0
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&[b'a'; 66])
        .unwrap();
    // Keep the inherited anonymous pipe's writer open while awaiting rejection.
    refused(root.path(), finish(child), "invalid identity pipe frame");
}

#[test]
fn source_combinations_are_exclusive_and_never_fall_back() {
    for (path, stdin) in [
        (None, None),
        (None, Some(false)),
        (Some(json!("missing-key")), Some(true)),
        (Some(Value::Null), Some(false)),
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut value = config(root.path(), &SecretKey::from_bytes(&[91; 32]));
        value.as_object_mut().unwrap().remove("identity_stdin");
        if let Some(path) = path {
            value["identity_path"] = path;
        }
        if let Some(stdin) = stdin {
            value["identity_stdin"] = json!(stdin);
        }
        let mut child = spawn(root.path(), &value, Stdio::piped());
        send(&mut child, &[91; 32]);
        refused(
            root.path(),
            finish(child),
            "exactly one identity source required",
        );
    }
    // A selected path retains existing private regular-file permission checks.
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("identity");
    std::fs::write(&path, [91; 32]).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let mut value = config(root.path(), &SecretKey::from_bytes(&[91; 32]));
    value["identity_path"] = json!(path);
    value.as_object_mut().unwrap().remove("identity_stdin");
    refused(
        root.path(),
        finish(spawn(root.path(), &value, Stdio::null())),
        "identity must be a private regular file",
    );
}

#[test]
fn file_null_device_tty_and_named_fifo_are_not_secret_pipes() {
    let root = tempfile::tempdir().unwrap();
    let value = config(root.path(), &SecretKey::from_bytes(&[91; 32]));
    let path = root.path().join("input");
    std::fs::write(&path, [91; 32]).unwrap();
    refused(
        root.path(),
        finish(spawn(
            root.path(),
            &value,
            Stdio::from(std::fs::File::open(path).unwrap()),
        )),
        "requires an anonymous pipe",
    );
    refused(
        root.path(),
        finish(spawn(root.path(), &value, Stdio::null())),
        "requires an anonymous pipe",
    );
    // Real pseudoterminal fd; no controlling terminal or interactive user needed.
    let (mut master, mut slave) = (-1, -1);
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    use std::os::fd::FromRawFd;
    let _master = unsafe { std::fs::File::from_raw_fd(master) };
    let slave = unsafe { std::fs::File::from_raw_fd(slave) };
    refused(
        root.path(),
        finish(spawn(root.path(), &value, Stdio::from(slave))),
        "requires an anonymous pipe",
    );
    let fifo = root.path().join("fifo");
    let name = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let fifo = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(fifo)
        .unwrap();
    refused(
        root.path(),
        finish(spawn(root.path(), &value, Stdio::from(fifo))),
        "requires an anonymous pipe",
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retained_pipe_identity_enrolls_as_pinned_device_in_all_formats() {
    tokio::time::timeout(Duration::from_secs(30), async {
        // Include raw newline bytes: raw ingress must not use line parsing.
        let key = SecretKey::from_bytes(&[10; 32]);
        for frame in [
            key.to_bytes().to_vec(),
            hex::encode(key.to_bytes()).into_bytes(),
            format!("{}\n", hex::encode(key.to_bytes())).into_bytes(),
        ] {
            let hub = MockHub::with_clock(SecretKey::generate(), Arc::new(|| Some(100)))
                .await
                .unwrap();
            let root = tempfile::tempdir().unwrap();
            let mut value = config(root.path(), &key);
            value["identity_path"] = Value::Null;
            value["hub"] = json!(hub.id().to_string());
            value["hub_addr"] = json!(hub.addr().ip_addrs().next().unwrap());
            value["invite"] = json!(
                hub.invite(
                    key.public(),
                    Duration::from_secs(60),
                    vec![Grant {
                        method: "hub.health".into(),
                        target: None,
                        expires: 1000,
                        generation: 0
                    }]
                )
                .await
                .unwrap()
            );
            let mut child = spawn(root.path(), &value, Stdio::piped());
            send(&mut child, &frame);
            let stdout = child.0.stdout.take().unwrap();
            let ready = tokio::task::spawn_blocking(move || {
                use std::io::BufRead;
                let mut line = String::new();
                std::io::BufReader::new(stdout)
                    .read_line(&mut line)
                    .unwrap();
                line
            })
            .await
            .unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&ready).unwrap(),
                json!({"device":key.public().to_string(),"hub":hub.id().to_string()})
            );
            assert!(hub.session(key.public()).await.is_some());
            assert!(child.0.try_wait().unwrap().is_none());
            assert!(root.path().join("authority.db").exists());
            assert!(
                !root.path().join("identity").exists(),
                "pipe identity persisted as file"
            );
            drop(child);
            // Each format uses the same retained device identity on the wire.
        }
    })
    .await
    .expect("bounded encrypted enrollment proof");
}
