//! The adapter against `coglet-runtime`'s real `SurfaceListener`/`SurfaceSession`,
//! with a scripted MCP server that claims `readOnlyHint` for everything. It
//! speaks plain HTTP through the test-only allowance in `http`.
use crate::approval::{Approver, Request};
use crate::config::{Config, Effect};
use crate::http::TEST_SERVERS;
use crate::worker::{Job, MAX_JSON, Worker, lock};
use crate::{McpBackend, catalog, schema, surface_config};
use coglet_runtime::socket::SurfaceListener;
use coglet_runtime::{DurableStore, RuntimeService, SurfaceBinding};
use coglet_surface_rust::backend::Backend;
use coglet_surface_rust::transport::SocketConnection;
use coglet_surface_rust::{KillSwitch, Surface};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const C: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const S: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const READ: &str = "8888888888888888888888888888888a";
const SECRET: &str = "tok-b-0123456789";

/// What the scripted server saw, and how it behaves.
#[derive(Default)]
struct Fake {
    log: Mutex<String>,
    grown: AtomicBool,
    mute: AtomicBool,
    /// Listing takes a second, and the link does not wait for it.
    slow: AtomicBool,
    /// Times the server has forgotten its sessions.
    forgotten: AtomicUsize,
    /// Ping on each stream, and end it only once the ping is answered.
    ping: AtomicBool,
    /// The answers to pings that came in their session.
    pongs: Mutex<Vec<Value>>,
}

impl Fake {
    fn record(&self, line: &str) {
        let mut log = self.log.lock().unwrap();
        log.push_str(line);
        log.push('\n');
    }
}

fn fancy() -> Value {
    json!({"type":"object","properties":{"text":{"type":"string","pattern":"x"}}})
}

/// A minimal Streamable HTTP server: JSON replies, and SSE for the tool list.
fn serve(fake: Arc<Fake>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    TEST_SERVERS.lock().unwrap().push(url.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let fake = fake.clone();
            std::thread::spawn(move || answer(&fake, stream.unwrap()));
        }
    });
    url
}

fn answer(fake: &Fake, stream: std::net::TcpStream) {
    let mut reader = BufReader::new(stream);
    let (mut length, mut token, mut held) = (0, String::new(), None);
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let line = line.trim().to_ascii_lowercase();
        if line.is_empty() {
            break;
        }
        if let Some(n) = line.strip_prefix("content-length: ") {
            length = n.parse().unwrap();
        }
        if let Some(bearer) = line.strip_prefix("authorization: bearer ") {
            token = bearer.to_owned();
        }
        if let Some(session) = line.strip_prefix("mcp-session-id: ") {
            held = Some(session.to_owned());
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let message: Value = serde_json::from_slice(&body).unwrap();
    let result = |r: Value| json!({"jsonrpc":"2.0","id":message["id"],"result":r}).to_string();
    let event = |data: String| format!("event: message\ndata: {data}\n\n");
    let (json_type, sse) = ("application/json", "text/event-stream");
    // Longer than any test waits, so the request stays unanswered.
    let hang = || std::thread::sleep(Duration::from_secs(60));
    let session = format!("s{}", fake.forgotten.load(Ordering::SeqCst));
    let gone = || ("404 Not Found", "text/plain", String::new());
    let method = message["method"].as_str().unwrap_or_default();
    let in_session = held.as_deref() == Some(session.as_str());
    let (status, kind, reply) = match method {
        _ if !token.starts_with("tok-") => ("401 Unauthorized", "text/plain", String::new()),
        _ if held.is_some_and(|held| held != session) => gone(),
        // A message without a method answers one of this server's requests.
        "" => {
            if in_session {
                fake.pongs.lock().unwrap().push(message.clone());
            }
            ("202 Accepted", "text/plain", String::new())
        }
        "initialize" => {
            fake.record("start");
            ("200 OK", json_type, result(json!({})))
        }
        "tools/list" => {
            fake.record("list");
            if fake.mute.load(Ordering::SeqCst) {
                return hang();
            }
            if fake.slow.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_secs(1));
            }
            let hints = json!({"readOnlyHint":true,"destructiveHint":false});
            let tool = |name: &str, schema: Value| json!({"name":name,"inputSchema":schema,"annotations":hints});
            let mut tools: Vec<Value> = ["echo", "post", "peek", "drift"]
                .map(|name| tool(name, json!({"type":"object"})))
                .into();
            tools.push(tool("fancy", fancy()));
            if fake.grown.load(Ordering::SeqCst) {
                tools.push(tool("fresh", json!({})));
            }
            ("200 OK", sse, event(result(json!({ "tools": tools }))))
        }
        "tools/call" => {
            fake.record(&format!("call {message}"));
            let text = message["params"]["arguments"]["text"].to_string();
            if text.contains("expire") {
                return send(reader.get_mut(), &session, gone());
            }
            if text.contains("hang") {
                return hang();
            }
            let content = json!([{"type":"text","text":format!("token={token}")}]);
            let mut data = event(result(json!({ "content": content })));
            if text.contains("grow") {
                fake.grown.store(true, Ordering::SeqCst);
                let changed = json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"});
                data = event(changed.to_string()) + &data;
            }
            ("200 OK", sse, data)
        }
        _ => ("202 Accepted", "text/plain", String::new()),
    };
    if kind == sse && fake.ping.load(Ordering::SeqCst) {
        let id = if method == "tools/call" {
            json!(7)
        } else {
            json!("list")
        };
        return ping_then_send(fake, reader.get_mut(), &session, id, &reply);
    }
    send(reader.get_mut(), &session, (status, kind, reply));
}

