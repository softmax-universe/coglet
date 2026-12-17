//! Source-derived Aurora contract fixture, not hosted-worker qualification.
//! Pinned public endpoints/shapes: daveey-hermes-control-plane@46e64b4864f237af6e78acc3f45102986b72ff08
//! routes/_cards_{schemas,mutations,queries}.py and _leases_lifecycle.py.
use coglet_factory_host::{AdapterError, AuroraWorker, SignedSourceJob, WorkerJob, WorkerStatus};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
const RUN: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
fn job() -> WorkerJob {
    WorkerJob::from_admitted(json!({"ticket":"11".repeat(16),"revision":1,"target":format!("coglet:{}", "22".repeat(32)),"base":"33".repeat(32),
        "source":{"repo":"public:synthetic","revision":"44".repeat(32)},"goal":"fix a synthetic source bug","acceptance":["named regression passes"],"edit_paths":["src","manifest.json"],"admitted_unix_ms":100,"deadline_unix_ms":100_000,"spend_microunits":1_000_000,"currency":"USD"})).unwrap()
}
#[test]
fn aurora_admission_guards_all_run_in_order_and_preserve_first_rejection() {
    let s = Server::new();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let first_calls = calls.clone();
    let deny = s.worker().with_admission_guard(Arc::new(move || {
        first_calls.lock().unwrap().push("first");
        Err(AdapterError::Conflict("original rejection".into()))
    }));
    let second_calls = calls.clone();
    let composed = deny.with_admission_guard(Arc::new(move || {
        second_calls.lock().unwrap().push("second");
        Err(AdapterError::Conflict("later rejection".into()))
    }));
    let third_calls = calls.clone();
    let composed = composed.with_admission_guard(Arc::new(move || {
        third_calls.lock().unwrap().push("third");
        Ok(())
    }));
    assert_eq!(
        composed.submit(&job(), || 100),
        Err(AdapterError::Conflict("original rejection".into()))
    );
    assert_eq!(*calls.lock().unwrap(), ["first", "second", "third"]);
    assert!(s.state.lock().unwrap().requests.is_empty());
}
#[test]
fn aurora_admission_guard_fences_get_404_reply() {
    use std::sync::atomic::AtomicUsize;
    let s = Server::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let worker = s.worker().with_admission_guard(Arc::new(move || {
        if counted.fetch_add(1, Ordering::SeqCst) == 0 {
            Ok(())
        } else {
            Err(AdapterError::Conflict(
                "revoked during absence reply".into(),
            ))
        }
    }));
    assert_eq!(
        worker.submit(&job(), || 100),
        Err(AdapterError::Conflict(
            "revoked during absence reply".into()
        ))
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let state = s.state.lock().unwrap();
    assert_eq!(state.requests.len(), 1);
    assert_eq!(state.requests[0].0, "GET");
    assert!(state.card.is_none());
}
#[test]
fn aurora_admission_guard_fences_post_after_successful_get_404_guards() {
    use std::sync::atomic::AtomicUsize;
    let s = Server::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let worker = s.worker().with_admission_guard(Arc::new(move || {
        // Both GET fences pass; only the pre-POST fence rejects.
        if counted.fetch_add(1, Ordering::SeqCst) < 2 {
            Ok(())
        } else {
            Err(AdapterError::Conflict("revoked before create".into()))
        }
    }));
    assert_eq!(
        worker.submit(&job(), || 100),
        Err(AdapterError::Conflict("revoked before create".into()))
    );
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    let state = s.state.lock().unwrap();
    assert_eq!(state.requests.len(), 1);
    assert_eq!(state.requests[0].0, "GET");
    assert!(state.card.is_none());
}
#[test]
fn aurora_admission_guard_fences_candidate_reply() {
    use std::sync::atomic::AtomicUsize;
    let s = Server::new();
    let j = job();
    s.worker().submit(&j, || 100).unwrap();
    s.finish(&j);
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let worker = s.worker().with_admission_guard(Arc::new(move || {
        if counted.fetch_add(1, Ordering::SeqCst) == 0 {
            Ok(())
        } else {
            Err(AdapterError::Conflict("revoked during reply".into()))
        }
    }));
    assert!(
        worker.poll(&j, || 200).is_err(),
        "a genuine candidate cannot escape a failed post-reply fence"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
#[derive(Default)]
struct State {
    exchange_active: Option<Arc<AtomicBool>>,
    card: Option<Value>,
    runs: Vec<Value>,
    requests: Vec<(String, String, Value)>,
    drop_create: bool,
    code: Option<u16>,
    complete: bool,
}
struct Server {
    base: String,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            complete: true,
            ..State::default()
        }));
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
                let (method, path, body) = request(&mut socket);
                let mut state = s.lock().unwrap();
                if let Some(active) = &state.exchange_active {
                    assert!(
                        active.load(Ordering::SeqCst),
                        "transport outside exchange fence"
                    );
                }
                state
                    .requests
                    .push((method.clone(), path.clone(), body.clone()));
                if let Some(code) = state.code {
                    reply(&mut socket, code, &json!({"detail":"synthetic refusal"}));
                    continue;
                }
                if method == "POST" && path == "/v1/cards" {
                    assert!(
                        state.card.is_none(),
                        "adapter must reconcile, not POST again"
                    );
                    let mut card = body;
                    // PostgreSQL NUMERIC(12, 4), not an unrounded JSON echo.
                    let budget = card["max_budget_usd"].as_f64().unwrap();
                    card["max_budget_usd"] = json!((budget * 10_000.0).round() / 10_000.0);
                    card["completion_outcome"] = Value::Null;
                    state.card = Some(card.clone());
                    if std::mem::take(&mut state.drop_create) {
                        continue;
                    }
                    reply(&mut socket, 201, &json!({"created":true,"card":card}));
                } else if method == "GET" && path.starts_with("/v1/cards/t_") {
                    match &state.card {
                        Some(c) if path == format!("/v1/cards/{}", c["id"].as_str().unwrap()) => {
                            reply(
                                &mut socket,
                                200,
                                &json!({"card":c,"runs":state.runs,"runs_complete":state.complete,"comments":[],"events":[],"dependencies":[]}),
                            )
                        }
                        _ => reply(&mut socket, 404, &json!({"detail":"Card not found"})),
                    }
                } else {
                    panic!("unexpected worker-transport operation {method} {path}");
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
    fn worker(&self) -> AuroraWorker {
        AuroraWorker::authenticated(
            &self.base,
            "synthetic-bearer",
            "fixture",
            "fixture-source-worker",
        )
        .unwrap()
    }
    fn finish(&self, job: &WorkerJob) {
        let mut s = self.state.lock().unwrap();
        s.card.as_mut().unwrap()["status"] = json!("done");
        s.card.as_mut().unwrap()["completion_outcome"] = json!("passed");
        s.runs = vec![
            json!({"id":RUN,"status":"done","outcome":"completed","ended_at":"2026-12-08T00:00:00+00:00",
            "summary":"synthetic source candidate","completion":{"factory_candidate":{
                "request_sha256":job.digest(),"ticket":job.value()["ticket"],"revision":1,"target":job.value()["target"],"base":job.value()["base"],"run_id":RUN,
                "files":{"/code/src/lib.rs":"666978","/code/src/old.rs":null}}}}),
        ];
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.join.take().unwrap().join().unwrap();
    }
}
fn request(socket: &mut TcpStream) -> (String, String, Value) {
    let mut bytes = Vec::new();
    let mut b = [0u8; 1];
    while !bytes.ends_with(b"\r\n\r\n") {
        socket.read_exact(&mut b).unwrap();
        bytes.push(b[0]);
        assert!(bytes.len() < 16_384);
    }
    let header = String::from_utf8(bytes).unwrap();
    assert!(
        header
            .to_lowercase()
            .contains("authorization: bearer synthetic-bearer")
    );
    let mut first = header.lines().next().unwrap().split_whitespace();
    let method = first.next().unwrap().into();
    let path = first.next().unwrap().into();
    let length = header
        .lines()
        .find_map(|l| {
            l.to_lowercase()
                .strip_prefix("content-length:")
                .map(|n| n.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    assert!(length < 400_000);
    let mut raw = vec![0; length];
    socket.read_exact(&mut raw).unwrap();
    (
        method,
        path,
        if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap()
        },
    )
}
fn reply(socket: &mut TcpStream, code: u16, body: &Value) {
    let raw = serde_json::to_vec(body).unwrap();
    write!(socket,"HTTP/1.1 {code} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",raw.len()).unwrap();
    socket.write_all(&raw).unwrap();
}
#[test]
fn aurora_worker_exchange_fence_lives_through_http_and_drops_before_observation() {
    struct Held(Arc<AtomicBool>);
    impl Drop for Held {
        fn drop(&mut self) {
            assert!(self.0.swap(false, Ordering::SeqCst));
        }
    }
    let s = Server::new();
    let j = job();
    let active = Arc::new(AtomicBool::new(false));
    s.state.lock().unwrap().exchange_active = Some(active.clone());
    let scoped = active.clone();
    let observed = active.clone();
    let worker = s
        .worker()
        .with_exchange_fence(Arc::new(move || {
            assert!(!scoped.swap(true, Ordering::SeqCst));
            Ok(Box::new(Held(scoped.clone())))
        }))
        .with_admission_guard(Arc::new(move || {
            assert!(
                !observed.load(Ordering::SeqCst),
                "observation while writer retained"
            );
            Ok(())
        }));
    s.state.lock().unwrap().drop_create = true;
    assert_eq!(worker.submit(&j, || 100), Err(AdapterError::Uncertain));
    assert!(!active.load(Ordering::SeqCst));
    worker.submit(&j, || 200).unwrap();
    s.finish(&j);
    assert!(matches!(
        worker.poll(&j, || 300).unwrap(),
        WorkerStatus::Candidate(_)
    ));
    let before = s.state.lock().unwrap().requests.len();
    let denied = s
        .worker()
        .with_exchange_fence(Arc::new(|| Err(AdapterError::Conflict("revoked".into()))));
    assert!(denied.poll(&j, || 300).is_err());
    assert_eq!(
        s.state.lock().unwrap().requests.len(),
        before,
        "no HTTP after scope refusal"
    );
}
#[test]
fn aurora_worker_create_reopen_poll_returns_only_scoped_source_candidate() {
    let s = Server::new();
    let j = job();
    s.worker().submit(&j, || 100).unwrap();
    assert_eq!(s.worker().poll(&j, || 200).unwrap(), WorkerStatus::Pending);
    s.finish(&j);
    let WorkerStatus::Candidate(c) = s.worker().poll(&j, || 300).unwrap() else {
        panic!("no candidate")
    };
    assert_eq!(c.run_id, RUN);
    assert_eq!(c.files["/code/src/lib.rs"], Some(b"fix".to_vec()));
    assert_eq!(c.files["/code/src/old.rs"], None);
    s.worker().submit(&j, || 400).unwrap();
    let state = s.state.lock().unwrap();
    let creates: Vec<_> = state.requests.iter().filter(|r| r.0 == "POST").collect();
    assert_eq!(creates.len(), 1);
    let p = &creates[0].2;
    assert_eq!(p["max_runs"], 1);
    assert_eq!(p["max_retries"], 0);
    assert_eq!(p["max_runtime_seconds"], 99);
    for key in ["model_override", "provider_override", "model_tier"] {
        assert!(p[key].is_null());
    }
    assert_eq!(p["max_budget_usd"], 1.0);
    assert_eq!(p["workspace_kind"], "scratch");
}
#[test]
fn aurora_worker_lost_create_reply_recovers_original_without_second_post() {
    use std::sync::atomic::AtomicUsize;
    let s = Server::new();
    let j = job();
    s.state.lock().unwrap().drop_create = true;
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let worker = s.worker().with_admission_guard(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    assert_eq!(worker.submit(&j, || 100), Err(AdapterError::Uncertain));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        4,
        "GET pre/post and POST pre/post must run, even when the POST reply is lost"
    );
    {
        let state = s.state.lock().unwrap();
        assert_eq!(state.requests.len(), 2);
        assert_eq!(state.requests[0].0, "GET");
        assert_eq!(state.requests[1].0, "POST");
        assert!(state.card.is_some());
    }
    s.finish(&j);
    s.worker().submit(&j, || 200).unwrap();
    assert!(matches!(
        s.worker().poll(&j, || 200).unwrap(),
        WorkerStatus::Candidate(_)
    ));
    assert_eq!(
        s.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|r| r.0 == "POST")
            .count(),
        1
    );
}
#[test]
fn aurora_worker_refuses_changed_binding_and_never_uses_sibling_success() {
    let s = Server::new();
    let j = job();
    s.worker().submit(&j, || 100).unwrap();
    s.finish(&j);
    let original = s.state.lock().unwrap().card.clone().unwrap();
    for key in [
        "body",
        "idempotency_key",
        "assignee",
        "lane",
        "model_override",
        "max_runs",
        "max_retries",
        "max_budget_usd",
        "max_runtime_seconds",
    ] {
        s.state.lock().unwrap().card.as_mut().unwrap()[key] = json!("foreign");
        assert!(s.worker().poll(&j, || 200).is_err(), "{key}");
        s.state.lock().unwrap().card = Some(original.clone());
    }
    s.state.lock().unwrap().complete = false;
    assert_eq!(s.worker().poll(&j, || 200), Err(AdapterError::Uncertain));
    s.state.lock().unwrap().complete = true;
    let run = s.state.lock().unwrap().runs[0].clone();
    s.state.lock().unwrap().runs.push(run);
    assert!(s.worker().poll(&j, || 200).is_err());
}
#[test]
fn aurora_worker_attempt_result_mutations_are_not_candidates() {
    let s = Server::new();
    let j = job();
    s.worker().submit(&j, || 100).unwrap();
    s.finish(&j);
    let run = s.state.lock().unwrap().runs[0].clone();
    for key in [
        "ticket",
        "revision",
        "target",
        "base",
        "request_sha256",
        "run_id",
        "files",
        "extra",
    ] {
        s.state.lock().unwrap().runs[0]["completion"]["factory_candidate"][key] = json!("foreign");
        assert!(s.worker().poll(&j, || 200).is_err(), "{key}");
        s.state.lock().unwrap().runs[0] = run.clone();
    }
    s.state.lock().unwrap().runs[0]["status"] = json!("failed");
    assert_eq!(s.worker().poll(&j, || 200).unwrap(), WorkerStatus::Failed);
    s.state.lock().unwrap().runs[0] = run.clone();
    s.state.lock().unwrap().card.as_mut().unwrap()["completion_outcome"] = json!("failed");
    assert_eq!(s.worker().poll(&j, || 200).unwrap(), WorkerStatus::Failed);
}
#[test]
fn aurora_worker_patch_path_and_size_limits_are_checked_before_return() {
    let s = Server::new();
    let j = job();
    s.worker().submit(&j, || 100).unwrap();
    s.finish(&j);
    let original = s.state.lock().unwrap().runs[0].clone();
    for key in [
        "/data/private",
        "/code/src2/foreign",
        "/code/src/../escape",
        "/code//src/a",
        "/code/src/a/",
        "/code/src/./a",
        "/code/src/a\\b",
        "/code/src/é",
    ] {
        s.state.lock().unwrap().runs[0]["completion"]["factory_candidate"]["files"] =
            json!({key:"00"});
        assert!(s.worker().poll(&j, || 200).is_err(), "{key}");
    }
    for patch in [
        json!({"/code/src/a":"AA"}),
        json!({"/code/src/a":"0"}),
        json!({"/code/src/a":"g0"}),
        json!({"/code/src/a":42}),
        json!({"/code/src/a":"00","/code/src/a/b":"00"}),
        json!({}),
    ] {
        s.state.lock().unwrap().runs[0]["completion"]["factory_candidate"]["files"] = patch;
        assert!(s.worker().poll(&j, || 200).is_err());
    }
    // One-file positive boundary and two individually bounded files over aggregate.
    s.state.lock().unwrap().runs[0]["completion"]["factory_candidate"]["files"] =
        json!({"/code/src/a":"00".repeat(65_536)});
    assert!(matches!(
        s.worker().poll(&j, || 200).unwrap(),
        WorkerStatus::Candidate(_)
    ));
    s.state.lock().unwrap().runs[0]["completion"]["factory_candidate"]["files"] =
        json!({"/code/src/a":"00".repeat(32_768),"/code/src/b":"00".repeat(32_769)});
    assert!(s.worker().poll(&j, || 200).is_err());
    let many: serde_json::Map<String, Value> = (0..33)
        .map(|i| (format!("/code/src/{i}"), Value::Null))
        .collect();
    s.state.lock().unwrap().runs[0]["completion"]["factory_candidate"]["files"] =
        Value::Object(many);
    assert!(s.worker().poll(&j, || 200).is_err());
    s.state.lock().unwrap().runs[0] = original;
    assert!(matches!(
        s.worker().poll(&j, || 200).unwrap(),
        WorkerStatus::Candidate(_)
    ));
}
#[test]
fn aurora_worker_expiry_including_reply_latency_never_renews_or_certifies_stop() {
    let s = Server::new();
    let j = job();
    assert!(s.worker().submit(&j, || 100_000).is_err());
    assert!(s.state.lock().unwrap().requests.is_empty());
    s.worker().submit(&j, || 100).unwrap();
    s.finish(&j);
    assert_eq!(
        s.worker().poll(&j, || 100_000).unwrap(),
        WorkerStatus::Expired
    );
    let n = std::cell::Cell::new(0);
    let clock = || {
        n.set(n.get() + 1);
        if n.get() == 1 { 200 } else { 100_000 }
    };
    assert_eq!(s.worker().poll(&j, clock).unwrap(), WorkerStatus::Expired);
    assert_eq!(
        s.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|r| r.0 == "POST")
            .count(),
        1
    );
}
#[test]
fn aurora_worker_auth_refusal_is_uncertainty_not_worker_failure_or_absence() {
    let s = Server::new();
    let j = job();
    for status in [301, 401, 403, 409, 429, 500] {
        s.state.lock().unwrap().code = Some(status);
        assert_eq!(s.worker().submit(&j, || 100), Err(AdapterError::Uncertain));
    }
    assert!(
        s.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .all(|r| r.0 == "GET")
    );
}
#[test]
fn aurora_worker_budget_must_be_exactly_representable_by_cp_numeric() {
    for spend in [
        0,
        1,
        49,
        50,
        99,
        101,
        149,
        150,
        199,
        1_000_001,
        1_000_000_001,
    ] {
        let mut v = job().value().clone();
        v["spend_microunits"] = json!(spend);
        assert!(WorkerJob::from_admitted(v).is_err(), "{spend}");
    }
    for spend in [100, 200, 999_900, 1_000_000, 1_000_000_000] {
        let mut v = job().value().clone();
        v["spend_microunits"] = json!(spend);
        let j = WorkerJob::from_admitted(v).unwrap();
        let s = Server::new();
        s.worker().submit(&j, || 100).unwrap();
        s.finish(&j);
        assert!(matches!(
            s.worker().poll(&j, || 200).unwrap(),
            WorkerStatus::Candidate(_)
        ));
        assert_eq!(
            s.state.lock().unwrap().card.as_ref().unwrap()["max_budget_usd"],
            json!(spend as f64 / 1_000_000.0)
        );
    }
}
#[test]
fn aurora_worker_rejects_non_cp_completion_wrapper() {
    let s = Server::new();
    let j = job();
    s.worker().submit(&j, || 100).unwrap();
    s.finish(&j);
    let mut state = s.state.lock().unwrap();
    let completion = state.runs[0]["completion"].clone();
    state.runs[0]["completion"] = json!({"metadata": completion});
    drop(state);
    assert!(s.worker().poll(&j, || 200).is_err());
}
#[test]
fn permanent_invalid_inputs_are_distinct_from_state_conflicts() {
    assert!(matches!(
        WorkerJob::from_admitted(json!({})),
        Err(AdapterError::Invalid(_))
    ));
    assert!(matches!(
        AuroraWorker::authenticated("http://example.org", "x", "fixture", "worker"),
        Err(AdapterError::Invalid(_))
    ));
    let source = source_job();
    assert!(matches!(
        SignedSourceJob::verify(source.job().clone(), json!({}), &source_key()),
        Err(AdapterError::Invalid(_))
    ));
    let mut envelope = source.envelope().clone();
    envelope["signature"] = json!("00".repeat(64));
    assert!(matches!(
        SignedSourceJob::verify(source.job().clone(), envelope, &source_key()),
        Err(AdapterError::Invalid(_))
    ));
    let server = Server::new();
    assert!(matches!(
        server.worker().submit_source(&source, || 100),
        Err(AdapterError::Invalid(_))
    ));
    assert!(server.state.lock().unwrap().requests.is_empty());
    let j = job();
    assert!(matches!(
        server.worker().submit(&j, || 100_000),
        Err(AdapterError::Conflict(_))
    ));
    server.worker().submit(&j, || 100).unwrap();
    server.finish(&j);
    server.state.lock().unwrap().runs[0]["completion"]["factory_candidate"]["files"] =
        json!({"/data/private":"00"});
    assert!(matches!(
        server.worker().poll(&j, || 200),
        Err(AdapterError::Invalid(_))
    ));
    server.state.lock().unwrap().card.as_mut().unwrap()["body"] = json!("changed");
    assert!(matches!(
        server.worker().poll(&j, || 200),
        Err(AdapterError::Conflict(_))
    ));
}

#[test]
fn aurora_worker_closed_request_and_configuration_boundaries() {
    let j = job();
    let mut v = j.value().clone();
    v["currency"] = json!("EUR");
    assert!(WorkerJob::from_admitted(v).is_err());
    let mut v = j.value().clone();
    v["admitted_unix_ms"] = json!(100_000);
    assert!(WorkerJob::from_admitted(v).is_err());
    for key in ["model", "provider", "board", "context", "manage_write"] {
        let mut v = j.value().clone();
        v[key] = json!("forbidden");
        assert!(WorkerJob::from_admitted(v).is_err(), "{key}");
    }
    for key in ["revision", "deadline_unix_ms", "spend_microunits"] {
        for bad in [json!(0), json!(true), json!(1.1), json!(-1)] {
            let mut v = j.value().clone();
            v[key] = bad;
            assert!(WorkerJob::from_admitted(v).is_err());
        }
    }
    for p in ["/data", "../src", "src/../a", "src/", "src//a", "C:/x"] {
        let mut v = j.value().clone();
        v["edit_paths"] = json!([p]);
        assert!(WorkerJob::from_admitted(v).is_err());
    }
    for url in [
        "http://example.org",
        "https://user:pw@example.org",
        "https://example.org/?token=x",
        "https://example.org/#x",
        "https://example.org/v1",
    ] {
        assert!(AuroraWorker::authenticated(url, "x", "fixture", "worker").is_err());
    }
    assert!(AuroraWorker::authenticated("https://example.org", "", "fixture", "worker").is_err());
    assert!(
        AuroraWorker::authenticated("https://example.org", "x", "../fixture", "worker").is_err()
    );
}

// Python fixture was signed and accepted by the actual daemon's
// authenticated_packet at 064c07c7, not by this Rust implementation.
fn source_fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/source_grant.json")).unwrap()
}
fn source_key() -> [u8; 32] {
    SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes()
}
fn source_job() -> SignedSourceJob {
    let f = source_fixture();
    SignedSourceJob::verify(
        WorkerJob::from_admitted(f["job"].clone()).unwrap(),
        f["envelope"].clone(),
        &source_key(),
    )
    .unwrap()
}
fn signed_envelope(grant: Value) -> Value {
    let message = SignedSourceJob::signing_message(&grant).unwrap();
    let signature = SigningKey::from_bytes(&[7; 32]).sign(&message);
    let signature: String = signature
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    json!({"grant":grant,"signature":signature})
}
fn source_worker(s: &Server) -> AuroraWorker {
    AuroraWorker::authenticated(&s.base, "synthetic-bearer", "fixture", "bb-cogent").unwrap()
}
#[test]
fn signed_source_accepts_actual_python_daemon_fixture_and_utf8_identity() {
    let f = source_fixture();
    let j = source_job();
    assert_eq!(j.job().digest(), f["request_sha256"]);
    let public: String = source_key().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(public, f["public_key"]);
    assert_eq!(
        signed_envelope(f["envelope"]["grant"].clone()),
        f["envelope"]
    );
    assert!(SignedSourceJob::verify(j.job().clone(), j.envelope().clone(), &[9; 32]).is_err());
    for key in ["signature", "extra"] {
        let mut e = j.envelope().clone();
        e[key] = json!("00".repeat(64));
        assert!(SignedSourceJob::verify(j.job().clone(), e, &source_key()).is_err());
    }
    let mut job = j.job().value().clone();
    job["goal"] = json!("foreign approved-looking goal");
    assert!(
        SignedSourceJob::verify(
            WorkerJob::from_admitted(job).unwrap(),
            j.envelope().clone(),
            &source_key()
        )
        .is_err()
    );
    let mut grant = j.envelope()["grant"].clone();
    grant["source_files"]["/code/src/lib.rs"] = json!("00");
    let mut e = j.envelope().clone();
    e["grant"] = grant;
    assert!(SignedSourceJob::verify(j.job().clone(), e, &source_key()).is_err());
}
#[test]
fn signed_source_shape_paths_and_aggregate_limits_precede_network() {
    let j = source_job();
    let verify = |files: Value| {
        let mut g = j.envelope()["grant"].clone();
        g["source_files"] = files;
        SignedSourceJob::verify(j.job().clone(), signed_envelope(g), &source_key())
    };
    for files in [
        json!({}),
        json!({"/data/private":"00"}),
        json!({"/code/src/../a":"00"}),
        json!({"/code/src":"00","/code/src/lib.rs":"00"}),
        json!({"/code/src/a":null}),
        json!({"/code/src/a":"AA"}),
        json!({"/code/src/a":"0"}),
        json!({"/code/src/a":"gg"}),
        json!({"/code/src/a":"00".repeat(131_073)}),
        json!({"/code/src/a":"00".repeat(65_536),"/code/src/b":"00".repeat(65_537)}),
    ] {
        assert!(verify(files).is_err());
    }
    assert!(verify(json!({"/code/src/a":"00".repeat(131_072)})).is_ok());
    assert!(
        verify(json!({"/code/context.rs":""})).is_ok(),
        "disclosure roots need not be edit roots"
    );
    let files: serde_json::Map<_, _> = (0..32)
        .map(|i| (format!("/code/src/{i}"), json!("00")))
        .collect();
    assert!(verify(Value::Object(files.clone())).is_ok());
    let mut files = files;
    files.insert("/code/src/33".into(), json!("00"));
    assert!(verify(Value::Object(files)).is_err());
    for key in ["version", "extra"] {
        let mut g = j.envelope()["grant"].clone();
        g[key] = json!(true);
        assert!(
            SignedSourceJob::verify(j.job().clone(), signed_envelope(g), &source_key()).is_err()
        );
    }
    let s = Server::new();
    assert!(s.worker().submit_source(&j, || 100).is_err());
    assert!(s.worker().poll_source(&j, || 100).is_err());
    assert!(source_worker(&s).submit_source(&j, || 100_000).is_err());
    assert!(s.state.lock().unwrap().requests.is_empty());
}
#[test]
fn signed_source_lost_create_reopen_and_exact_disclosure_readback() {
    let s = Server::new();
    let source = source_job();
    let j = source.job();
    s.state.lock().unwrap().drop_create = true;
    assert_eq!(
        source_worker(&s).submit_source(&source, || 100),
        Err(AdapterError::Uncertain)
    );
    // Reconstruct the retained signed packet through its public verifier.
    let reopened = SignedSourceJob::verify(
        j.clone(),
        serde_json::from_slice(&serde_json::to_vec(source.envelope()).unwrap()).unwrap(),
        &source_key(),
    )
    .unwrap();
    source_worker(&s).submit_source(&reopened, || 200).unwrap();
    assert_eq!(
        source_worker(&s).poll_source(&reopened, || 200).unwrap(),
        WorkerStatus::Pending
    );
    s.finish(j);
    assert!(matches!(
        source_worker(&s).poll_source(&reopened, || 200).unwrap(),
        WorkerStatus::Candidate(_)
    ));
    assert!(source_worker(&s).submit(j, || 200).is_err());
    assert!(source_worker(&s).poll(j, || 200).is_err());
    let original = s.state.lock().unwrap().card.clone().unwrap();
    for value in [Value::Null, json!({}), {
        let mut e = source.envelope().clone();
        e["signature"] = json!("00".repeat(64));
        e
    }] {
        s.state.lock().unwrap().card.as_mut().unwrap()["metadata"]["factory_source_grant"] = value;
        assert!(source_worker(&s).submit_source(&source, || 200).is_err());
        assert!(source_worker(&s).poll_source(&source, || 200).is_err());
        s.state.lock().unwrap().card = Some(original.clone());
    }
    let state = s.state.lock().unwrap();
    let posts: Vec<_> = state.requests.iter().filter(|r| r.0 == "POST").collect();
    assert_eq!(posts.len(), 1);
    assert_eq!(
        posts[0].2["metadata"]["factory_source_grant"],
        *source.envelope()
    );
}
#[test]
fn signed_source_maximum_packet_and_mirrored_candidate_fit_bounded_readback() {
    let s = Server::new();
    let original = source_job();
    let mut g = original.envelope()["grant"].clone();
    g["source_files"] = json!({"/code/src/lib.rs":"00".repeat(131_072)});
    let source =
        SignedSourceJob::verify(original.job().clone(), signed_envelope(g), &source_key()).unwrap();
    source_worker(&s).submit_source(&source, || 100).unwrap();
    s.finish(source.job());
    {
        let mut state = s.state.lock().unwrap();
        state.runs[0]["completion"]["factory_candidate"]["files"] =
            json!({"/code/src/lib.rs":"00".repeat(65_536)});
        let completion = state.runs[0]["completion"].clone();
        state.card.as_mut().unwrap()["metadata"]["completion"] = json!({"metadata":completion});
        assert!(serde_json::to_vec(&state.card).unwrap().len() > 262_144);
    }
    assert!(matches!(
        source_worker(&s).poll_source(&source, || 200).unwrap(),
        WorkerStatus::Candidate(_)
    ));
    assert_eq!(
        source_worker(&s).poll_source(&source, || 100_000).unwrap(),
        WorkerStatus::Expired
    );
}
