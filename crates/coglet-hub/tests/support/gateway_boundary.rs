//! Real encrypted Session + production Boundary/Pool component controls.
//! Readiness is a synthetic Unix fixture, not native daemon qualification.
use super::*;
use coglet_llm::driver::Receiver;
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::PermissionsExt, net::UnixListener},
    },
    sync::{atomic::AtomicUsize, mpsc::sync_channel},
};
#[allow(dead_code)]
#[path = "../../../coglet-proto/tests/support/channel_binding.rs"]
mod binding_support;
struct Ready {
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Ready {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            j.join().unwrap();
        }
    }
}
fn readiness(s: &Settings, binding: String, changed: Arc<AtomicBool>) -> Ready {
    let listener = UnixListener::bind(&s.readiness_socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    std::fs::set_permissions(&s.readiness_socket, std::fs::Permissions::from_mode(0o600)).unwrap();
    let origin = s.origin.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let end = stop.clone();
    let join = std::thread::spawn(move || {
        while !end.load(Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(s) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            loop {
                let mut b = [0];
                stream.read_exact(&mut b).unwrap();
                request.push(b[0]);
                if b[0] == b'\n' {
                    break;
                }
                assert!(request.len() <= 1024);
            }
            let request: Value = serde_json::from_slice(&request).unwrap();
            let instance = if changed.load(Ordering::SeqCst) {
                "f"
            } else {
                "d"
            };
            let reply = json!({"version":2,"ok":true,"challenge":request["challenge"],"daemon_instance":instance.repeat(64),"session_epoch":"e".repeat(64),"session_binding":binding,"target":origin.coglet,"lifecycle":"running","gateway_origin":origin});
            writeln!(stream, "{reply}").unwrap();
        }
    });
    Ready {
        stop,
        join: Some(join),
    }
}
/// Real Session, Boundary and Authority behind a synthetic readiness socket.
struct Rig {
    pair: binding_support::Pair,
    dir: tempfile::TempDir,
    _held: std::fs::File,
    s: Settings,
    changed: Arc<AtomicBool>,
    _ready: Ready,
    service: Arc<Service>,
    cancelled: Arc<AtomicBool>,
    boundary: Arc<std::sync::Mutex<Boundary>>,
    authority: RuntimeAuthority,
    tcp: std::net::TcpListener,
}
async fn rig(seed: u8) -> Rig {
    let pair = binding_support::Pair::new(seed, true).await;
    let dir = tempfile::tempdir().unwrap();
    // Held directory descriptor gives a short owned Unix pathname without
    // creating fixtures outside this task's TMPDIR.
    let held = std::fs::File::open(dir.path()).unwrap();
    let mut s = super::tests::settings();
    s.device = pair.hub.peer().to_string();
    let key = iroh::SecretKey::generate();
    s.origin.coglet = format!("coglet:{}", key.public());
    s.readiness_socket = PathBuf::from(format!("/proc/self/fd/{}/s", held.as_raw_fd()));
    s.runtime_uid = unsafe { libc::geteuid() };
    let changed = Arc::new(AtomicBool::new(false));
    let _ready = readiness(
        &s,
        hex::encode(pair.hub.channel_binding().unwrap()),
        changed.clone(),
    );
    std::fs::create_dir(dir.path().join("hub")).unwrap();
    let kernel =
        crate::Kernel::open(dir.path().join("hub"), pair.hub.local(), Arc::new(now)).unwrap();
    let service = Arc::new(Service::unprovisioned(kernel));
    service.attach(pair.hub.clone()).unwrap();
    let cancelled = Arc::new(AtomicBool::new(false));
    let boundary = Arc::new(std::sync::Mutex::new(Boundary {
        settings: s.clone(),
        service: service.clone(),
        session: pair.hub.clone(),
        token: 0,
        stop: cancelled.clone(),
        instance: None,
    }));
    boundary.lock().unwrap().check().unwrap();
    let a = Authority::open(dir.path().join("authority.db")).unwrap();
    a.open_window(Duration::from_secs(30)).unwrap();
    let hub = pair.hub.local();
    let device = pair.hub.peer();
    let expires = now().unwrap() + 3600;
    // The pool and boundary share exactly this origin; no runtime record or
    // guest execution is invented by the synthetic readiness fixture.
    let grant = coglet_proto::authority::Grant {
        method: "hub.inbox".into(),
        target: Some(s.origin.coglet.clone()),
        expires,
        generation: 1,
    };
    let invite = a
        .issue_invite(hub, Duration::from_secs(30), vec![grant.clone()])
        .unwrap();
    a.enroll(hub, Some(&invite)).unwrap();
    let scope = Scope {
        actor: s.actor.clone(),
        ticket: None,
    };
    a.provision_scope(hub, &scope, &grant).unwrap();
    let statement = json!({"purpose":"delegation","coglet":s.origin.coglet,"hub":hub.to_string(),"device":device.to_string(),"generation":1,"expires":expires,"methods":["hub.inbox"]});
    let signature = key.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
    a.accept_delegation(hub,device,&s.origin.coglet,&json!({"signature":hex::encode(signature.to_bytes()),"signer":key.public().to_string(),"statement":statement}),now).unwrap();
    let authority = RuntimeAuthority::new(
        a,
        RuntimePins {
            hub: hub.to_string(),
            device: device.to_string(),
            coglet: s.origin.coglet.clone(),
            scope,
            grant_generation: 1,
            delegation_generation: 1,
        },
        json!({"coglet":s.origin.coglet,"operations":["llm.complete"]}),
        Arc::new(now),
    )
    .unwrap();
    authority.authorize(&s.origin.coglet).unwrap();
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    tcp.set_nonblocking(true).unwrap();
    s.endpoint = format!("http://{}/complete", tcp.local_addr().unwrap());
    s.max_prompt_bytes = 64;
    Rig {
        pair,
        dir,
        _held: held,
        s,
        changed,
        _ready,
        service,
        cancelled,
        boundary,
        authority,
        tcp,
    }
}
async fn fence_loss(process: bool, cancel: bool) {
    let Rig {
        pair,
        dir: _dir,
        _held,
        s,
        changed,
        _ready,
        service,
        cancelled,
        boundary,
        authority,
        tcp,
    } = rig(if process { 0x75 } else { 0x77 }).await;
    let (hub, device) = (pair.hub.local(), pair.hub.peer());
    let (entered, waiting) = sync_channel(0);
    let (release, released) = sync_channel(0);
    let worker = std::thread::spawn(move || {
        // Production wiring: shared memory-only lease + attributed transport.
        let clock = Arc::new(coglet_llm::inference_lease::MonotonicClock::default());
        let leases = coglet_llm::inference_lease::LeaseManager::with_clock(
            coglet_llm::inference_lease::SecretLeaseController::new(
                s.secret_name.clone(),
                Duration::from_secs(300),
                clock.clone(),
            ),
            move |_: &str| {
                entered.send(()).unwrap();
                released.recv_timeout(Duration::from_secs(10)).unwrap();
                Ok(format!(
                    "synthetic-{}",
                    iroh::SecretKey::generate().public()
                ))
            },
            clock,
            Duration::from_secs(180),
        );
        let attribution = coglet_llm::inference_lease::Attribution::new(
            &s.actor,
            &s.origin.coglet,
            &s.origin.trace_id,
            &hub.to_string(),
        )
        .unwrap();
        let inner = authority
            .leased_pool(
                &s.http().unwrap(),
                &leases,
                attribution,
                coglet_llm::inference_lease::HttpInferenceTransport::new(s.http().unwrap())
                    .unwrap(),
                s.provider.clone(),
            )
            .unwrap();
        let call = Call {
            coglet: s.origin.coglet,
            provider: s.provider,
            ceiling: inner.required_ceiling(),
            request: json!({"id":"ab".repeat(16),"input":{"prompt":"synthetic"}}),
        };
        let kernel = boundary.lock().unwrap().service.turn_kernel();
        let mut pool = Pool {
            inner,
            boundary,
            kernel,
            intercept: None,
        };
        pool.complete(&call)
    });
    waiting.recv_timeout(Duration::from_secs(10)).unwrap();
    if cancel {
        cancelled.store(true, Ordering::SeqCst);
    } else if process {
        changed.store(true, Ordering::SeqCst);
    } else {
        service.detach(device, 0);
    }
    release.send(()).unwrap();
    assert_eq!(
        worker.join().unwrap().err().as_deref(),
        Some("permission_denied")
    );
    assert_eq!(
        tcp.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "production Pool must fence before HTTP"
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_host_pool_fences_session_detach_during_secret_lookup() {
    fence_loss(false, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_host_pool_fences_readiness_process_change_during_secret_lookup() {
    fence_loss(true, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_host_pool_cancellation_during_secret_lookup_never_becomes_success() {
    fence_loss(false, true).await;
}

/// Test receiver with no inbox: replies stay pending in the durable ledger.
struct NoInbox;
impl Receiver for NoInbox {
    fn authorize(&mut self, _: &str) -> Result<()> {
        Ok(())
    }
    fn deliver(&mut self, _: &Value) -> Result<()> {
        Err("no inbox".into())
    }
    fn inbox_line(&mut self, _: &str) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
}

/// Loopback provider that counts the requests actually sent to it.
fn provider(tcp: std::net::TcpListener) -> (Ready, Arc<AtomicUsize>) {
    let stop = Arc::new(AtomicBool::new(false));
    let hits = Arc::new(AtomicUsize::new(0));
    let (end, seen) = (stop.clone(), hits.clone());
    let join = std::thread::spawn(move || {
        while !end.load(Ordering::SeqCst) {
            let mut stream = match tcp.accept() {
                Ok((stream, _)) => stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            seen.fetch_add(1, Ordering::SeqCst);
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                request.read_line(&mut line).unwrap();
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            request.read_exact(&mut vec![0; length]).unwrap();
            let body = json!({"choices":[{"message":{"content":"ok"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}).to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    (
        Ready {
            stop,
            join: Some(join),
        },
        hits,
    )
}

/// Drive committed requests through `Gateway::pump` into the production Pool.
/// The intercept budget fits exactly one call.
async fn intercepted(seed: u8, observe: Option<bool>) {
    let Rig {
        pair,
        dir,
        _held,
        s,
        changed: _,
        _ready,
        service,
        cancelled: _,
        boundary,
        authority,
        tcp,
    } = rig(seed).await;
    let hub = pair.hub.local();
    let (_server, hits) = provider(tcp);
    let ledger_path = dir.path().join("llm-gateway.db");
    let secret = format!("synthetic-{}", iroh::SecretKey::generate().public());
    let key = secret.clone();
    std::thread::spawn(move || {
        let clock = Arc::new(MonotonicClock::default());
        let leases = LeaseManager::with_clock(
            SecretLeaseController::new(s.secret_name.clone(), LEASE_TTL, clock.clone()),
            move |_: &str| Ok(key.clone()),
            clock,
            DEFAULT_DECLINE_DEBOUNCE,
        );
        let coglet = s.origin.coglet.clone();
        let attribution =
            Attribution::new(&s.actor, &coglet, &s.origin.trace_id, &hub.to_string()).unwrap();
        let inner = authority
            .leased_pool(
                &s.http().unwrap(),
                &leases,
                attribution,
                HttpInferenceTransport::new(s.http().unwrap()).unwrap(),
                s.provider.clone(),
            )
            .unwrap();
        let ceiling = inner.required_ceiling();
        let settings = observe.map(|observe| InterceptSettings {
            budget: u64::try_from(ceiling).unwrap(),
            observe,
        });
        let mut gateway = Gateway::open(
            &ledger_path,
            BTreeMap::from([(
                s.route.clone(),
                Route {
                    provider: s.provider.clone(),
                    ceiling,
                },
            )]),
        )
        .unwrap();
        gateway.set_budget(&coglet, ceiling * 10).unwrap();
        let gate = |gateway: &Gateway| {
            settings.map(|settings| {
                intercept::Gate::open(
                    &ledger_path,
                    &coglet,
                    settings,
                    &gateway.ledger(&coglet).unwrap(),
                )
                .unwrap()
            })
        };
        let kernel = service.turn_kernel();
        let mut pool = Pool {
            inner,
            kernel,
            boundary,
            intercept: gate(&gateway),
        };
        let mut receiver = authority.receiver(NoInbox);
        let ids = ["a1".repeat(16), "b2".repeat(16), "c3".repeat(16)];
        let mut run = |step: u64, ids: &[String], gateway: &mut Gateway, pool: &mut Pool<'_, _>| {
            let requests: Vec<Value> = ids
                .iter()
                .map(|id| json!({"id":id,"correlation_id":id,"capability":"llm.complete","model":s.route,"input":{"prompt":format!("private-{}", &id[..2])}}))
                .collect();
            gateway
                .bind_step(
                    &StepTarget {
                        coglet: &coglet,
                        router: &s.actor,
                        target: &s.device,
                        trace: &s.origin.trace_id,
                        step,
                        seq_floor: 0,
                    },
                    &json!({"status":"committed","llm_requests":requests}),
                    &mut receiver,
                )
                .unwrap();
            gateway.pump(1_000, &mut receiver, pool).unwrap()
        };
        let report = run(0, &ids[..2], &mut gateway, &mut pool);
        assert_eq!(report.dispatched, ids[..2]);
        assert!(report.uncertain.is_empty() && report.denied.is_empty());
        // A restarted gate does not get the full budget back.
        pool.intercept = gate(&gateway);
        assert_eq!(run(1, &ids[2..], &mut gateway, &mut pool).dispatched, ids[2..]);

        let enforce = observe == Some(false);
        let sent = if enforce { 1 } else { 3 };
        assert_eq!(hits.load(Ordering::SeqCst), sent);
        let ledger = gateway.ledger(&coglet).unwrap();
        assert_eq!((ledger.spent, ledger.reserved), (2 * sent as i64, 0));
        for (index, id) in ids.iter().enumerate() {
            let reply = String::from_utf8_lossy(&gateway.replay(&coglet, id).unwrap()).into_owned();
            assert_eq!(
                reply.contains("resource_exhausted"),
                enforce && index > 0,
                "{index}"
            );
        }

        let sql = rusqlite::Connection::open(&ledger_path).unwrap();
        if observe.is_none() {
            let tables: i64 = sql
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name='gateway_intercept_trace'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(tables, 0);
            return;
        }
        let mut statement = sql
            .prepare("SELECT record FROM gateway_intercept_trace ORDER BY ordinal")
            .unwrap();
        let records: Vec<String> = statement
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        for record in &records {
            assert!(!record.contains("private-") && !record.contains(&secret));
        }
        let outcomes: Vec<String> = records
            .iter()
            .map(|r| serde_json::from_str::<Value>(r).unwrap()["outcome"].as_str().unwrap().into())
            .collect();
        let expected: &[&str] = if enforce {
            &["allow", "deny", "deny"]
        } else {
            &["allow", "would_deny", "allow", "would_deny", "allow"]
        };
        assert_eq!(outcomes, expected);
        assert!(sql.execute("DELETE FROM gateway_intercept_trace", []).is_err());
    })
    .join()
    .unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn intercept_enforce_refuses_over_budget_dispatch_before_the_provider() {
    intercepted(0x79, Some(false)).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn intercept_observe_records_would_deny_and_dispatches() {
    intercepted(0x7b, Some(true)).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn intercept_absent_leaves_dispatch_unchanged() {
    intercepted(0x7d, None).await;
}
