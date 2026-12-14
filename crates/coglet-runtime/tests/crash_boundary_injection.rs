//! Offline process-kill proof at committed LLM-request and adapter-outcome
//! boundaries. Uses the public fixture Engine seam (not a native Wasm claim).
//! No VM snapshot, guest continuation, or harness progress file is restored.
use coglet_runtime::{
    Engine, EngineReport, RuntimeService, StepHost, SurfaceBinding, SurfaceSession, cbor,
};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

const C: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const S: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ROUNDS: u64 = 3;
fn id(n: u64) -> String {
    format!("{n:032x}")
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
    s["manifest"]["required_capabilities"] = json!(["expression.set_expression", "llm.complete"]);
    s["manifest"]["exclusive_outputs"] = json!(["display.face"]);
    s["inputs"]["grants"] = json!(["expression.set_expression", "llm.complete"]);
    s["initial_files"]["/data/count"] = json!(hex::encode(b"0"));
    s
}
fn session() -> SurfaceSession {
    let mut s = SurfaceSession::new(SurfaceBinding::new(S.into(), vec![C.into()]).unwrap());
    for (kind, body, now) in [
        (
            "hello",
            json!({"surface":S,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":id(100)}),
            10,
        ),
        (
            "capabilities",
            json!({"revision":1,"clock":1100,"entries":[{"name":"expression.control","events":[],"reads":["expression.state"],"actions":["expression.set_expression"],"exclusive":["display.face"],"schemas":{"expression.state":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/expression-state","expression.set_expression":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/set-expression"}}],"correlation_id":id(101)}),
            110,
        ),
        (
            "grants",
            json!({"epoch":1,"entries":[{"coglet":C,"operations":["expression.state","expression.set_expression"],"resources":["display.face"],"expires":1_000_000}],"correlation_id":id(102)}),
            120,
        ),
    ] {
        assert_eq!(
            s.send(&cbor(&json!({"type":kind,"body":body})).unwrap(), now),
            0
        );
    }
    s
}
fn llm(round: u64) -> Value {
    json!({"id":id(10+round),"correlation_id":id(10+round),"capability":"llm.complete","model":"fixture","input":{"prompt":format!("round {round}")}})
}
fn action(round: u64) -> Value {
    json!({"coglet":C,"id":id(20+round),"correlation_id":id(20+round),"capability":"expression.set_expression","args":{"expression":"happy","intensity":500,"duration_ms":10},"deadline":20_000})
}
// Stateless reference guest: decisions depend on persisted /data and the inbox,
// never a Rust field that could survive only in the uninterrupted control.
struct Reference;
impl Engine for Reference {
    fn execute(
        &mut self,
        _inputs: &Value,
        host: &mut StepHost,
    ) -> coglet_runtime::Result<EngineReport> {
        let count = String::from_utf8(hex::decode(&host.files.files()["/data/count"]).unwrap())
            .unwrap()
            .parse::<u64>()
            .unwrap();
        let step = count;
        if step > 0 {
            let bytes = hex::decode(&host.files.files()["/data/inbox.jsonl"]).unwrap();
            let lines: Vec<Value> = String::from_utf8(bytes)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            let event = &lines.last().unwrap()["event"];
            assert_eq!(
                event["kind"],
                if step % 2 == 1 {
                    "llm.reply"
                } else {
                    "action.outcome"
                }
            );
            if step % 2 == 1 {
                assert_eq!(
                    event["payload"]["output"]["text"],
                    format!("answer {}", step / 2)
                );
            } else {
                assert_eq!(event["payload"]["status"], "succeeded");
            }
        }
        if step < ROUNDS * 2 {
            let (op, arg) = if step.is_multiple_of(2) {
                ("llm", llm(step / 2))
            } else {
                ("emit", action(step / 2))
            };
            assert_eq!(host.import_value(op, &arg)?, 0);
        }
        host.guest_write("/data/count", (count + 1).to_string().as_bytes())?;
        Ok(EngineReport {
            usage: json!({"compute":10,"memory_pages":1,"wall_time_us":20,"host_bytes":0}),
            failure: None,
        })
    }
}
fn checkpoint(label: &str) {
    if std::env::var("CRASH_BOUNDARY").ok().as_deref() == Some(label) {
        println!("READY {label}");
        std::io::stdout().flush().unwrap();
        // Parent kills us with live RuntimeService/Store handles. No Drop/close.
        loop {
            std::thread::park();
        }
    }
}
fn append_dispatch(root: &Path, envelope: &[u8]) {
    // Observation only: never read by the driver or used to suppress a send.
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("adapter-dispatches"))
        .unwrap();
    writeln!(log, "{}", hex::encode(envelope)).unwrap();
    log.sync_all().unwrap();
}
fn drive(root: &Path) {
    let setup = setup();
    let mut runtime = RuntimeService::open(&root.join("runtime.wal"), &setup, 128).unwrap();
    let s = session();
    if runtime.records().is_empty() && runtime.queued() == 0 {
        runtime
            .enqueue(setup["inputs"]["events"][0].clone())
            .unwrap();
    }
    loop {
        let step = runtime
            .records()
            .iter()
            .filter(|r| r["status"] == "committed")
            .count() as u64;
        let segments = runtime
            .records()
            .iter()
            .filter(|r| r.get("status").is_none())
            .count() as u64;
        if step > ROUNDS * 2 {
            break;
        }
        let mut context = setup["inputs"].clone();
        context["logical_time"] = json!(1000 + step * 100);
        if segments > 0 {
            context["trace_id"] = json!(id(200 + segments));
        }
        if step % 2 == 1 && runtime.queued() == 0 {
            // Provider fixture returns only original-ID replies. Persist the
            // hub.inbox append and wake in a sealed boundary, then carry both
            // into the next trace segment before any guest execution.
            let round = step / 2;
            let before =
                runtime.records().last().unwrap()["output_files"]["/data/inbox.jsonl"].clone();
            let mut bytes = hex::decode(before.as_str().unwrap_or("")).unwrap();
            let event = json!({"source":format!("hub:{}","c".repeat(64)),"kind":"llm.reply","seq":round,"logical_time":1000+step*100,"correlation_id":id(10+round),"payload":{"request_id":id(10+round),"status":"succeeded","output":{"text":format!("answer {round}")}}});
            let message =
                json!({"id":id(30+round),"index":step-1,"sender":event["source"],"event":event});
            bytes.extend(serde_json::to_vec(&message).unwrap());
            bytes.push(b'\n');
            let change = json!({"actor":format!("hub:{}","c".repeat(64)),"target":C,"audit_id":id(30+round),"ticket":null,"method":"hub.inbox","path":"/data/inbox.jsonl","before":before,"after":hex::encode(bytes)});
            runtime
                .seal_boundary(&context["trace_id"], 1000 + step * 100, &[change])
                .unwrap();
            context["trace_id"] = json!(id(201 + segments));
            runtime.start_segment(&context["trace_id"]).unwrap();
            checkpoint(&format!("llm.reply:{round}"));
        } else if step > 0 && runtime.queued() == 0 {
            let round = step / 2 - 1;
            let a = action(round);
            let envelope = runtime
                .prepare_dispatch(&s, a["id"].as_str().unwrap(), 1000 + step * 100 - 20)
                .unwrap();
            append_dispatch(root, &envelope);
            runtime
                .record_surface_accept(
                    &s,
                    &json!({"id":a["id"],"correlation_id":a["correlation_id"],"accepted":true}),
                    1000 + step * 100 - 10,
                )
                .unwrap();
            let event = json!({"source":S,"kind":"action.outcome","seq":round+1,"logical_time":2000+step*100,"correlation_id":a["correlation_id"],"payload":{"id":a["id"],"correlation_id":a["correlation_id"],"status":"succeeded","result":{}}});
            assert!(
                runtime
                    .record_surface_outcome(&s, &event, 1000 + step * 100)
                    .unwrap()
            );
            checkpoint(&format!("action.outcome:{round}"));
        }
        let result = runtime.run_next(&context, &mut Reference).unwrap().unwrap();
        assert_eq!(result["journal"]["status"], "committed");
        if step.is_multiple_of(2) && step < ROUNDS * 2 {
            checkpoint(&format!("llm.complete:{}", step / 2));
        }
        if step > 0 && step.is_multiple_of(2) {
            checkpoint(&format!("outcome-consumed:{}", step / 2 - 1));
        }
    }
    assert_eq!(runtime.queued(), 0);
    fs::write(
        root.join("result.json"),
        serde_json::to_vec(runtime.records()).unwrap(),
    )
    .unwrap();
}
#[test]
#[ignore = "subprocess driver selected by the parent test"]
fn crash_boundary_child() {
    drive(Path::new(&std::env::var_os("CRASH_ROOT").unwrap()));
}
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl ChildGuard {
    fn wait(&mut self) -> ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "runtime child timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
fn spawn(root: &Path, boundary: &str) -> ChildGuard {
    ChildGuard(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "crash_boundary_child",
                "--ignored",
                "--nocapture",
            ])
            .env("CRASH_ROOT", root)
            .env("CRASH_BOUNDARY", boundary)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    )
}
fn finish(root: &Path) -> Value {
    let mut child = spawn(root, "");
    let status = child.wait();
    let mut output = String::new();
    child
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut output)
        .unwrap();
    assert!(status.success(), "{output}");
    serde_json::from_slice(&fs::read(root.join("result.json")).unwrap()).unwrap()
}
#[test]
fn every_committed_boundary_resumes_identically_from_journal_and_data() {
    let control = tempfile::tempdir().unwrap();
    let expected = finish(control.path());
    assert_eq!(expected.as_array().unwrap().len(), 10);
    let dispatches = fs::read_to_string(control.path().join("adapter-dispatches")).unwrap();
    assert_eq!(dispatches.lines().count(), ROUNDS as usize);
    for kind in [
        "llm.complete",
        "llm.reply",
        "action.outcome",
        "outcome-consumed",
    ] {
        for round in 0..ROUNDS {
            let dir = tempfile::tempdir().unwrap();
            let boundary = format!("{kind}:{round}");
            let mut child = spawn(dir.path(), &boundary);
            let stdout = child.0.stdout.take().unwrap();
            let (send, receive) = std::sync::mpsc::channel();
            let expected_ready = format!("READY {boundary}");
            let reader = std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    if line.unwrap() == expected_ready {
                        let _ = send.send(());
                        return;
                    }
                }
            });
            let ready = receive.recv_timeout(Duration::from_secs(30));
            child.0.kill().unwrap();
            assert!(!child.wait().success());
            reader.join().unwrap();
            ready.expect("child missed requested boundary before timeout");
            // Only the WAL (which owns the journal and /data tree) is runtime
            // recovery input. The adapter log is an independent effect oracle.
            let actual = finish(dir.path());
            assert_eq!(
                actual.as_array().unwrap().last().unwrap()["output_hash"],
                expected.as_array().unwrap().last().unwrap()["output_hash"],
                "state hash at {boundary}"
            );
            assert_eq!(
                actual, expected,
                "journal, calls, files or ordering at {boundary}"
            );
            assert_eq!(
                fs::read_to_string(dir.path().join("adapter-dispatches")).unwrap(),
                dispatches,
                "duplicate/reordered dispatch at {boundary}"
            );
        }
    }
}
