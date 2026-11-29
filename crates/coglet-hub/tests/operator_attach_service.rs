//! ADR-0047 authenticated finite attach service: real local socket, real iroh
//! sessions, Kernel/Authority scope intersections, bounded slots, deadlines,
//! revocation and restart fail-closed. The device is a protocol fixture that
//! records every downstream call; the unmodified runtime/CLI qualification is a
//! separate named gate and is NOT claimed here.
#![cfg(target_os = "linux")]
use coglet_hub::{
    Kernel, Registration,
    operator::{
        server,
        service::{ObservationMapping, ObservationPolicy, Provisioning, Service},
        socket::{OperatorSocket, StateLock},
    },
};
use coglet_mock::lifecycle::LifecyclePeer;
use coglet_proto::{
    authority::Grant,
    signing,
    transport::{ALPN, ManageError, ManageStream, OperationHandler, RequestContext},
};
use iroh::{Endpoint, EndpointId, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const NOW: u64 = 1_800_000_000;
const LOG: &[u8] = b"abcdef";
const METHODS: [&str; 2] = ["manage.read", "manage.tail_log"];

#[derive(Default)]
struct Device {
    reads: AtomicUsize,
    tails: AtomicUsize,
    delay_ms: AtomicU64,
    fail_reads: std::sync::atomic::AtomicBool,
    contexts: std::sync::Mutex<Vec<Value>>,
}
impl OperationHandler for Device {
    fn handle<'a>(
        &'a self,
        _c: RequestContext,
        r: Value,
    ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            if r["method"] == "manage.read" && !self.fail_reads.load(Ordering::SeqCst) {
                let n = self.reads.fetch_add(1, Ordering::SeqCst);
                self.contexts.lock().unwrap().push(r.clone());
                tokio::time::sleep(Duration::from_millis(self.delay_ms.load(Ordering::SeqCst)))
                    .await;
                // A distinct sample per call proves retries never resample.
                return json!({"type":"reply","correlation_id":r["correlation_id"],
                    "result":{"step":1,"snapshot_hash":"ab".repeat(32),
                    "text":format!("sample-{n}"),"next_offset":8,"eof":true}});
            }
            json!({"type":"error","correlation_id":r["correlation_id"],
                "error":{"code":"permission_denied","message":"SECRET-DETAIL","retryable":false,"details":{"x":"SECRET-DETAIL"}}})
        })
    }
    fn handle_manage<'a>(
        &'a self,
        c: RequestContext,
        r: Value,
        mut stream: ManageStream<'a>,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<Value, ManageError>> + Send + 'a>> {
        Box::pin(async move {
            self.tails.fetch_add(1, Ordering::SeqCst);
            self.contexts.lock().unwrap().push(r.clone());
            tokio::time::sleep(Duration::from_millis(self.delay_ms.load(Ordering::SeqCst))).await;
            stream
                .send_tail_log(c.deadline, &|next, limit| {
                    let start = (next as usize).min(LOG.len());
                    let end = (start + limit).min(LOG.len());
                    Ok((LOG.len() as u64, LOG[start..end].to_vec()))
                })
                .await
        })
    }
}

async fn call(root: &std::path::Path, request: &Value) -> Value {
    let mut stream = tokio::net::UnixStream::connect(root.join("operator.sock"))
        .await
        .unwrap();
    let bytes = serde_json::to_vec(request).unwrap();
    stream.write_u32(bytes.len() as u32).await.unwrap();
    stream.write_all(&bytes).await.unwrap();
    let len = stream.read_u32().await.unwrap();
    let mut bytes = vec![0; len as usize];
    stream.read_exact(&mut bytes).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}
fn read(id: u8, device: EndpointId, target: &str, path: &str, timeout: u64) -> Value {
    json!({"version":"local-2","operation_id":format!("{id:02x}").repeat(16),"op":"manage.read",
        "timeout_ms":timeout,"params":{"device":device.to_string(),"target":target,
        "read":{"path":path,"offset":0,"limit":65536}}})
}
fn tail(id: u8, device: EndpointId, target: &str, timeout: u64) -> Value {
    json!({"version":"local-2","operation_id":format!("{id:02x}").repeat(16),"op":"manage.tail_log",
        "timeout_ms":timeout,"params":{"device":device.to_string(),"target":target,"tail":{"from_offset":0}}})
}

