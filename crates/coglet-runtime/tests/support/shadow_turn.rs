//! M1b.1 shadow-turn walking skeleton, proven through real processes:
//!
//! * the actual `cogletd --router-service` binary (WAL, Authority, native WAMR engine),
//!   enrolled over authenticated iroh with the mock router,
//! * the immutable Baby Bear product guest fixture (memory query + one `llm.complete`),
//! * `coglet-llm`'s `Gateway` + `HttpProvider` talking to a real local TCP fake provider,
//! * ordinary `hub.inbox` delivery of the recorded `llm.reply` line (no new wire method),
//! * the trusted-local trace receipt, ingested through `coglet-trace` and `Runtime::import_trace`.
//!
//! The gateway adapter runs on the router side (it holds the router identity that the
//! runtime pins as the sole `llm.reply` sender); the daemon never sees a provider or a key.
//! Everything is synthetic and shadow-only: no action is ever emitted.
use super::*;
use coglet_llm::{
    Gateway, Provider, Route,
    delivery::Delivery,
    driver::{Receiver, StepTarget},
    http::{Api, HttpConfig, HttpProvider},
    recovery::RequestState,
};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener},
    sync::atomic::{AtomicBool, AtomicUsize},
};

const UTTERANCE: &str = "0123456789abcdef0123456789abcdef";
const DEVICE: &str = "probe-device-1";
/// Exactly the frozen operations this skeleton uses; no `manage.write`, no actions.
const SHADOW_METHODS: [&str; 10] = [
    "manage.patch",
    "hub.install",
    "hub.start",
    "hub.stop",
    "hub.status",
    "hub.receipt",
    "manage.read",
    "hub.inbox",
    "manage.pause",
    "manage.step",
];

/// Immutable reviewed product input, not a controller owned by the generic kernel.
/// Provenance and the reproducible build invocation live beside the fixture.
fn fast_loop_wasm() -> &'static [u8] {
    let bytes = include_bytes!("../fixtures/babybear-shadow.wasm");
    assert_eq!(
        format!("{:x}", Sha256::digest(bytes)),
        "5beb78bf43ce713df52050488af89f3ce2fb30d9d225454d4498bf8ca67308e5"
    );
    bytes
}

/// Real loopback TCP provider. Counts every connection and keeps request bodies
/// (never headers, so no credential-shaped bytes are retained).
struct Fake {
    addr: SocketAddr,
    hits: Arc<AtomicUsize>,
    bodies: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}
impl Fake {
    fn start(content: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let body = serde_json::to_string(&json!({"choices":[{"message":{"content":content},
            "finish_reason":"stop"}],"usage":{"prompt_tokens":20,"completion_tokens":10}}))
        .unwrap();
        let (h, b, s) = (hits.clone(), bodies.clone(), stop.clone());
        let join = std::thread::spawn(move || {
            while !s.load(Ordering::SeqCst) {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(e) => panic!("fake provider accept: {e}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 1024];
                let request = loop {
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0, "provider request ended early");
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|x| x == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&raw[..pos]).to_lowercase();
                        let len: usize = headers
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length: ")
                                    .map(|v| v.parse().unwrap())
                            })
                            .unwrap();
                        if raw.len() >= pos + 4 + len {
                            break serde_json::from_slice::<Value>(&raw[pos + 4..pos + 4 + len])
                                .unwrap();
                        }
                    }
                };
                h.fetch_add(1, Ordering::SeqCst);
                b.lock().unwrap().push(request);
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        Self {
            addr,
            hits,
            bodies,
            stop,
            join: Some(join),
        }
    }
    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}
impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// reqwest's blocking client owns its own runtime: build, call and drop it only where
/// blocking is allowed (the tests run on a multi-thread runtime).
struct Blocking {
    inner: Option<Box<dyn Provider>>,
    ceiling: i64,
}
impl Blocking {
    fn required_ceiling(&self) -> i64 {
        self.ceiling
    }
}
impl Provider for Blocking {
    fn complete(&mut self, call: &coglet_llm::Call) -> coglet_llm::Result<coglet_llm::Completion> {
        tokio::task::block_in_place(|| self.inner.as_mut().unwrap().complete(call))
    }
}
impl Drop for Blocking {
    fn drop(&mut self) {
        let inner = self.inner.take();
        tokio::task::block_in_place(|| drop(inner));
    }
}