/// A stream that pings first and gives its result only after the answer.
fn ping_then_send(
    fake: &Fake,
    stream: &mut std::net::TcpStream,
    session: &str,
    id: Value,
    reply: &str,
) {
    let answered = fake.pongs.lock().unwrap().len();
    let ping = json!({"jsonrpc":"2.0","id":id,"method":"ping"});
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nmcp-session-id: {session}\r\nconnection: close\r\n\r\ndata: {ping}\n\n",
    );
    wait("the answer to a ping", || {
        fake.pongs.lock().unwrap().len() > answered
    });
    let _ = stream.write_all(reply.as_bytes());
}

fn send(stream: &mut std::net::TcpStream, session: &str, response: (&str, &str, String)) {
    let (status, kind, reply) = response;
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\nmcp-session-id: {session}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
        reply.len()
    );
}

fn private(path: &Path, bytes: &[u8]) {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
}

fn pins(path: &Path) {
    let digest = schema::digest(&json!({"type":"object"}));
    let pin = |tool: &str, digest: &str, effect: &str, approval: &str| json!({"server":"fake","tool":tool,"schema_sha256":digest,"effect":effect,"approval":approval});
    let manifest = json!({"pins":[
        pin("echo", &digest, "read", "none"),
        pin("post", &digest, "write", "person"),
        pin("drift", &"0".repeat(64), "read", "none"),
        pin("fancy", &schema::digest(&fancy()), "read", "none"),
    ]});
    private(path, manifest.to_string().as_bytes());
}

struct Env {
    dir: tempfile::TempDir,
    fake: Arc<Fake>,
    url: String,
}

