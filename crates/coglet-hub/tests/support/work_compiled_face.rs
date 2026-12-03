//! Real compiled Face in native cogletd, with separate speech/router listeners.
//! Executor remains a synthetic WAT guest and peer dispatch remains a fixture.
//! This is NOT Softmax.app / FastLoop / Memory / provider qualification.
use super::*;
use coglet_hub::work_service::Link;
use rusqlite::OptionalExtension;
use std::{path::Path, time::Instant};

const SPEECH: &str = "surface:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const CALL: &str = "11111111111111111111111111111111";
const TURN: &str = "22222222222222222222222222222222";
const CORR: &str = "33333333333333333333333333333333";

fn face_setup(face: &str, executor: &str) -> Value {
    let path = std::env::var_os("COGLET_FACE_WASM")
        .expect("set COGLET_FACE_WASM to qualified compiled coglets/face guest");
    let wasm = std::fs::read(path).unwrap();
    let action = json!({"capability":"intent.request"});
    let mut setup = fixture::setup(face, &wasm, &action);
    setup["manifest"]["subscriptions"] = json!([
        "speech.work_intent",
        "speech.work_done",
        "intent.report",
        "action.outcome"
    ]);
    setup["manifest"]["required_capabilities"] =
        json!(["speech.work_result", "intent.request", "intent.cancel"]);
    setup["manifest"]["exclusive_outputs"] = json!(["audio.mic", "audio.speaker"]);
    setup["manifest"]["budgets"] = json!({"compute":100_000_000,"compute_mode":"wamr-2.4.3-fast-cumulative-v1",
        "memory_pages":256,"wall_time_us":5_000_000,"max_events":16,"host_bytes":1_000_000});
    setup["initial_timers"] = json!([]);
    setup["initial_effect_ids"]["timers"] = json!([]);
    for (path, value) in [
        ("/code/face/identity.json", json!({"coglet":face})),
        (
            "/code/face/work.json",
            json!({"catalog_sha256":include_str!("../../../../spec/catalogs/intent.catalog.v1.sha256").trim(),
            "speech_source":SPEECH,"router_source":fixture::SURFACE,"executor":executor,"timeout_us":30_000_000}),
        ),
    ] {
        setup["initial_files"][path] = json!(hex::encode(serde_json::to_vec(&value).unwrap()));
    }
    setup["native_schedule"]["runtime_bytes"] = json!(33_554_432);
    setup["native_schedule"]["stack_bytes"] = json!(262_144);
    setup
}