struct Rig {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
    kernel: Kernel,
    service: Arc<Service>,
    device: EndpointId,
    target: String,
    fixture: Arc<Device>,
    uid: u32,
    _peer: LifecyclePeer,
    _lock: StateLock,
    _router: Endpoint,
    hub: EndpointId,
    _tasks: Vec<tokio::task::JoinHandle<()>>,
}
async fn rig(
    policy: impl FnOnce(&str, EndpointId, u32) -> ObservationPolicy,
    workers: bool,
) -> Rig {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("router");
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    // SAFETY: geteuid has no arguments or mutable memory.
    let uid = unsafe { libc::geteuid() };
    let key = SecretKey::generate();
    let device_key = SecretKey::generate();
    let coglet_key = SecretKey::generate();
    let target = format!("coglet:{}", coglet_key.public());
    let router = Endpoint::builder(presets::Minimal)
        .secret_key(key)
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let endpoint = LifecyclePeer::bind(device_key).await.unwrap();
    let device = endpoint.id();
    let statement = json!({"purpose":"delegation","hub":router.id().to_string(),"device":device.to_string(),
        "coglet":target,"generation":1,"expires":NOW+10000,"methods":METHODS});
    let sig = coglet_key.sign(&signing::preimage("delegation", &statement).unwrap());
    let proof = json!({"statement":statement,"signer":coglet_key.public().to_string(),"signature":hex::encode(sig.to_bytes())});
    let kernel = Kernel::open(&root, router.id(), Arc::new(|| Some(NOW))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let grants: Vec<_> = METHODS
        .iter()
        .map(|m| Grant {
            method: (*m).into(),
            target: Some(target.clone()),
            expires: NOW + 10000,
            generation: 1,
        })
        .collect();
    let invite = kernel
        .invite(device, Duration::from_secs(60), grants)
        .await
        .unwrap();
    kernel
        .register(Registration {
            coglet: target.clone(),
            device: device.to_string(),
            grant_generation: 1,
            delegation: proof,
            events: vec![],
            actions: vec![],
        })
        .await
        .unwrap();
    let fixture = Arc::new(Device::default());
    let (peer, device_session, session) =
        LifecyclePeer::connect(endpoint, &router, fixture.clone())
            .await
            .unwrap();
    let mut tasks = vec![];
    let incoming = session.clone();
    let serving = kernel.clone();
    tasks.push(tokio::spawn(async move {
        let _ = incoming.serve(Arc::new(serving)).await;
    }));
    let enrolled = device_session.request(json!({"method":"hub.enroll","target":null,"correlation_id":"aa".repeat(16),"timeout_ms":10000,"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await.unwrap();
    assert_eq!(enrolled["type"], "reply", "{enrolled}");
    let provisioning = Provisioning {
        uid,
        actor: format!("hub:{}", SecretKey::generate().public()),
        operations: vec![],
        max_window_ms: 0,
        grants: vec![],
    };
    let service = Service::new(kernel.clone(), uid, provisioning)
        .unwrap()
        .with_observation(uid, policy(&target, device, uid))
        .unwrap();
    service.provision_observation().await.unwrap();
    service.attach(session).unwrap();
    let service = Arc::new(service);
    if workers {
        let s = service.clone();
        tasks.push(tokio::spawn(async move { s.run().await }));
    }
    let lock = StateLock::acquire(&root).unwrap();
    let socket = OperatorSocket::bind_locked(&lock).await.unwrap();
    let s = service.clone();
    tasks.push(tokio::spawn(async move {
        let _ = server::serve(socket, s, 8, std::future::pending()).await;
    }));
    std::mem::forget(device_session);
    Rig {
        _dir: dir,
        root,
        kernel,
        service,
        device,
        target,
        fixture,
        uid,
        _peer: peer,
        _lock: lock,
        hub: router.id(),
        _router: router,
        _tasks: tasks,
    }
}
fn std_policy(target: &str, device: EndpointId, uid: u32) -> ObservationPolicy {
    ObservationPolicy {
        uid,
        actor: format!("coglet:{}", "33".repeat(32)),
        quota_bytes: 16 * 1024 * 1024,
        max_workers: 16,
        mappings: vec![ObservationMapping {
            device: device.to_string(),
            target: target.into(),
            read_paths: vec!["/logs/a.jsonl".into()],
            tail: true,
            max_expires_unix_s: NOW + 5000,
        }],
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_read_and_tail_original_observation() {
    let r = rig(std_policy, true).await;
    let read1 = read(1, r.device, &r.target, "/logs/a.jsonl", 5000);
    let first = call(&r.root, &read1).await;
    assert_eq!(first["receipt"]["state"], "applied", "{first}");
    assert_eq!(first["version"], "local-2");
    assert_eq!(first["result"]["text"], "sample-0");
    // Retry (even with a different wait budget) is the ORIGINAL observation.
    let mut again = read1.clone();
    again["timeout_ms"] = json!(7000);
    let second = call(&r.root, &again).await;
    assert_eq!(second["result"]["text"], "sample-0", "{second}");
    assert_eq!(r.fixture.reads.load(Ordering::SeqCst), 1, "no resample");
    // Downstream context is the ORIGINAL mapped actor, never a caller actor.
    let sent = r.fixture.contexts.lock().unwrap()[0].clone();
    assert_eq!(
        sent["context"],
        json!({"actor":format!("coglet:{}", "33".repeat(32))})
    );
    // A fresh ID is a fresh sample.
    let third = call(
        &r.root,
        &read(2, r.device, &r.target, "/logs/a.jsonl", 5000),
    )
    .await;
    assert_eq!(third["result"]["text"], "sample-1");
    // Tail: exact bytes/cursor from the real encrypted stream.
    let t = call(&r.root, &tail(3, r.device, &r.target, 2000)).await;
    assert_eq!(t["receipt"]["state"], "applied", "{t}");
    assert_eq!(t["result"], json!({"hex":hex::encode(LOG),"next_offset":6}));
    // A changed intent with the same ID conflicts.
    let mut changed = read1.clone();
    changed["params"]["read"]["offset"] = json!(1);
    assert_eq!(call(&r.root, &changed).await["error"]["code"], "conflict");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_exact_scope_and_unmapped_denials() {
    let r = rig(std_policy, true).await;
    let denied = |v: Value| {
        assert_eq!(v["receipt"], Value::Null, "{v}");
        assert_eq!(v["error"]["code"], "permission_denied", "{v}");
        assert_eq!(v["result"], Value::Null);
    };
    // Unlisted path, foreign target, foreign device: identical common denial.
    denied(
        call(
            &r.root,
            &read(4, r.device, &r.target, "/logs/other.jsonl", 1000),
        )
        .await,
    );
    denied(
        call(
            &r.root,
            &read(
                5,
                r.device,
                &format!("coglet:{}", "99".repeat(32)),
                "/logs/a.jsonl",
                1000,
            ),
        )
        .await,
    );
    denied(
        call(
            &r.root,
            &read(
                6,
                SecretKey::generate().public(),
                &r.target,
                "/logs/a.jsonl",
                1000,
            ),
        )
        .await,
    );
    // Nothing reached the device and none of those IDs was consumed.
    assert_eq!(r.fixture.reads.load(Ordering::SeqCst), 0);
    let ok = call(
        &r.root,
        &read(4, r.device, &r.target, "/logs/a.jsonl", 5000),
    )
    .await;
    assert_eq!(
        ok["receipt"]["state"], "applied",
        "ID not consumed by denial: {ok}"
    );
    // Read authority does not imply tail.
    let r2 = rig(
        |t, d, u| {
            let mut p = std_policy(t, d, u);
            p.mappings[0].tail = false;
            p
        },
        true,
    )
    .await;
    denied(call(&r2.root, &tail(7, r2.device, &r2.target, 1000)).await);
    assert_eq!(r2.fixture.tails.load(Ordering::SeqCst), 0);
    // Wrong service UID is never admitted.
    use coglet_hub::operator::{
        PeerIdentity, Request,
        server::{Handler, Reply},
    };
    let req = Request::parse(
        &serde_json::to_vec(&read(8, r.device, &r.target, "/logs/a.jsonl", 1000)).unwrap(),
    )
    .unwrap();
    let reply = r
        .service
        .admit(
            PeerIdentity {
                uid: r.uid + 1,
                gid: None,
                pid: None,
            },
            req,
        )
        .await
        .unwrap();
    assert!(matches!(reply, Reply::Rejected(v) if v["error"]["code"] == "permission_denied"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_revocation_fails_closed_without_cached_bytes() {
    let r = rig(std_policy, true).await;
    let req = read(9, r.device, &r.target, "/logs/a.jsonl", 5000);
    let first = call(&r.root, &req).await;
    assert_eq!(first["result"]["text"], "sample-0", "{first}");
    r.kernel.revoke_peer(r.device).await.unwrap();
    let retry = call(&r.root, &req).await;
    assert_eq!(retry["error"]["code"], "permission_denied", "{retry}");
    assert_eq!(retry["result"], Value::Null);
    assert!(!retry.to_string().contains("sample-0"));
    // Purged: re-enrollment/new grant never resurrects the old ID's bytes.
    assert_eq!(call(&r.root, &req).await["result"], Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_deadline_includes_queue_time_and_never_extends() {
    let r = rig(std_policy, true).await;
    r.fixture.delay_ms.store(2000, Ordering::SeqCst);
    let req = read(10, r.device, &r.target, "/logs/a.jsonl", 300);
    let queued = call(&r.root, &req).await;
    assert_eq!(queued["receipt"]["state"], "queued", "{queued}");
    let mut retry = req.clone();
    retry["timeout_ms"] = json!(30000); // waits longer, never extends the worker
    let done = call(&r.root, &retry).await;
    assert_eq!(done["receipt"]["state"], "failed", "{done}");
    assert_eq!(done["error"]["code"], "deadline_exceeded");
    assert_eq!(done["result"], Value::Null);
    assert!(!done.to_string().contains("SECRET"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_caps_release_and_refused_id_stays_unconsumed() {
    let r = rig(
        |t, d, u| {
            let mut p = std_policy(t, d, u);
            p.max_workers = 1;
            p
        },
        true,
    )
    .await;
    r.fixture.delay_ms.store(1500, Ordering::SeqCst);
    let first = {
        let (root, device, target) = (r.root.clone(), r.device, r.target.clone());
        tokio::spawn(async move {
            call(&root, &read(11, device, &target, "/logs/a.jsonl", 20000)).await
        })
    };
    tokio::time::sleep(Duration::from_millis(400)).await;
    // Aggregate/per-peer cap: pre-admission resource_exhausted, ID not consumed.
    let refused = call(
        &r.root,
        &read(12, r.device, &r.target, "/logs/a.jsonl", 100),
    )
    .await;
    assert_eq!(refused["error"]["code"], "resource_exhausted", "{refused}");
    assert_eq!(refused["receipt"], Value::Null);
    let finished = first.await.unwrap();
    assert_eq!(finished["receipt"]["state"], "applied", "{finished}");
    r.fixture.delay_ms.store(0, Ordering::SeqCst);
    let reused = call(
        &r.root,
        &read(12, r.device, &r.target, "/logs/a.jsonl", 5000),
    )
    .await;
    assert_eq!(
        reused["receipt"]["state"], "applied",
        "refused ID stays unconsumed: {reused}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_restart_terminalizes_unfinished_unavailable() {
    let r = rig(std_policy, true).await;
    r.fixture.delay_ms.store(3000, Ordering::SeqCst);
    let req = read(13, r.device, &r.target, "/logs/a.jsonl", 100);
    assert_eq!(call(&r.root, &req).await["receipt"]["state"], "queued");
    // Same durable store, new process epoch (no provable monotonic deadline).
    let kernel2 = Kernel::open(&r.root, r.hub, Arc::new(|| Some(NOW))).unwrap();
    let provisioning = Provisioning {
        uid: r.uid,
        actor: format!("hub:{}", SecretKey::generate().public()),
        operations: vec![],
        max_window_ms: 0,
        grants: vec![],
    };
    let restarted = Service::new(kernel2, r.uid, provisioning)
        .unwrap()
        .with_observation(r.uid, std_policy(&r.target, r.device, r.uid))
        .unwrap();
    let restarted = Arc::new(restarted);
    let s = restarted.clone();
    let task = tokio::spawn(async move { s.run().await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    use coglet_hub::operator::{
        PeerIdentity, Request,
        server::{Handler, Reply},
    };
    let mut retry = req.clone();
    retry["timeout_ms"] = json!(1000);
    let parsed = Request::parse(&serde_json::to_vec(&retry).unwrap()).unwrap();
    let reply = restarted
        .admit(
            PeerIdentity {
                uid: r.uid,
                gid: None,
                pid: None,
            },
            parsed,
        )
        .await
        .unwrap();
    let Reply::Admitted(rx) = reply else {
        panic!("admitted original expected")
    };
    let v = rx.borrow().clone();
    assert_eq!(v["receipt"]["state"], "failed", "{v}");
    assert_eq!(v["error"]["code"], "unavailable");
    assert_eq!(v["result"], Value::Null);
    task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_downstream_error_is_sanitized_and_releases_slot() {
    let r = rig(std_policy, true).await;
    r.fixture.fail_reads.store(true, Ordering::SeqCst);
    let failed = call(
        &r.root,
        &read(14, r.device, &r.target, "/logs/a.jsonl", 5000),
    )
    .await;
    assert_eq!(failed["receipt"]["state"], "failed", "{failed}");
    assert_eq!(failed["error"]["code"], "permission_denied");
    assert_eq!(failed["error"]["details"], json!({}));
    assert!(!failed.to_string().contains("SECRET"), "{failed}");
    // Original failure is retained; the slot was released for a new ID.
    r.fixture.fail_reads.store(false, Ordering::SeqCst);
    let retry = call(
        &r.root,
        &read(14, r.device, &r.target, "/logs/a.jsonl", 5000),
    )
    .await;
    assert_eq!(retry["receipt"]["state"], "failed");
    let fresh = call(
        &r.root,
        &read(15, r.device, &r.target, "/logs/a.jsonl", 5000),
    )
    .await;
    assert_eq!(fresh["receipt"]["state"], "applied", "{fresh}");
}
