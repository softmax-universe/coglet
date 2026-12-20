//! Source-severance regression at the public fixture Engine seam, like
//! crash_boundary_injection. This qualifies recorded cold-path replay, not a
//! native Wasm migration or CAOS deployment. Only portable JSON crosses into a
//! fresh process; no Runtime, Engine, file descriptor or socket is inherited.
use coglet_runtime::{Engine, EngineReport, MockEngine, Runtime, StepHost};
use serde_json::{Value, json};
use std::{
    fs,
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn sends() -> Vec<Value> {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "async-llm-two-wakes")
        .unwrap()["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s.get("send").cloned())
        .collect()
}

// The fixture program is pinned independently of the journal's output files.
// Replies arrive through recorded boundary inputs, never a live LLM callback.
struct Program {
    scripts: Vec<Value>,
    required: Option<(String, SocketAddr)>,
    calls: usize,
}

#[derive(Debug, PartialEq)]
enum SeveranceError {
    ExternalHandleRequired,
}
impl SeveranceError {
    fn failure(&self) -> Value {
        // Existing ABI error vocabulary: no new wire error or ABI revision.
        json!({"kind":"trap","error":{"code":"unavailable",
            "message":"origin external handle required","retryable":false,
            "details":{"reason":"external_handle_required"}}})
    }
}
fn origin_available(file: &str, addr: SocketAddr) -> Result<(), SeveranceError> {
    // Try BOTH paths, so a missing file cannot mask an accidentally live socket.
    let file = fs::read(file);
    let socket = TcpStream::connect_timeout(&addr, Duration::from_millis(200));
    if file.is_err() || socket.is_err() {
        Err(SeveranceError::ExternalHandleRequired)
    } else {
        Ok(())
    }
}
impl Engine for Program {
    fn execute(
        &mut self,
        inputs: &Value,
        host: &mut StepHost,
    ) -> coglet_runtime::Result<EngineReport> {
        self.calls += 1;
        if let Some((file, addr)) = &self.required {
            // A deliberately tethered guest tries a transactional mutation
            // before discovering that its required origin resources are gone.
            host.guest_write("/data/tether-canary", b"must not commit")?;
            if let Err(error) = origin_available(file, *addr) {
                return Ok(EngineReport {
                    usage: json!({"compute":1,"memory_pages":1,"wall_time_us":1,"host_bytes":0}),
                    failure: Some(error.failure()),
                });
            }
        }
        let script = self
            .scripts
            .get(inputs["step"].as_u64().unwrap() as usize)
            .ok_or("missing pinned program step")?
            .clone();
        MockEngine::new(script).execute(inputs, host)
    }
}
fn program(bundle: &Value) -> Program {
    Program {
        scripts: serde_json::from_value(bundle["scripts"].clone()).unwrap(),
        required: None,
        calls: 0,
    }
}

fn recorded_bundle() -> Value {
    let sends = sends();
    let scripts: Vec<_> = sends.iter().map(|s| s["guest_script"].clone()).collect();
    let mut engine = Program {
        scripts: scripts.clone(),
        required: None,
        calls: 0,
    };
    let mut runtime = Runtime::from_fixture(&sends[0]).unwrap();
    let mut hashes = vec![];
    for send in &sends {
        let result = runtime.step(&send["inputs"], &mut engine).unwrap();
        assert_eq!(result["journal"]["status"], "committed");
        hashes.push(result["state_hash"].clone());
    }
    assert_eq!(engine.calls, sends.len());
    assert!(
        runtime
            .records()
            .iter()
            .any(|r| !r["llm_requests"].as_array().unwrap().is_empty())
    );
    assert!(
        runtime
            .records()
            .iter()
            .any(|r| !r["boundary"].as_array().unwrap().is_empty())
    );
    json!({"setup":sends[0],"scripts":scripts,"records":runtime.records(),"hashes":hashes})
}

fn child(root: &Path, mode: &str) -> Value {
    let mut process = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "source_severance_child",
            "--nocapture",
        ])
        .env("SEVERANCE_ROOT", root)
        .env("SEVERANCE_MODE", mode)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if process.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= deadline {
            process.kill().unwrap();
            let output = process.wait_with_output().unwrap();
            panic!("severed child timed out: {output:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = process.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&fs::read(root.join("result.json")).unwrap()).unwrap()
}

#[test]
#[ignore = "fresh-process driver selected by parent tests"]
fn source_severance_child() {
    let root = std::env::var_os("SEVERANCE_ROOT").unwrap();
    let root = Path::new(&root);
    let bundle: Value =
        serde_json::from_slice(&fs::read(root.join("bundle.json")).unwrap()).unwrap();
    let file = bundle["origin_file"].as_str().unwrap();
    let addr: SocketAddr = bundle["origin_socket"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        fs::read(file).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err());
    let mut runtime = Runtime::from_fixture(&bundle["setup"]).unwrap();
    let mut engine = program(&bundle);
    let records: Vec<Value> = serde_json::from_value(bundle["records"].clone()).unwrap();
    let result = if std::env::var("SEVERANCE_MODE").unwrap() == "replay" {
        let hashes = runtime.replay(&records, &mut engine).unwrap();
        assert_eq!(json!(hashes), bundle["hashes"]);
        assert_eq!(
            engine.calls,
            records.len(),
            "replay must execute, not trust output snapshots"
        );
        // A changed guest must not pass merely because output snapshots exist.
        let mut changed = program(&bundle);
        changed.scripts[0]["writes"] = json!({"/data/tampered":"31"});
        assert!(runtime.replay(&records, &mut changed).is_err());
        json!({"hashes":hashes,"calls":engine.calls})
    } else {
        engine.required = Some((file.into(), addr));
        let aborted = runtime
            .step(&bundle["setup"]["inputs"], &mut engine)
            .unwrap();
        assert_eq!(engine.calls, 1);
        assert_eq!(aborted["journal"]["status"], "aborted");
        assert_eq!(
            aborted["journal"]["failure"],
            SeveranceError::ExternalHandleRequired.failure()
        );
        assert_eq!(
            aborted["journal"]["output_hash"],
            aborted["journal"]["input_hash"]
        );
        assert!(
            aborted["journal"]["output_files"]
                .get("/data/tether-canary")
                .is_none()
        );
        for field in ["actions", "timers", "llm_requests", "logs"] {
            assert_eq!(aborted["journal"][field], json!([]));
        }
        // The same tethered program cannot silently validate the successful trace.
        let mut replay = Runtime::from_fixture(&bundle["setup"]).unwrap();
        assert!(replay.replay(&records, &mut engine).is_err());
        aborted["journal"]["failure"].clone()
    };
    fs::write(
        root.join("result.json"),
        serde_json::to_vec(&result).unwrap(),
    )
    .unwrap();
}

fn sever_and_run(mode: &str) -> Value {
    let origin = tempfile::tempdir().unwrap();
    let file = origin.path().join("provider-handle");
    fs::write(&file, b"origin-only canary").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    assert_eq!(origin_available(file.to_str().unwrap(), addr), Ok(()));
    let mut bundle = recorded_bundle();
    if mode == "required" {
        // Positive control: this exact engine really succeeds with live origin
        // resources, so the refusal below is caused by severance, not bad input.
        let mut live = Runtime::from_fixture(&bundle["setup"]).unwrap();
        let mut tethered = program(&bundle);
        tethered.required = Some((file.to_str().unwrap().into(), addr));
        let result = live
            .step(&bundle["setup"]["inputs"], &mut tethered)
            .unwrap();
        assert_eq!(result["journal"]["status"], "committed");
        assert_eq!(
            result["journal"]["output_files"]["/data/tether-canary"],
            hex::encode(b"must not commit")
        );
    }
    bundle["origin_file"] = json!(file);
    bundle["origin_socket"] = json!(addr.to_string());
    let destination = tempfile::tempdir().unwrap();
    fs::write(
        destination.path().join("bundle.json"),
        serde_json::to_vec(&bundle).unwrap(),
    )
    .unwrap();
    // Destroy, not rename: no fallback path, open file, live runtime or listener
    // is carried into the replay child. Only the exported bundle survives.
    drop(listener);
    origin.close().unwrap();
    child(destination.path(), mode)
}

#[test]
fn severed_replay_matches_control_state_hash() {
    let result = sever_and_run("replay");
    assert!(result["calls"].as_u64().unwrap() >= 2);
    assert_eq!(
        result["hashes"].as_array().unwrap().len() as u64,
        result["calls"]
    );
}

#[test]
fn required_external_handle_fails_closed() {
    let result = sever_and_run("required");
    assert_eq!(result["error"]["code"], "unavailable");
    assert_eq!(
        result["error"]["details"]["reason"],
        "external_handle_required"
    );
    assert_eq!(result["error"]["retryable"], false);
}