fn recv(link: &mut Link, kind: &str) -> Value {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let m = link
            .recv(until.saturating_duration_since(Instant::now()))
            .unwrap()
            .expect("runtime reply timeout");
        if m["type"] == kind {
            return m;
        }
        assert_eq!(m["type"], "health", "unexpected frame: {m}");
    }
}
struct Speech {
    send: std::sync::mpsc::Sender<Value>,
    receive: std::sync::mpsc::Receiver<Value>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    task: Option<std::thread::JoinHandle<()>>,
}
impl Speech {
    fn new(mut link: Link) -> Self {
        let (send, commands) = std::sync::mpsc::channel::<Value>();
        let (frames, receive) = std::sync::mpsc::channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let task = std::thread::spawn(move || {
            let started = Instant::now();
            let mut last = Instant::now();
            while !flag.load(std::sync::atomic::Ordering::SeqCst) {
                let clock = || 1_000_000 + started.elapsed().as_micros() as u64;
                while let Ok(mut message) = commands.try_recv() {
                    if message["type"] == "health" {
                        message["body"]["clock"] = json!(clock());
                    }
                    link.send(&message).unwrap();
                }
                if last.elapsed() >= Duration::from_millis(250) {
                    link.send(&json!({"type":"health","body":{"state":"ready","clock":clock(),"pending":0,"correlation_id":"44".repeat(16)}})).unwrap();
                    last = Instant::now();
                }
                match link.recv(Duration::from_millis(20)) {
                    Ok(Some(frame)) => {
                        if frames.send(frame).is_err() {
                            break;
                        }
                    }
                    Ok(None) => {}
                    Err(_) if flag.load(std::sync::atomic::Ordering::SeqCst) => break,
                    Err(error) => panic!("speech fixture disconnected: {error}"),
                }
            }
        });
        Self {
            send,
            receive,
            stop,
            task: Some(task),
        }
    }
    fn send(&self, message: &Value) -> Result<(), std::sync::mpsc::SendError<Value>> {
        self.send.send(message.clone())
    }
    fn recv(&self, kind: &str) -> Value {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let frame = self
                .receive
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .expect("speech frame timeout/disconnect");
            if frame["type"] == kind
                && (kind != "health" || frame["body"]["correlation_id"] == CORR)
            {
                return frame;
            }
            assert_eq!(frame["type"], "health", "unexpected speech frame: {frame}");
        }
    }
}
impl Drop for Speech {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}
fn speech(daemon: &fixture::Daemon, face: &str) -> Speech {
    let mut link = Link::new(
        std::os::unix::net::UnixStream::connect(daemon.dir.path().join("sock/source-0")).unwrap(),
    )
    .unwrap();
    link.send(&json!({"type":"hello","body":{"surface":SPEECH,"offer":{"versions":["0.1"]},"clock":1_000_000,"correlation_id":CORR}})).unwrap();
    recv(&mut link, "hello_reply");
    link.send(&json!({"type":"capabilities","body":{"revision":1,"clock":1_000_000,"correlation_id":CORR,
        "entries":[{"name":"speech.control","events":[],"reads":[],"actions":[],"exclusive":["audio.mic","audio.speaker"],"schemas":{}},
        {"name":"speech.work","events":["speech.work_intent","speech.work_done"],"reads":[],"actions":["speech.work_result"],
        "exclusive":[],"schemas":{
            "speech.work_intent":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-intent",
            "speech.work_done":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-done",
            "speech.work_result":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-result"}}]}})).unwrap();
    link.send(&json!({"type":"grants","body":{"epoch":1,"correlation_id":CORR,"entries":[{"coglet":face,
        "operations":["speech.work_intent","speech.work_done","speech.work_result"],"resources":["audio.mic","audio.speaker"],"expires":100_000_000}]}})).unwrap();
    link.send(&json!({"type":"health","body":{"state":"ready","clock":1_000_000,"pending":0,"correlation_id":CORR}})).unwrap();
    recv(&mut link, "health");
    Speech::new(link)
}

fn admitted(db: &Path) -> Option<Value> {
    let db = rusqlite::Connection::open(db).unwrap();
    let row: Option<String> = db
        .query_row(
            "SELECT body FROM work_router_items WHERE role='origin' AND state='admitted'",
            [],
            |r| r.get(0),
        )
        .optional()
        .unwrap();
    row.map(|s| serde_json::from_str(&s).unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires native-engine cogletd and COGLET_FACE_WASM qualified compiled Face; synthetic executor"]
async fn compiled_face_work_intent_crosses_distinct_sources_and_native_peered_executor() {
    let env = Env::with_face_owner(true).await;
    let setup = face_setup(&env.face, &env.exec);
    let mut origin = fixture::Daemon::start_with_sources(&env.face, &setup, &[SPEECH]);
    let mut a = Installed::start(&env.a, WorkRole::Origin, &env.face, &origin);
    let speech = speech(&origin, &env.face);
    speech
        .send(
            &json!({"type":"event","body":{"source":SPEECH,"kind":"speech.work_intent","seq":1,
        "logical_time":1_000_000,"correlation_id":CORR,"payload":{"turn":TURN,"call":CALL,"epoch":1,
        "name":"face.ask","arguments":{"question":"synthetic question"}}}}),
        )
        .unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    let request = loop {
        if let Some(r) = admitted(&env.a.path) {
            break r;
        }
        assert!(
            Instant::now() < until,
            "compiled Face did not admit intent.request"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let id = request["request"].as_str().unwrap();
    assert_eq!(request["owner"], env.face);
    assert_eq!(request["executor"], env.exec);
    assert_eq!(request["call"], CALL);
    let complete = env.complete(&request, "succeeded");
    let completion = json!({"coglet":env.exec,"id":"93".repeat(16),"capability":"intent.complete",
        "args":complete,"deadline":50_000_000u64,"correlation_id":id});
    let exec_setup = fixture::setup(&env.exec, &fixture::guest(&completion), &completion);
    let mut executor = fixture::Daemon::start(&env.exec, &exec_setup);
    let mut b = Installed::start(&env.b, WorkRole::Executor, &env.exec, &executor);
    let live = drive::LiveDriver::new(
        Arc::new(|| WorkClock {
            unix_s: Some(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs(),
            ),
            logical_us: Some(1_000_000),
        }),
        Some(0),
        drive::LiveLimits::default(),
    )
    .unwrap();
    assert_eq!(
        live.dispatch(
            &env.a.store,
            &env.sess_a,
            WorkRole::Origin,
            id,
            MsgKind::Request
        )
        .await
        .unwrap()
        .as_deref(),
        Some("accepted")
    );
    assert_eq!(
        env.b().work_router_ingest_inbox(true).unwrap(),
        Ingested::Request(id.into())
    );
    let until = Instant::now() + Duration::from_secs(10);
    while env
        .b()
        .work_router_state(WorkRole::Executor, id)
        .unwrap()
        .as_deref()
        != Some("terminal")
    {
        assert!(Instant::now() < until, "no native completion");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        live.dispatch(
            &env.b.store,
            &env.sess_b,
            WorkRole::Executor,
            id,
            MsgKind::Report
        )
        .await
        .unwrap()
        .as_deref(),
        Some("accepted")
    );
    assert_eq!(
        env.a().work_router_ingest_inbox(true).unwrap(),
        Ingested::Report {
            request: id.into(),
            terminal: true
        }
    );
    let result = speech.recv("act");
    assert_eq!(result["body"]["action"]["capability"], "speech.work_result");
    let action = &result["body"]["action"];
    assert_eq!(action["correlation_id"], CORR);
    assert_eq!(action["args"]["call"], CALL);
    assert_eq!(action["args"]["turn"], TURN);
    assert_eq!(action["args"]["status"], "succeeded");
    // A real surface terminal receipt, not merely observing a queued guest act.
    speech.send(&json!({"type":"accept","body":{"id":action["id"],"correlation_id":CORR,"accepted":true}})).unwrap();
    speech.send(&json!({"type":"event","body":{"source":SPEECH,"kind":"action.outcome","seq":2,
        "logical_time":1_100_000,"correlation_id":CORR,"payload":{"id":action["id"],"correlation_id":CORR,"status":"succeeded","result":{}}}})).unwrap();
    speech.send(&json!({"type":"health","body":{"state":"ready","clock":1_100_000,"pending":0,"correlation_id":CORR}})).unwrap();
    speech.recv("health");
    drop(speech);
    a.stop();
    b.stop();
    origin.stop();
    executor.stop();
    let wal = coglet_runtime::DurableStore::open(&origin.dir.path().join("state.wal")).unwrap();
    let actions: Vec<_> = wal
        .records()
        .iter()
        .flat_map(|r| r["actions"].as_array().into_iter().flatten())
        .collect();
    assert_eq!(
        actions
            .iter()
            .filter(|a| a["capability"] == "intent.request")
            .count(),
        1
    );
    assert_eq!(
        actions
            .iter()
            .filter(|a| a["capability"] == "speech.work_result")
            .count(),
        1
    );
    for kind in ["speech.work_intent", "intent.report"] {
        assert!(wal.records().iter().any(|r| {
            r["status"] == "committed"
                && r["usage"]["compute"].as_u64().unwrap_or(0) > 0
                && r["events"]
                    .as_array()
                    .is_some_and(|es| es.iter().any(|e| e["kind"] == kind))
        }));
    }
    assert_eq!(wal.state().unwrap()["surface_sequences"][SPEECH][0], 2);
    assert!(
        wal.state().unwrap()["surface_sequences"][fixture::SURFACE][0]
            .as_u64()
            .unwrap()
            > 0
    );
    env.close().await;
}
