//! The shipped binary against `coglet-runtime`'s real `SurfaceListener`, with a
//! grant short enough to run out during the test.
#![cfg(unix)]
use coglet_runtime::socket::SurfaceListener;
use coglet_runtime::{RuntimeService, SurfaceBinding};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const C: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const S: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// Ends the adapter even when an assertion fails.
struct Adapter(Child);
impl Drop for Adapter {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn private(path: &Path, value: Value) {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(value.to_string().as_bytes()).unwrap();
}

fn setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut s = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    s["manifest"]["id"] = json!(C);
    s["contract_profile"] = json!("surface-0.2");
    s
}

#[test]
fn the_end_of_the_grant_is_said_once_and_not_before() {
    const GRANT: Duration = Duration::from_secs(2);
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    private(&path("pins.json"), json!({"pins": []}));
    // Nothing listens there: the test needs no MCP server.
    private(
        &path("mcp.json"),
        json!({"servers": [{"server": "s", "pins": path("pins.json"),
            "transport": {"kind": "remote_http", "url": "https://127.0.0.1:9/mcp"}}]}),
    );
    let service = RuntimeService::open_with_catalog(
        &path("state.wal"),
        &setup(),
        128,
        coglet_mcp_surface::catalog().unwrap(),
    )
    .unwrap();
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let socket = path("sock/control");
    let binding = SurfaceBinding::new(S.into(), vec![C.into()]).unwrap();
    let listener = SurfaceListener::bind(&socket, uid, binding)
        .unwrap()
        .with_service(Arc::new(Mutex::new(service)))
        .unwrap();
    let server = std::thread::spawn(move || listener.serve_one());

    let launched = Instant::now();
    let mut adapter = Adapter(
        Command::new(env!("CARGO_BIN_EXE_coglet-mcp-surface"))
            .arg("--config")
            .arg(path("mcp.json"))
            .arg("--socket")
            .arg(&socket)
            .arg("--state")
            .arg(path("surface"))
            .args(["--runtime-uid", &uid.to_string()])
            .args(["--surface", S, "--coglet", C])
            .args(["--grant-seconds", &GRANT.as_secs().to_string()])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stderr = adapter.0.stderr.take().unwrap();
    let (send, lines) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = send.send((Instant::now(), line));
        }
    });

    let mut seen = Vec::new();
    // One deadline: the adapter also logs each retry of the unreachable server.
    let until = launched + Duration::from_secs(12);
    let (at, line) = loop {
        let (at, line) = lines
            .recv_timeout(until.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| panic!("no line about the grant: {seen:#?}"));
        if line.contains("grant has ended") {
            break (at, line);
        }
        seen.push(line);
    };
    assert!(at - launched >= GRANT, "early: {:?}", at - launched);
    assert!(line.contains("--grant-seconds 2"), "{line}");
    assert!(line.contains("restart"), "{line}");

    // The link stays up, and the line is not repeated.
    std::thread::sleep(Duration::from_secs(1));
    assert!(adapter.0.try_wait().unwrap().is_none(), "adapter exited");
    assert!(!server.is_finished(), "link closed");
    drop(adapter);
    let _ = server.join().unwrap();
    assert!(lines.iter().all(|(_, l)| !l.contains("grant has ended")));
}
