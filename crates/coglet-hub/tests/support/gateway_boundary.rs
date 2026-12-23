//! Real encrypted Session + production Boundary/Pool component controls.
//! Readiness is a synthetic Unix fixture, not native daemon qualification.
use super::*;
use std::{
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::PermissionsExt, net::UnixListener},
    },
    sync::mpsc::sync_channel,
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
async fn fence_loss(process: bool, cancel: bool) {
    let pair = binding_support::Pair::new(if process { 0x75 } else { 0x77 }, true).await;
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