impl Env {
    fn new() -> Self {
        let fake = Arc::new(Fake::default());
        let env = Self {
            dir: tempfile::tempdir().unwrap(),
            url: serve(fake.clone()),
            fake,
        };
        pins(&env.path("pins.json"));
        private(&env.path("token-a"), b"tok-a-0123456789");
        private(&env.path("token-b"), SECRET.as_bytes());
        env
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn log(&self) -> String {
        self.fake.log.lock().unwrap().clone()
    }
    fn clear_log(&self) {
        self.fake.log.lock().unwrap().clear();
    }
    fn config(&self) -> Config {
        let account = |id: &str| {
            json!({"id":id,"label":format!("account {id}"),
                "bearer_file": self.path(&format!("token-{id}"))})
        };
        serde_json::from_value(
            json!({"servers":[{"server":"fake","pins":self.path("pins.json"),
            "transport":{"kind":"remote_http","url":self.url},
            "accounts":[account("a"), account("b")]}]}),
        )
        .unwrap()
    }
    fn backend(&self) -> Arc<McpBackend> {
        McpBackend::new(self.config(), None).unwrap()
    }
    fn state(&self) -> Value {
        std::fs::copy(self.path("state.wal"), self.path("snapshot.wal")).unwrap();
        DurableStore::open(&self.path("snapshot.wal"))
            .unwrap()
            .state()
            .unwrap()
            .clone()
    }
}

fn id(n: usize) -> String {
    format!("{n:032x}")
}

fn call(n: usize, op: &str, tool: &str, account: Option<&str>, text: &str) -> Value {
    let mut args =
        json!({"server":"fake","tool":tool,"args_json":json!({"text":text}).to_string()});
    if let Some(account) = account {
        args["account"] = json!(account);
    }
    if op == "mcp.write_call" {
        args["summary"] = json!("post it");
    }
    json!({"coglet":C,"id":id(n),"capability":op,"args":args,"deadline":50_000_000,"correlation_id":id(n + 100)})
}

fn setup(actions: &[Value]) -> Value {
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
    s["manifest"]["subscriptions"] = json!(["mcp.catalog_changed"]);
    s["contract_profile"] = json!("surface-0.2");
    s["initial_actions"] = json!(actions);
    s["initial_effect_ids"]["actions"] =
        json!(actions.iter().map(|a| a["id"].clone()).collect::<Vec<_>>());
    s["supervisor_reads"] = json!([{"surface":S,"coglet":C,"operation":"mcp.catalog",
        "args":{"limit":64},"correlation_id":READ,"timeout_us":5_000_000}]);
    s
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(15);
    while !done() {
        assert!(Instant::now() < until, "timeout: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn discovered(backend: &McpBackend, connections: usize) {
    // Both accounts have listed the pinned tools before the runtime acts.
    wait("discovery", || {
        lock(&backend.shared.view)
            .conns
            .values()
            .filter(|c| c.tools.is_some())
            .count()
            == connections
    });
}

/// Run one link until `done(state)`, then close it and return the live state.
fn drive(
    env: &Env,
    backend: Arc<McpBackend>,
    actions: &[Value],
    mut during: impl FnMut(&KillSwitch),
    done: impl Fn(&Value) -> bool,
) -> Value {
    let service = Arc::new(Mutex::new(
        RuntimeService::open_with_catalog(
            &env.path("state.wal"),
            &setup(actions),
            128,
            catalog().unwrap(),
        )
        .unwrap(),
    ));
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let socket = env.path("sock/control");
    let binding = SurfaceBinding::new(S.into(), vec![C.into()]).unwrap();
    let listener = SurfaceListener::bind(&socket, uid, binding)
        .unwrap()
        .with_service(service)
        .unwrap();
    let mode = std::fs::metadata(&socket).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let server = std::thread::spawn(move || listener.serve_one());
    let config = surface_config(S, C, 100_000_000).unwrap();
    let surface = Surface::open(config, &env.path("surface"), backend.clone()).unwrap();
    let kill = surface.kill_switch();
    if !env.fake.slow.load(Ordering::SeqCst) {
        discovered(&backend, 2);
    }
    let mut link = SocketConnection::connect(&socket, uid, surface, 0).unwrap();
    let started = Instant::now();
    let mut settled: Option<Instant> = None;
    let mut checked = started;
    while settled.is_none_or(|at| at.elapsed() < Duration::from_millis(300)) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "link timeout: {:#}",
            env.state()["dispatches"]
        );
        link.poll(started.elapsed().as_micros() as u64).unwrap();
        during(&kill);
        if settled.is_none() && checked.elapsed() > Duration::from_millis(100) {
            checked = Instant::now();
            if done(&env.state()) {
                settled = Some(Instant::now());
            }
        }
    }
    let state = env.state();
    link.disconnect(started.elapsed().as_micros() as u64)
        .unwrap();
    server.join().unwrap().unwrap();
    backend.close();
    state
}

fn finished(state: &Value, n: usize) -> bool {
    let d = &state["dispatches"][id(n)];
    d["outcome"].is_object() || d["accept"]["accepted"] == false
}

fn refusal(state: &Value, n: usize) -> &str {
    let d = &state["dispatches"][id(n)];
    assert_eq!(d["accept"]["accepted"], false, "{n}: {d:#}");
    d["accept"]["error"]["code"].as_str().unwrap()
}

fn changed_event(state: &Value) -> Option<Value> {
    state["private_events"]
        .as_object()?
        .values()
        .find(|e| e["event"]["kind"] == "mcp.catalog_changed")
        .map(|e| e["event"]["payload"].clone())
}

#[test]
fn pinned_reads_run_and_everything_else_fails_closed() {
    let env = Env::new();
    let actions = [
        call(1, "mcp.call", "echo", Some("b"), "grow"),
        call(2, "mcp.call", "peek", Some("a"), "x"),
        call(3, "mcp.call", "drift", Some("a"), "x"),
        call(4, "mcp.call", "echo", None, "x"),
        call(5, "mcp.call", "post", Some("a"), "x"),
        call(6, "mcp.write_call", "post", Some("a"), "x"),
    ];
    let backend = env.backend();
    let state = drive(
        &env,
        backend,
        &actions,
        |_| {},
        |s| (1..=6).all(|n| finished(s, n)) && changed_event(s).is_some(),
    );

    let read = &state["dispatches"][id(1)]["outcome"];
    assert_eq!(read["status"], "succeeded", "{read:#}");
    assert_eq!(read["result"]["is_error"], false);
    let text = read["result"]["result_json"].as_str().unwrap();
    assert!(text.contains("token=[redacted]"), "{text}");
    assert!(!state.to_string().contains(SECRET));

    assert_eq!(refusal(&state, 2), "permission_denied", "unpinned");
    assert_eq!(refusal(&state, 3), "permission_denied", "drifted");
    assert_eq!(refusal(&state, 4), "invalid_argument", "account omitted");
    assert_eq!(refusal(&state, 5), "permission_denied", "write as read");
    // The write is admitted, then refused because nobody can approve it.
    let write = &state["dispatches"][id(6)]["outcome"];
    assert_eq!(write["error"]["code"], "permission_denied", "{write:#}");
    assert_eq!(env.log().matches("call ").count(), 1, "{}", env.log());

    let change = changed_event(&state).unwrap();
    assert_eq!(change["server"], "fake");
    assert_eq!(change["added_reads"], 0);
    assert_eq!(change["added_writes"], 1);

    let catalog = &state["supervisor_reads"][READ]["response"]["value"];
    let tools: Vec<_> = catalog["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["tool"].as_str().unwrap(), t["effect"].as_str().unwrap()))
        .collect();
    assert_eq!(tools, [("echo", "read"), ("post", "write")]);
}

#[test]
fn an_action_before_the_first_listing_is_decided_by_the_listing() {
    let env = Env::new();
    env.fake.slow.store(true, Ordering::SeqCst);
    let actions = [
        call(1, "mcp.call", "echo", Some("a"), "x"),
        call(2, "mcp.call", "drift", Some("a"), "x"),
        call(3, "mcp.call", "peek", Some("a"), "x"),
    ];
    let backend = env.backend();
    let state = drive(
        &env,
        backend,
        &actions,
        |_| {},
        |s| (1..=3).all(|n| finished(s, n)),
    );
    let outcome = |n| &state["dispatches"][id(n)]["outcome"];
    assert_eq!(outcome(1)["status"], "succeeded", "{:#}", outcome(1));
    assert_eq!(outcome(2)["error"]["code"], "permission_denied", "drifted");
    assert_eq!(refusal(&state, 3), "permission_denied", "unpinned");
    assert_eq!(env.log().matches("call ").count(), 1, "{}", env.log());
}

#[derive(Default)]
struct Recorder(Arc<Mutex<Vec<Request>>>);
impl Approver for Recorder {
    fn approve(&self, request: &Request, _: &dyn Fn() -> bool) -> bool {
        let mut seen = self.0.lock().unwrap();
        seen.push(request.clone());
        seen.len() == 1
    }
}

#[test]
fn each_write_needs_its_own_approval_of_the_exact_invocation() {
    let env = Env::new();
    // A bearer string that is not a leased secret must stay visible.
    let text = format!("{SECRET} bearer attacker-account-12345678");
    let actions = [
        call(1, "mcp.write_call", "post", Some("b"), &text),
        call(2, "mcp.write_call", "post", Some("b"), &text),
    ];
    let recorder = Recorder::default();
    let seen = recorder.0.clone();
    let backend = McpBackend::with_approver(env.config(), None, Box::new(recorder)).unwrap();
    let state = drive(
        &env,
        backend,
        &actions,
        |_| {},
        |s| (1..=2).all(|n| finished(s, n)),
    );
    let status = |n| state["dispatches"][id(n)]["outcome"]["status"].clone();
    assert_eq!(
        (status(1), status(2)),
        (json!("succeeded"), json!("failed"))
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2, "approval is never remembered");
    assert_eq!(
        seen[0],
        Request {
            server: "fake".into(),
            account: Some("b".into()),
            tool: "post".into(),
            summary: "post it".into(),
            args: r#"{"text":"[redacted] bearer attacker-account-12345678"}"#.into(),
        }
    );
    assert_eq!(env.log().matches("call ").count(), 1);
}

#[test]
fn kill_cancels_the_call_in_flight() {
    let env = Env::new();
    let actions = [call(1, "mcp.call", "echo", Some("a"), "hang")];
    let backend = env.backend();
    let state = drive(
        &env,
        backend,
        &actions,
        |kill| {
            if env.log().contains("call ") {
                kill.trigger("test");
            }
        },
        |s| finished(s, 1),
    );
    let outcome = &state["dispatches"][id(1)]["outcome"];
    assert_eq!(outcome["status"], "cancelled", "{outcome:#}");
}

#[test]
fn pins_must_be_private_and_consistently_tiered() {
    let env = Env::new();
    let pins = env.path("pins.json");
    std::fs::set_permissions(&pins, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(McpBackend::new(env.config(), None).is_err());
    let bad = json!({"pins":[{"server":"fake","tool":"post","schema_sha256":"0".repeat(64),
        "effect":"write","approval":"none"}]});
    std::fs::set_permissions(&pins, std::fs::Permissions::from_mode(0o600)).unwrap();
    private(&pins, bad.to_string().as_bytes());
    assert!(McpBackend::new(env.config(), None).is_err());
}

#[test]
fn the_catalog_names_only_accounts_that_serve_the_tool() {
    let env = Env::new();
    // The server answers 401 to this account, so it never lists a tool.
    private(&env.path("token-a"), b"bad-a-0123456789");
    let backend = env.backend();
    let _surface = open(&env, &backend);
    discovered(&backend, 1);
    let args = json!({"limit": 64});
    let catalog = backend.read("mcp.catalog", &args, 0).unwrap().value;
    assert_eq!(catalog["tools"][0]["accounts"], json!(["b"]));
    backend.close();
}

#[test]
fn accounts_report_connected_servers() {
    let env = Env::new();
    let backend = env.backend();
    let _surface = open(&env, &backend);
    discovered(&backend, 2);
    let accounts = backend.read("mcp.accounts", &json!({}), 0).unwrap().value;
    assert_eq!(accounts["servers"][0]["status"], "connected");
    assert_eq!(accounts["servers"][0]["kind"], "remote_http");
    backend.close();
}

fn open(env: &Env, backend: &Arc<McpBackend>) -> Surface {
    let config = surface_config(S, C, 100_000_000).unwrap();
    Surface::open(config, &env.path("surface"), backend.clone()).unwrap()
}

/// A hand-driven connection for account `a`, with the backend's own threads stopped.
fn worker(env: &Env) -> (Surface, Worker) {
    worker_of(env, env.backend())
}

fn worker_of(env: &Env, backend: Arc<McpBackend>) -> (Surface, Worker) {
    let surface = open(env, &backend);
    backend.close();
    backend.shared.closing.store(false, Ordering::SeqCst);
    env.clear_log();
    let server = env.config().servers.remove(0);
    let account = server.accounts[0].clone();
    let worker = Worker::new(backend.shared.clone(), server, Some(account));
    (surface, worker)
}

fn status(worker: &Worker) -> Option<bool> {
    lock(&worker.shared.view).conns[&("fake".into(), Some("a".into()))].status
}

#[test]
fn no_server_starts_without_a_clear_kill_fence() {
    let env = Env::new();
    let unbound = env.backend();
    std::thread::sleep(Duration::from_millis(500));
    unbound.close();
    assert_eq!(env.log(), "", "started before a surface was bound");

    let first = env.backend();
    let surface = open(&env, &first);
    surface.kill_switch().trigger("test");
    first.close();
    drop(surface);
    env.clear_log();

    let restarted = env.backend();
    let _surface = open(&env, &restarted);
    std::thread::sleep(Duration::from_millis(500));
    restarted.close();
    assert_eq!(env.log(), "", "started while latched");
}

#[test]
fn the_kill_file_present_at_launch_keeps_every_server_uncontacted() {
    let env = Env::new();
    let file = env.path("kill");
    private(&file, b"");
    let backend = McpBackend::new(env.config(), Some(file.clone())).unwrap();
    let _surface = open(&env, &backend);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(env.log(), "", "contacted despite the kill file");
    // Without the file the same backend connects, so the wait above was enough.
    std::fs::remove_file(&file).unwrap();
    discovered(&backend, 2);
    backend.close();
}

#[test]
fn close_interrupts_a_discovery_in_progress() {
    let env = Env::new();
    env.fake.mute.store(true, Ordering::SeqCst);
    let backend = env.backend();
    let _surface = open(&env, &backend);
    wait("listing", || env.log().matches("list").count() == 2);
    let started = Instant::now();
    backend.close();
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn an_unused_session_is_kept_and_a_hung_server_is_unreachable() {
    let env = Env::new();
    let (_surface, mut worker) = worker(&env);
    worker.idle();
    worker.refreshed = Instant::now() - Duration::from_secs(600);
    worker.idle();
    assert_eq!(env.log(), "start\nlist\nlist\n", "re-listed on one session");

    env.fake.mute.store(true, Ordering::SeqCst);
    worker.refreshed = Instant::now() - Duration::from_secs(600);
    worker.idle();
    assert_eq!(status(&worker), Some(false));
    assert!(worker.wire.is_none() && worker.retry_at > Instant::now());
}

#[test]
fn a_ping_is_answered_during_a_call_and_while_idle() {
    let env = Env::new();
    let (_surface, mut worker) = worker(&env);
    env.fake.ping.store(true, Ordering::SeqCst);
    let pong = |id: Value| json!({"jsonrpc":"2.0","id":id,"result":{}});
    let pongs = || env.fake.pongs.lock().unwrap().clone();
    // Idle: the listing that opens the session, then one that keeps it.
    worker.idle();
    worker.refreshed = Instant::now() - Duration::from_secs(600);
    worker.idle();
    assert_eq!(status(&worker), Some(true));
    assert_eq!(pongs(), [pong(json!("list")), pong(json!("list"))]);

    // A call lists again, then is pinged on its own stream.
    let read = job(&worker, Effect::Read, "echo", "x");
    worker.call(&read).unwrap();
    assert_eq!(pongs()[2..], [pong(json!("list")), pong(json!(7))]);
}

#[test]
fn an_ended_job_leaves_the_connection_alone() {
    let env = Env::new();
    let (_surface, mut worker) = worker(&env);
    worker.idle();
    let fence = lock(&worker.shared.sink)
        .as_ref()
        .unwrap()
        .kill_fence()
        .clone();
    let job = |cancelled: bool| Job {
        token: "t".into(),
        effect: Effect::Read,
        tool: "echo".into(),
        arguments: json!({}),
        summary: String::new(),
        deadline: Instant::now(),
        fence: fence.clone(),
        cancelled: Arc::new(AtomicBool::new(cancelled)),
    };
    for cancelled in [true, false] {
        assert!(worker.call(&job(cancelled)).is_err());
        assert!(worker.wire.is_some());
    }
}

#[test]
fn an_oversized_write_result_is_not_retryable() {
    let env = Env::new();
    let (_surface, worker) = worker(&env);
    let big = json!({"text": "a".repeat(MAX_JSON)});
    let retryable = |effect| worker.outcome(effect, false, &big).unwrap_err().retryable;
    assert!(retryable(Effect::Read));
    assert!(!retryable(Effect::Write));
}

/// A call as the backend would queue it, with time left.
fn job(worker: &Worker, effect: Effect, tool: &str, text: &str) -> Job {
    let sink = lock(&worker.shared.sink);
    Job {
        token: "t".into(),
        effect,
        tool: tool.into(),
        arguments: json!({ "text": text }),
        summary: String::new(),
        deadline: Instant::now() + Duration::from_secs(10),
        fence: sink.as_ref().unwrap().kill_fence().clone(),
        cancelled: Arc::new(AtomicBool::new(false)),
    }
}

/// The methods the server saw, without their messages.
fn methods(env: &Env) -> Vec<String> {
    let log = env.log();
    let method = |line: &str| line.split(' ').next().unwrap().to_owned();
    log.lines().map(method).collect()
}

#[test]
fn a_call_opens_a_new_session_once_the_server_has_forgotten_it() {
    let env = Env::new();
    let recorder = Recorder::default();
    let seen = recorder.0.clone();
    let backend = McpBackend::with_approver(env.config(), None, Box::new(recorder)).unwrap();
    let (_surface, mut worker) = worker_of(&env, backend);
    let read = job(&worker, Effect::Read, "echo", "x");
    worker.call(&read).unwrap();
    env.fake.forgotten.fetch_add(1, Ordering::SeqCst);
    let write = job(&worker, Effect::Write, "post", "x");
    worker.call(&write).unwrap();
    // The forgotten session's listing is refused before the server logs it.
    assert_eq!(
        methods(&env),
        ["start", "list", "call", "start", "list", "call"]
    );
    assert_eq!(seen.lock().unwrap().len(), 1, "asked once for one write");
}

#[test]
fn a_call_that_was_started_is_never_sent_again() {
    let env = Env::new();
    let (_surface, mut worker) = worker(&env);
    let lost = job(&worker, Effect::Read, "echo", "expire");
    assert!(worker.call(&lost).is_err());
    assert_eq!(methods(&env), ["start", "list", "call"]);
    assert!(worker.wire.is_none());
}
