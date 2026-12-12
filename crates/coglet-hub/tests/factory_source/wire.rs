//! Source-derived Aurora fixture. No hosted observations or credentials.
use super::*;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
#[derive(Default)]
struct State {
    card: Option<Value>,
    runs: Vec<Value>,
    requests: usize,
    posts: usize,
    drop_create: bool,
}
pub(super) struct Server {
    base: String,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}
impl Server {
    pub(super) fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, t) = (state.clone(), stop.clone());
        let join = thread::spawn(move || {
            while !t.load(Ordering::SeqCst) {
                let (mut socket, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let (method, path, body) = read(&mut socket);
                let mut state = s.lock().unwrap();
                state.requests += 1;
                if method == "POST" && path == "/v1/cards" {
                    assert!(state.card.is_none(), "must not create a replacement");
                    state.posts += 1;
                    let mut card = body;
                    card["completion_outcome"] = Value::Null;
                    let budget = card["max_budget_usd"].as_f64().unwrap();
                    card["max_budget_usd"] = json!((budget * 10_000.0).round() / 10_000.0);
                    state.card = Some(card.clone());
                    if std::mem::take(&mut state.drop_create) {
                        continue;
                    }
                    reply(&mut socket, 201, &json!({"created":true,"card":card}));
                } else if method == "GET" {
                    if let Some(card) = &state.card {
                        assert_eq!(path, format!("/v1/cards/{}", card["id"].as_str().unwrap()));
                        reply(
                            &mut socket,
                            200,
                            &json!({"card":card,"runs":state.runs,"runs_complete":true,"comments":[],"events":[],"dependencies":[]}),
                        );
                    } else {
                        reply(&mut socket, 404, &json!({"detail":"not found"}));
                    }
                } else {
                    panic!("unexpected method");
                }
            }
        });
        Self {
            base,
            state,
            stop,
            join: Some(join),
        }
    }
    pub(super) fn worker(&self) -> AuroraWorker {
        AuroraWorker::authenticated(&self.base, "fixture-bearer", "fixture", "bb-cogent").unwrap()
    }
    pub(super) fn card(&self) -> Value {
        self.state.lock().unwrap().card.clone().unwrap()
    }
    pub(super) fn requests(&self) -> usize {
        self.state.lock().unwrap().requests
    }
    pub(super) fn posts(&self) -> usize {
        self.state.lock().unwrap().posts
    }
    pub(super) fn lose_create(&self) {
        self.state.lock().unwrap().drop_create = true;
    }
    pub(super) fn finish(&self, job: &WorkerJob) {
        self.finish_files(
            job,
            json!({"/code/skill.txt":hex::encode(b"synthetic fixed rule")}),
        );
    }
    pub(super) fn finish_files(&self, job: &WorkerJob, files: Value) {
        let mut s = self.state.lock().unwrap();
        let card = s.card.as_mut().unwrap();
        card["status"] = json!("done");
        card["completion_outcome"] = json!("passed");
        let run = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        s.runs = vec![
            json!({"id":run,"status":"done","outcome":"completed","ended_at":"2026-12-09T00:00:00+00:00",
            "summary":"synthetic candidate","completion":{"factory_candidate":{
            "request_sha256":job.digest(),"ticket":job.value()["ticket"],"revision":1,"target":job.value()["target"],"base":job.value()["base"],"run_id":run,
            "files":files}}}),
        ];
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.join.take().unwrap().join().unwrap();
    }
}
fn read(s: &mut TcpStream) -> (String, String, Value) {
    let mut bytes = Vec::new();
    let mut b = [0];
    while !bytes.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut b).unwrap();
        bytes.push(b[0]);
        assert!(bytes.len() < 16384);
    }
    let header = String::from_utf8(bytes).unwrap();
    let mut words = header.lines().next().unwrap().split_whitespace();
    let method = words.next().unwrap().to_string();
    let path = words.next().unwrap().to_string();
    let len = header
        .lines()
        .find_map(|l| {
            l.to_lowercase()
                .strip_prefix("content-length:")
                .map(|n| n.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    assert!(len < 400_000);
    let mut body = vec![0; len];
    s.read_exact(&mut body).unwrap();
    (
        method,
        path,
        if len == 0 {
            Value::Null
        } else {
            serde_json::from_slice(&body).unwrap()
        },
    )
}
fn reply(s: &mut TcpStream, code: u16, body: &Value) {
    let raw = serde_json::to_vec(body).unwrap();
    write!(s,"HTTP/1.1 {code} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",raw.len()).unwrap();
    s.write_all(&raw).unwrap();
}