fn provider(fake: &Fake) -> Blocking {
    tokio::task::block_in_place(|| {
        let provider = HttpProvider::new(
            HttpConfig {
                api: Api::OpenAi,
                endpoint: format!("http://{}/v1/complete", fake.addr),
                model: "trusted-model".into(),
                secret_name: "hub/provider".into(),
                max_output_tokens: 64,
                max_prompt_bytes: 4096,
                input_micro_per_token: 1,
                output_micro_per_token: 2,
                timeout: Duration::from_secs(5),
                chat: Default::default(),
            },
            |_: &str| Ok("fixture-key".to_owned()),
        )
        .unwrap();
        Blocking {
            ceiling: provider.required_ceiling(),
            inner: Some(Box::new(provider)),
        }
    })
}
fn gateway(path: &Path, coglet: &str, ceiling: i64) -> Gateway {
    let mut gateway = Gateway::open(
        path,
        BTreeMap::from([(
            "small".to_owned(),
            Route {
                provider: "configured".into(),
                ceiling,
            },
        )]),
    )
    .unwrap();
    gateway.set_budget(coglet, 100_000).unwrap();
    gateway
}

fn turn(device: &str, speaker_device: &str, utterance: &str, text: &str) -> Value {
    json!({"client_turn_id":"turn-1","utterance":UTTERANCE,"device_id":device,
        "speaker":{"reference":"ref-1","person_id":"person-1","utterance":utterance,
            "device_id":speaker_device},
        "heard_user":{"text":text,"end_ms":10,"alignment":[{"end_ms":10,"utf8_end":text.len()}]},"heard_reply":null,
        "timing":{"clock_epoch":UTTERANCE,"mono_start_us":1,"mono_end_us":2,
            "wall_start_ms":3,"wall_end_ms":4}})
}
fn turn_message(sender: &str, n: u64, payload: Value) -> Value {
    json!({"id":format!("{n:032x}"),"sender":sender,"event":{"source":sender,
        "kind":"babybear.transcript_turn","seq":n,"logical_time":1,"payload":payload,
        "correlation_id":UTTERANCE}})
}

/// A native-guest archive carries the code, WAMR linear-memory snapshots and every
/// record, so it is far above the library's default 16 MiB cap; this fixture sets an
/// explicit bound (the retained size is printed for the PR).
fn trace_limits() -> coglet_runtime::trace::Limits {
    coglet_runtime::trace::Limits {
        archive_bytes: 512 * 1024 * 1024,
        ..coglet_runtime::trace::Limits::default()
    }
}

