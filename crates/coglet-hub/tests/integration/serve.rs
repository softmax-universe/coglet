use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[test]
fn serve_starts_excludes_concurrent_identity_writers_and_stops_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let config = dir.path().join("config.json");
    std::fs::write(&config, b"{}").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let bin = env!("CARGO_BIN_EXE_coglet-hub");
    let mut server = Server(
        Command::new(bin)
            .arg("serve")
            .arg(&state)
            .arg(&config)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stdout = server.0.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send((result, line));
    });
    let (result, line) = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("server did not publish startup descriptor");
    result.unwrap();
    reader.join().unwrap();
    let info: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(info["hub"].as_str().unwrap().len(), 64);
    assert_eq!(info["invites"], serde_json::json!({}));
    let concurrent = Command::new(bin)
        .arg("identity")
        .arg(&state)
        .output()
        .unwrap();
    assert!(
        !concurrent.status.success(),
        "concurrent process acquired state while server owns it"
    );
    assert!(
        Command::new("kill")
            .args(["-INT", &server.0.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = server.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline, "SIGINT shutdown stalled");
        std::thread::sleep(Duration::from_millis(10));
    }
    let reopened = Command::new(bin)
        .arg("identity")
        .arg(&state)
        .output()
        .unwrap();
    assert!(reopened.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&reopened.stdout).unwrap()["hub"],
        info["hub"]
    );
}

fn private_config(dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let config = dir.join("config.json");
    std::fs::write(&config, b"{}").unwrap();
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();
    config
}

fn spawn_started(
    state: &std::path::Path,
    config: &std::path::Path,
    flags: &[&str],
    stdin: Stdio,
) -> Server {
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
            .arg("serve")
            .arg(state)
            .arg(config)
            .args(flags)
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let stdout = server.0.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    rx.recv_timeout(Duration::from_secs(10))
        .expect("server did not publish startup descriptor");
    server
}

fn identity_succeeds(state: &std::path::Path) -> bool {
    Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
        .arg("identity")
        .arg(state)
        .output()
        .unwrap()
        .status
        .success()
}

#[test]
fn watch_stdin_exits_cleanly_when_lifeline_closes_but_null_stdin_keeps_running() {
    // Opt-in lifeline: dropping the parent's write end releases hub.lock without a signal.
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let config = private_config(dir.path());
    let mut watched = spawn_started(&state, &config, &["--watch-stdin"], Stdio::piped());
    let lifeline = watched.0.stdin.take().unwrap();
    assert!(!identity_succeeds(&state), "hub must hold the state lock");
    let closed = Instant::now();
    drop(lifeline);
    let deadline = closed + Duration::from_secs(2);
    loop {
        if let Some(status) = watched.0.try_wait().unwrap() {
            assert!(status.success(), "stdin EOF must shut down gracefully");
            break;
        }
        assert!(Instant::now() < deadline, "stdin EOF shutdown stalled");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(identity_succeeds(&state), "hub.lock must be released");

    // Without the flag, an immediately-EOF stdin must not stop a standalone hub.
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let config = private_config(dir.path());
    let mut standalone = spawn_started(&state, &config, &[], Stdio::null());
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        standalone.0.try_wait().unwrap().is_none(),
        "standalone hub exited on null stdin"
    );
    assert!(
        Command::new("kill")
            .args(["-TERM", &standalone.0.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = standalone.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline, "SIGTERM shutdown stalled");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn serve_rejects_unknown_and_duplicate_tail_flags() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let config = private_config(dir.path());
    for flags in [
        vec!["--bogus"],
        vec!["--watch-stdin", "--watch-stdin"],
        vec!["--secret-fd", "9", "--secret-fd", "9"],
        vec!["--secret-fd"],
        vec!["--secret-fd", "x"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
            .arg("serve")
            .arg(&state)
            .arg(&config)
            .args(&flags)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!out.status.success(), "accepted {flags:?}");
    }
}