/// Recovery reopens a WAL holding a ~19 MiB native snapshot in an unoptimized build,
/// which takes longer than the fixture's 10 s first-connect bound.
async fn reconnect(
    hub: &MockHub,
    device: iroh::EndpointId,
    child: &mut ChildGuard,
    log: &Path,
) -> Session {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    while tokio::time::Instant::now() < deadline {
        if let Some(status) = child.0.try_wait().unwrap() {
            panic!(
                "cogletd exited {status}: {}",
                std::fs::read_to_string(log).unwrap_or_default()
            );
        }
        if let Some(session) = hub.session(device).await {
            return session;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!(
        "restarted cogletd never connected: {}",
        std::fs::read_to_string(log).unwrap_or_default()
    );
}

fn receipts(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<_> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .map(|e| e.unwrap().path())
                .filter(|p| p.to_string_lossy().ends_with(".trace.json"))
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// The actual receiver seam for the production outbox driver: ordinary frozen
/// `hub.inbox`/`manage.read` against the real `cogletd` child, never a mock adapter.
/// The daemon's host-owned configuration is the current `llm.complete` grant source.
struct Link<'a> {
    shadow: &'a mut Shadow,
    handle: tokio::runtime::Handle,
    restart_before_confirmation: bool,
}
impl Receiver for Link<'_> {
    fn authorize(&mut self, coglet: &str) -> coglet_llm::Result<()> {
        self.shadow.llm_authority().authorize(coglet)
    }
    fn deliver(&mut self, message: &Value) -> coglet_llm::Result<()> {
        let handle = self.handle.clone();
        let restart = self.restart_before_confirmation;
        let shadow = &mut *self.shadow;
        tokio::task::block_in_place(|| {
            handle.block_on(async {
                shadow.replies += 1;
                let n = shadow.replies;
                // An unrelated authorized append races the durable intent. The receiver,
                // never the gateway, chooses the reply index.
                let seq = message["event"]["seq"].as_u64().unwrap() - 1;
                let intervening = json!({"id":format!("{:032x}",0x9000+n),
                    "sender":shadow.router,"event":{"source":shadow.router,"seq":seq,
                    "logical_time":1,"kind":"probe.unrelated","payload":{},"correlation_id":"d".repeat(32)}});
                shadow.deliver(intervening).await;
                shadow.deliver(message.clone()).await;
                // Lose the confirmer after receiver COMMIT, then recover with the same
                // message ID. Runtime dedup preserves the line across daemon restart.
                if restart {
                    shadow.restart().await;
                }
                shadow.deliver(message.clone()).await;
            })
        });
        Ok(())
    }
    fn inbox_line(&mut self, id: &str) -> coglet_llm::Result<Option<Vec<u8>>> {
        let handle = self.handle.clone();
        let shadow = &mut *self.shadow;
        let inbox =
            tokio::task::block_in_place(|| handle.block_on(shadow.read("/data/inbox.jsonl")))
                .ok_or("inbox unavailable")?;
        let matches: Vec<_> = inbox
            .split_inclusive('\n')
            .filter(|line| {
                let msg: Value = serde_json::from_str(line).unwrap();
                msg["id"] == id
            })
            .collect();
        assert!(matches.len() <= 1, "runtime deduplicates original message");
        Ok(matches.first().map(|line| line.as_bytes().to_vec()))
    }
}

struct Shadow {
    env: Env,
    child: ChildGuard,
    root: PathBuf,
    config: Value,
    config_path: PathBuf,
    device: iroh::EndpointId,
    traces: PathBuf,
    router: String,
    coglet: String,
    replies: u64,
}

impl Shadow {
    fn llm_authority(&self) -> coglet_llm::runtime_authority::RuntimeAuthority {
        use coglet_llm::runtime_authority::{RuntimeAuthority, RuntimePins};
        RuntimeAuthority::new(
            Authority::open(self.root.join("authority.sqlite")).unwrap(),
            RuntimePins {
                hub: self.env.hub.id().to_string(),
                device: self.device.to_string(),
                coglet: self.coglet.clone(),
                scope: Scope {
                    actor: self.router.clone(),
                    ticket: Some(self.env.ticket.clone()),
                },
                grant_generation: self.config["targets"][&self.coglet]["grant_generation"]
                    .as_u64()
                    .unwrap(),
                delegation_generation:
                    self.config["targets"][&self.coglet]["delegation_generation"]
                        .as_u64()
                        .unwrap(),
            },
            self.config["grants"].clone(),
            Arc::new(|| Some(now_ms() / 1000)),
        )
        .unwrap()
    }
    async fn start(seed: u8) -> Self {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        use std::time::{SystemTime, UNIX_EPOCH};
        let mut env = Env::new(seed, Options::default()).await.unwrap();
        let device_key = key(seed, 4);
        let device = device_key.public();
        let root = env.root.join("child");
        std::fs::create_dir(&root).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let expires = now.max(T0) + 100_000;
        let delegation = Env::delegation_for(
            &env.coglet_key,
            &env.coglet,
            env.hub.id().to_string(),
            device.to_string(),
            DELEGATION_GEN,
            expires,
            &SHADOW_METHODS,
        );
        let authority_path = root.join("authority.sqlite");
        {
            let authority = Authority::open(&authority_path).unwrap();
            authority.open_window(Duration::from_secs(60)).unwrap();
            let grants: Vec<_> = SHADOW_METHODS
                .iter()
                .map(|method| Grant {
                    method: (*method).into(),
                    target: Some(env.coglet.clone()),
                    expires,
                    generation: GRANT_GEN,
                })
                .collect();
            let invite = authority
                .issue_invite(env.hub.id(), Duration::from_secs(60), grants.clone())
                .unwrap();
            authority.enroll(env.hub.id(), Some(&invite)).unwrap();
            let scope = Scope {
                actor: env.actor.clone(),
                ticket: Some(env.ticket.clone()),
            };
            for grant in &grants {
                authority
                    .provision_scope(env.hub.id(), &scope, grant)
                    .unwrap();
            }
            authority
                .accept_delegation(env.hub.id(), device, &env.coglet, &delegation, || Some(now))
                .unwrap();
        }
        let identity = root.join("identity");
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&identity)
            .and_then(|mut f| {
                use std::io::Write;
                f.write_all(&device_key.to_bytes())
            })
            .unwrap();
        assert_eq!(
            std::fs::metadata(&identity).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let invite = env
            .hub
            .invite(
                device,
                Duration::from_secs(60),
                vec![Grant {
                    method: "hub.health".into(),
                    target: None,
                    expires,
                    generation: 0,
                }],
            )
            .await
            .unwrap();
        let addr = *env.hub.addr().ip_addrs().next().unwrap();
        let traces = root.join("trace-receipts");
        let config = json!({"hub":env.hub.id().to_string(),"device":device.to_string(),
            "identity_path":identity,"authority_path":authority_path,
            "validator_path":validator_path(),"wal_root":root.join("wal"),
            "quarantine":root.join("quarantine"),"catalog":[],
            "grants":{"coglet":env.coglet,"operations":["llm.complete"],"resources":[]},
            "targets":{(env.coglet.clone()):{"grant_generation":GRANT_GEN,
                "delegation_generation":DELEGATION_GEN,
                "native_schedule":{"trace_id":"11".repeat(16),"seed":1,
                    "runtime_bytes":33_554_432,"stack_bytes":262_144},
                "manage":{"read_paths":["/data/","@step/"],"write_paths":[]},
                "trace_archive":traces}},
            "kill_switch":env.root.join("kill.json"),"hub_addr":addr,"invite":invite});
        let config_path = root.join("router.json");
        std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        let log = root.join("child.log");
        let mut child = ChildGuard::spawn(&config_path, &log);
        eprintln!(
            "shadow-turn invocation: {} --router-service {}",
            env!("CARGO_BIN_EXE_cogletd"),
            config_path.display()
        );
        env.session = child_session(&env.hub, device, &mut child, &log).await;

        let router = env.actor.clone();
        let coglet = env.coglet.clone();
        let guest_config = json!({"coglet":coglet,"router":router,"route":"small",
            "permitted_devices":[DEVICE],"memory_hits":3});
        let corpus = "{\"id\":\"m1\",\"text\":\"synthetic note: the probe garden gate sticks\"}\n\
            {\"id\":\"m2\",\"text\":\"synthetic note: unrelated laundry schedule\"}\n";
        let manifest = json!({"version":"1.0","id":coglet,"subscriptions":[],
            "required_capabilities":[],"exclusive_outputs":[],
            "budgets":{"compute":2_000_000_000u64,"compute_mode":native_compute_mode(),
                "memory_pages":256,"wall_time_us":30_000_000,"max_events":16,
                "host_bytes":4_000_000}});
        let guest_config = serde_json::to_vec(&guest_config).unwrap();
        let bundle = env.bundle_code(
            1,
            None,
            &[
                ("config.json", guest_config.as_slice()),
                ("memory/seed.jsonl", corpus.as_bytes()),
            ],
            fast_loop_wasm(),
            &manifest,
        );
        assert_eq!(env.push(&bundle).await["result"]["state"], "applied");
        let installed = env.install(&bundle.initial, &delegation).await;
        let log_text = std::fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(installed["type"], "reply", "{installed}\n{log_text}");
        applied(&installed);
        // Keep diagnostics from this actual child before the temp root is
        // removed on panic. A later isolated pass cannot explain a missing
        // startup failure from a concurrent package run. This is still one
        // request: do not retry an uncertain lifecycle operation here.
        let started = env.simple("hub.start").await;
        assert_eq!(
            started["type"],
            "reply",
            "hub.start: {started}\n{}",
            std::fs::read_to_string(&log).unwrap_or_default()
        );
        applied(&started);
        applied(&env.simple("manage.pause").await);
        Self {
            env,
            child,
            root,
            config,
            config_path,
            device,
            traces,
            router,
            coglet,
            replies: 0,
        }
    }

    fn child_log(&self) -> String {
        std::fs::read_to_string(self.root.join("child.log")).unwrap_or_default()
    }

    /// `hub.inbox` keeps its frozen actor/ticket params (no context field).
    async fn deliver_as(&mut self, actor: &str, message: Value) -> Value {
        let mut request = self.env.request(
            "hub.inbox",
            json!({"message":message,"actor":actor,"ticket":self.env.ticket}),
        );
        request.as_object_mut().unwrap().remove("context");
        self.env.call(request).await
    }
    /// Authorized delivery: applied admission and a durable terminal receipt.
    async fn deliver(&mut self, message: Value) {
        let actor = self.router.clone();
        let reply = self.deliver_as(&actor, message).await;
        let id = applied(&reply)["operation_id"].as_str().unwrap().to_owned();
        for _ in 0..500 {
            let request = self.env.request("hub.receipt", json!({"operation_id":id}));
            let receipt = self.env.call(request).await;
            assert_eq!(receipt["type"], "reply", "{receipt}");
            if receipt["result"]["state"] != "queued" {
                assert_eq!(receipt["result"]["state"], "applied", "{receipt}");
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("inbox delivery never reached a terminal receipt");
    }

    async fn step(&mut self) -> u64 {
        let reply = self.env.simple("manage.step").await;
        assert_eq!(
            reply["result"]["receipt"]["state"],
            "applied",
            "{reply}\n{}",
            self.child_log()
        );
        reply["result"]["step"].as_u64().unwrap()
    }

    /// Whole file/record text, paged through the frozen `manage.read` window.
    async fn read(&mut self, path: &str) -> Option<String> {
        let mut text = String::new();
        let mut offset = 0u64;
        loop {
            let request = self.env.request(
                "manage.read",
                json!({"path":path,"offset":offset,"limit":65536}),
            );
            let reply = self.env.call(request).await;
            if reply["type"] == "error" && reply["error"]["code"] == "not_found" {
                return None;
            }
            assert_eq!(reply["type"], "reply", "{reply}");
            text.push_str(reply["result"]["text"].as_str().unwrap());
            if reply["result"]["eof"] == true {
                return Some(text);
            }
            offset = reply["result"]["next_offset"].as_u64().unwrap();
        }
    }

    async fn record(&mut self, step: u64) -> Value {
        serde_json::from_str(&self.read(&format!("@step/{step}")).await.unwrap()).unwrap()
    }

    async fn shadow_state(&mut self) -> Value {
        serde_json::from_str(&self.read("/data/fast-loop.json").await.unwrap()).unwrap()
    }

    /// The router-side outbox driver: committed request -> production
    /// `coglet_llm::driver` (exact admission, current-authority fences, provider I/O)
    /// -> recorded reply -> ordinary `hub.inbox` delivery -> receiver-allocated exact
    /// line. Returns the confirmed deliveries. An aborted/refused step yields nothing.
    async fn drive_outbox(
        &mut self,
        step: u64,
        gateway: &mut Gateway,
        provider: &mut impl Provider,
    ) -> Vec<Delivery> {
        self.drive_outbox_mode(step, gateway, provider, true).await
    }

    /// The ten-turn path keeps one daemon alive; the original walking skeleton
    /// additionally exercises lost delivery confirmation across a process restart.
    async fn drive_outbox_mode(
        &mut self,
        step: u64,
        gateway: &mut Gateway,
        provider: &mut impl Provider,
        restart_before_confirmation: bool,
    ) -> Vec<Delivery> {
        let record = self.record(step).await;
        let (coglet, router) = (self.coglet.clone(), self.router.clone());
        let trace = self.config["targets"][&coglet]["native_schedule"]["trace_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let target = StepTarget {
            coglet: &coglet,
            router: &router,
            target: DEVICE,
            trace: &trace,
            step,
            seq_floor: 1000 * self.replies,
        };
        let handle = tokio::runtime::Handle::current();
        let mut link = Link {
            shadow: self,
            handle,
            restart_before_confirmation,
        };
        let ids = gateway.bind_step(&target, &record, &mut link).unwrap();
        if ids.is_empty() {
            return Vec::new();
        }
        let report = gateway
            .pump(now_ms(), &mut link, provider)
            .unwrap_or_else(|e| panic!("outbox pump failed: {e}"));
        assert_eq!(report.confirmed, ids, "{report:?}");
        let mut made = Vec::new();
        for id in ids {
            let state = gateway.request_state(&coglet, &id).unwrap().unwrap().state;
            let RequestState::ConfirmedInbox { delivery, line, .. } = state else {
                panic!("request {id} not confirmed");
            };
            assert_eq!(gateway.replay_inbox(&coglet, &id).unwrap(), line);
            made.push(delivery);
        }
        made
    }

    /// SIGKILL the daemon, wait for its old transport to retire, start it again.
    async fn restart(&mut self) {
        self.child.kill_and_wait();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(50);
        while tokio::time::Instant::now() < deadline {
            if self.env.hub.session(self.device).await.is_none() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(self.env.hub.session(self.device).await.is_none());
        self.config["invite"] = Value::Null; // committed enrollment is recovered
        std::fs::write(&self.config_path, serde_json::to_vec(&self.config).unwrap()).unwrap();
        let log = self.root.join("restart.log");
        self.child = ChildGuard::spawn(&self.config_path, &log);
        self.env.session = reconnect(&self.env.hub, self.device, &mut self.child, &log).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cogletd_shadow_probe_returns_trace_receipt() {
    tokio::time::timeout(Duration::from_secs(420), async {
        let reply_json =
            r#"{"text":"The probe garden gate sticks; try oiling the hinge.","expression":"happy"}"#;
        let fake = Fake::start(reply_json);
        let mut shadow = Shadow::start(0x61).await;
        let coglet = shadow.coglet.clone();
        let mut provider = provider(&fake);
        let mut gateway = gateway(
            &shadow.root.join("gateway.db"),
            &coglet,
            provider.required_ceiling(),
        );
        let router = shadow.router.clone();

        // 1. Authenticated synthetic [probe] transcript through the frozen inbox path.
        let message = turn_message(
            &router,
            1,
            turn(DEVICE, DEVICE, UTTERANCE, "[probe] why does the garden gate stick"),
        );
        shadow.deliver(message).await;
        let first = shadow.step().await;
        let record = shadow.record(first).await;
        assert_eq!(record["status"], "committed");
        assert_eq!(record["actions"], json!([]), "shadow turn never acts");
        assert!(
            receipts(&shadow.traces).is_empty(),
            "no receipt while an LLM request is outstanding"
        );
        assert_eq!(fake.hits(), 0, "no provider I/O before the committed request");

        // 2. Committed llm.complete -> real TCP provider -> ordinary inbox delivery.
        let deliveries = shadow
            .drive_outbox(first, &mut gateway, &mut provider)
            .await;
        assert_eq!(deliveries.len(), 1);
        assert_eq!(fake.hits(), 1);
        let body = fake.bodies.lock().unwrap()[0].clone();
        let prompt = body["messages"][0]["content"].as_str().unwrap();
        assert!(prompt.contains("memory: synthetic note: the probe garden gate sticks"));
        assert!(!prompt.contains("laundry"));
        assert!(prompt.contains("[probe] why does the garden gate stick"));
        let inbox = shadow.read("/data/inbox.jsonl").await.unwrap();
        let request_id = deliveries[0].message["event"]["payload"]["request_id"].as_str().unwrap();
        let confirmed_line = gateway.replay_inbox(&coglet, request_id).unwrap();
        assert!(inbox.as_bytes().ends_with(&confirmed_line));
        let confirmed: Value = serde_json::from_slice(&confirmed_line).unwrap();
        assert_eq!(confirmed["index"], 2, "intervening append advanced receiver index");

        // 3. Real guest turns the reply into shadow data and the daemon writes a receipt.
        let second = shadow.step().await;
        assert!(second > first);
        let state = shadow.shadow_state().await;
        assert_eq!(
            state["plan"],
            json!({"text":"The probe garden gate sticks; try oiling the hinge.",
                "expression":"happy"})
        );
        let record = shadow.record(second).await;
        assert_eq!(record["actions"], json!([]));
        assert_eq!(record["llm_requests"], json!([]));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while receipts(&shadow.traces).is_empty() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let files = receipts(&shadow.traces);
        assert_eq!(files.len(), 1, "{}", shadow.child_log());
        let bytes = std::fs::read(&files[0]).unwrap();
        eprintln!("shadow-turn trace receipt: {} bytes", bytes.len());
        assert!(!String::from_utf8_lossy(&bytes).contains("fixture-key"));
        let mut traces = coglet_runtime::trace::Store::open(
            shadow.root.join("traces.sqlite"),
            trace_limits(),
        )
        .unwrap();
        let id = traces.ingest("shadow-probe-1", 1_000, &bytes).unwrap();
        assert_eq!(
            files[0].file_name().unwrap().to_str().unwrap(),
            format!("{id}.trace.json"),
            "content-addressed receipt"
        );
        let entries = traces
            .query(coglet_runtime::trace::Query {
                coglet: Some(&coglet),
                run: Some("shadow-probe-1"),
                since: 0,
                until: 2_000,
                limit: 10,
            })
            .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(traces.fetch(&id).unwrap(), bytes);
        drop(traces);

        // 4. Restart both the daemon and the router-side gateway: the receipt, shadow
        //    reply and recorded delivery all survive without another provider call.
        drop(gateway);
        shadow.restart().await;
        assert_eq!(receipts(&shadow.traces), files);
        assert_eq!(std::fs::read(&files[0]).unwrap(), bytes);
        assert_eq!(shadow.shadow_state().await, state);
        let mut gateway = self::gateway(
            &shadow.root.join("gateway.db"),
            &coglet,
            provider.required_ceiling(),
        );
        let request_id = deliveries[0].message["event"]["payload"]["request_id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            gateway.replay_inbox(&coglet, &request_id).unwrap(),
            confirmed_line
        );
        let again = gateway
            .reply_delivery(&coglet, &request_id, &router, &"f".repeat(32), 9, 9)
            .unwrap();
        assert_eq!(again, deliveries[0], "retry payload is the recorded line");
        assert!(
            !gateway
                .dispatch_next(|_| panic!("recovery must not call the provider"))
                .unwrap()
        );
        assert_eq!(fake.hits(), 1, "exactly one provider call across the restart");
        let traces = coglet_runtime::trace::Store::open(
            shadow.root.join("traces.sqlite"),
            trace_limits(),
        )
        .unwrap();
        assert_eq!(traces.fetch(&id).unwrap(), bytes);
    })
    .await
    .expect("shadow turn exceeded its bounded deadline");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unauthorized_shadow_probe_is_refused_without_provider_io() {
    tokio::time::timeout(Duration::from_secs(420), async {
        let fake = Fake::start(r#"{"text":"must never be asked","expression":"neutral"}"#);
        let mut shadow = Shadow::start(0x62).await;
        let coglet = shadow.coglet.clone();
        let mut provider = provider(&fake);
        let mut gateway = gateway(
            &shadow.root.join("gateway.db"),
            &coglet,
            provider.required_ceiling(),
        );
        let router = shadow.router.clone();

        // (a) An identity the device never provisioned cannot even reach the inbox.
        let stranger = shadow.env.other_actor.clone();
        let reply = shadow
            .deliver_as(
                &stranger,
                turn_message(
                    &stranger,
                    1,
                    turn(DEVICE, DEVICE, UTTERANCE, "[probe] hello"),
                ),
            )
            .await;
        denied(&reply);
        assert!(
            shadow.read("/data/inbox.jsonl").await.is_none(),
            "an unauthorized probe leaves no inbox bytes"
        );

        // (b..d) The provisioned router delivering turns the guest must refuse: a sender
        // that is not the pinned router, an unpermitted device, a speaker record bound to
        // another device. Each runs a real guest step that commits no request.
        let cases = [
            (
                "foreign sender",
                turn_message(
                    &stranger,
                    2,
                    turn(DEVICE, DEVICE, UTTERANCE, "[probe] hello"),
                ),
            ),
            (
                "unpermitted device",
                turn_message(
                    &router,
                    3,
                    turn("other-device", "other-device", UTTERANCE, "[probe] hello"),
                ),
            ),
            (
                "speaker bound to another device",
                turn_message(
                    &router,
                    4,
                    turn(DEVICE, "other-device", UTTERANCE, "[probe] hello"),
                ),
            ),
        ];
        for (name, message) in cases {
            shadow.deliver(message).await;
            let step = shadow.step().await;
            let made = shadow.drive_outbox(step, &mut gateway, &mut provider).await;
            assert!(made.is_empty(), "{name}: nothing handed to the outbox");
            let state = shadow.shadow_state().await;
            assert_eq!(state["plan"], Value::Null, "{name}");
            assert_eq!(state["stats"]["plan_requests"], 0, "{name}");
        }
        assert_eq!(fake.hits(), 0, "no provider I/O for any refused probe");
        assert_eq!(gateway.ledger(&coglet).unwrap().reserved, 0);
        assert!(
            !gateway
                .dispatch_next(|_| panic!("refused probes must not reach a provider"))
                .unwrap()
        );
    })
    .await
    .expect("unauthorized probe exceeded its bounded deadline");
}

// Trace-receipt commit/publication recovery (separate file; shares this fixture).
#[path = "shadow_aws_retention.rs"]
mod aws_retention;
#[path = "shadow_replay.rs"]
mod replay;
#[path = "shadow_trace_recovery.rs"]
mod trace_recovery;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn code_cut_same_step_publishes_distinct_receipts() {
    tokio::time::timeout(Duration::from_secs(420), async {
        let mut shadow = Shadow::start(0x65).await;
        let stranger=shadow.env.other_actor.clone();
        shadow.deliver(turn_message(&stranger, 2, turn(DEVICE,DEVICE,UTTERANCE,"[probe] hello"))).await;
        let first=shadow.step().await;
        let deadline=tokio::time::Instant::now()+Duration::from_secs(30);
        while receipts(&shadow.traces).is_empty() && tokio::time::Instant::now()<deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let files=receipts(&shadow.traces);
        assert_eq!(files.len(),1);
        let status=shadow.env.simple("hub.status").await;
        let old=state(&status).1.as_str().unwrap().to_owned();
        let mut bundle=shadow.env.bundle(2,Some(&old),&[]);
        // A patch retains unspecified files. This replacement tree deliberately
        // removes the predecessor's config/corpus; bind those deletes into the
        // original signed patch rather than claiming the three-file tree while
        // leaving two extra files installed.
        let mut patch = coglet_proto::wire::decode(&bundle.bytes).unwrap();
        let changes = patch["files"].as_array_mut().unwrap();
        changes.extend([json!({"path":"config.json"}), json!({"path":"memory/seed.jsonl"})]);
        changes.sort_by(|a,b| a["path"].as_str().cmp(&b["path"].as_str()));
        let preimage = coglet_proto::manage_patch::Patch::from_value(patch.clone()).unwrap()
            .preimage(&shadow.env.hub.id().to_string(), &shadow.env.coglet).unwrap();
        patch["signature"] = json!(hex::encode(shadow.env.hub_key.sign(&preimage).to_bytes()));
        bundle.bytes = coglet_proto::wire::encode(&patch).unwrap();
        // A valid signature cannot authorize a false result-tree claim. Keep
        // this refusal control next to the corrected full-candidate positive.
        let mut bad = patch.clone();
        bad["revision"] = json!("ff".repeat(32));
        let preimage = coglet_proto::manage_patch::Patch::from_value(bad.clone()).unwrap()
            .preimage(&shadow.env.hub.id().to_string(), &shadow.env.coglet).unwrap();
        bad["signature"] = json!(hex::encode(shadow.env.hub_key.sign(&preimage).to_bytes()));
        let bad = PatchFixture { bytes: coglet_proto::wire::encode(&bad).unwrap(),
            initial: json!("ff".repeat(32)), tip: "ff".repeat(32) };
        let refused = shadow.env.push(&bad).await;
        let bad_id = operation_id(&refused);
        let mut failed = false;
        for _ in 0..600 {
            let receipt = receipt_of(&mut shadow.env, &bad_id).await;
            if receipt["result"]["state"] != "queued" {
                assert_eq!(receipt["result"]["state"], "failed", "{receipt}");
                assert_eq!(receipt["result"]["error"]["code"], "invalid_argument", "{receipt}");
                failed = true; break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(failed, "false-revision patch did not terminalize");
        assert_eq!(state(&shadow.env.simple("hub.status").await).1, json!(old));
        assert_eq!(receipts(&shadow.traces).len(), 1, "refused patch published an archive");
        let pushed=shadow.env.push(&bundle).await;
        let id=operation_id(&pushed);
        let mut done=false;
        for _ in 0..600 {
            let receipt=receipt_of(&mut shadow.env,&id).await;
            if receipt["result"]["state"] != "queued" {
                assert_eq!(receipt["result"]["state"],"applied","{receipt}");
                done=true; break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(done,"replacement code never applied");
        let second=shadow.step().await;
        assert_eq!(first,second,"trace-local step resets across code cut");
        let deadline=tokio::time::Instant::now()+Duration::from_secs(30);
        while receipts(&shadow.traces).len()<2 && tokio::time::Instant::now()<deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let before_restart=receipts(&shadow.traces).len();
        shadow.restart().await;
        let deadline=tokio::time::Instant::now()+Duration::from_secs(40);
        while receipts(&shadow.traces).len()<2 && tokio::time::Instant::now()<deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let after_restart=receipts(&shadow.traces).len();
        eprintln!("REVIEWER same local step={first}, archives before restart={before_restart}, after restart={after_restart}");
        assert_eq!(after_restart,2,"restart control must recover successor receipt");
        assert_eq!(before_restart,2,"successor receipt suppressed by predecessor step-only cache");
    }).await.unwrap();
}
