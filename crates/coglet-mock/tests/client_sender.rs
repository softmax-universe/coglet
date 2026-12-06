//! Shared production Service sender qualification on reference and MockHub
//! listeners over encrypted iroh. The device below is a SCRIPTED wire observer,
//! not DeviceHandler: these tests do not qualify runtime effects or persistence.
#![cfg(unix)]
use coglet_hub::{
    Kernel, Registration,
    operator::{
        PeerIdentity,
        service::{SenderMapping, SenderPolicy, Service},
    },
};
use coglet_mock::hub::MockHub;
use coglet_proto::{
    authority::Grant,
    signing,
    transport::{ALPN, OperationHandler, RequestContext, Role, Session},
};
use iroh::{Endpoint, EndpointAddr, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::task::JoinHandle;

const NOW: u64 = 1_800_000_000;
const METHODS: [&str; 6] = [
    "manage.write",
    "manage.pause",
    "manage.step",
    "hub.inbox",
    "hub.receipt",
    "hub.cancel",
];
const UID: u32 = 1000;
fn peer() -> PeerIdentity {
    PeerIdentity {
        uid: UID,
        gid: None,
        pid: None,
    }
}
fn actor(seed: u8) -> String {
    format!("hub:{}", SecretKey::from_bytes(&[seed; 32]).public())
}
fn ticket() -> String {
    "ab".repeat(16)
}

#[derive(Default)]
struct ScriptedDevice {
    requests: Mutex<Vec<Value>>,
    wrong_operation: std::sync::atomic::AtomicBool,
    hold_bulk: std::sync::atomic::AtomicBool,
    release_bulk: tokio::sync::Notify,
}
impl OperationHandler for ScriptedDevice {
    fn handle<'a>(
        &'a self,
        _: RequestContext,
        r: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(r.clone());
            let released = self.release_bulk.notified();
            if !matches!(r["method"].as_str(), Some("hub.receipt" | "hub.cancel"))
                && self.hold_bulk.load(std::sync::atomic::Ordering::SeqCst)
            {
                released.await;
            }
            let id = if matches!(r["method"].as_str(), Some("hub.receipt" | "hub.cancel")) {
                &r["params"]["operation_id"]
            } else {
                &r["correlation_id"]
            };
            // Deliberately scripted: only the exact received envelope is evidence.
            let cancelled = r["method"] == "hub.cancel";
            let receipt = json!({"operation_id":if self.wrong_operation.load(std::sync::atomic::Ordering::SeqCst) { json!("ff".repeat(16)) } else { id.clone() },"state":if cancelled {"cancelled"} else {"applied"},"step":if cancelled {Value::Null} else {json!(1)},"error":null});
            let result = if r["method"] == "manage.step" {
                json!({"receipt":receipt,"step":1})
            } else {
                receipt
            };
            json!({"type":"reply","correlation_id":r["correlation_id"],"result":result})
        })
    }
}
struct Task(JoinHandle<()>);
impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}
struct Reference {
    endpoint: Endpoint,
    kernel: Kernel,
    service: Arc<Service>,
    task: Task,
    _root: tempfile::TempDir,
}
enum Backend {
    Reference(Reference),
    Mock(MockHub),
}
impl Backend {
    async fn new(mock: bool) -> Self {
        let key = SecretKey::generate();
        if mock {
            return Self::Mock(
                MockHub::with_clock(key, Arc::new(|| Some(NOW)))
                    .await
                    .unwrap(),
            );
        }
        let root = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::builder(presets::Minimal)
            .secret_key(key)
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let kernel = Kernel::open(root.path(), endpoint.id(), Arc::new(|| Some(NOW))).unwrap();
        let service = Arc::new(Service::unprovisioned(kernel.clone()));
        let listener = endpoint.clone();
        let k = kernel.clone();
        let s = service.clone();
        let task = Task(tokio::spawn(async move {
            let mut tasks = tokio::task::JoinSet::new();
            while let Some(incoming) = listener.accept().await {
                let k = k.clone();
                let s = s.clone();
                let local = listener.id();
                tasks.spawn(async move {
                    let connection = incoming.await.unwrap();
                    let session = Session::new(connection, local, Role::Hub).unwrap();
                    let remote = session.peer();
                    let token = k.transport_connected(remote).await.unwrap();
                    let handler = s.connection(session.clone(), token);
                    let _ = session.serve(handler).await;
                    s.detach(remote, token);
                    k.transport_disconnected(remote, token).await.unwrap();
                });
            }
            while tasks.join_next().await.is_some() {}
        }));
        Self::Reference(Reference {
            endpoint,
            kernel,
            service,
            task,
            _root: root,
        })
    }
    fn kernel(&self) -> &Kernel {
        match self {
            Self::Reference(r) => &r.kernel,
            Self::Mock(m) => m.kernel(),
        }
    }
    fn service(&self) -> &Arc<Service> {
        match self {
            Self::Reference(r) => &r.service,
            Self::Mock(m) => m.service(),
        }
    }
    fn addr(&self) -> EndpointAddr {
        match self {
            Self::Reference(r) => r.endpoint.addr(),
            Self::Mock(m) => m.addr(),
        }
    }
    async fn close(self) {
        match self {
            Self::Mock(m) => m.shutdown_checked().await.unwrap(),
            Self::Reference(mut r) => {
                r.endpoint.close().await;
                tokio::time::timeout(Duration::from_secs(5), &mut r.task.0)
                    .await
                    .unwrap()
                    .unwrap();
            }
        }
    }
}
struct Fixture {
    backend: Backend,
    endpoint: Endpoint,
    device_task: Task,
    observer: Arc<ScriptedDevice>,
    target: String,
}
impl Fixture {
    async fn new(mock: bool, missing_step: bool) -> Self {
        let backend = Backend::new(mock).await;
        let endpoint = Endpoint::builder(presets::Minimal).bind().await.unwrap();
        let owner = SecretKey::generate();
        let target = format!("coglet:{}", owner.public());
        let hub = backend.addr().id;
        let statement = json!({"purpose":"delegation","hub":hub.to_string(),"device":endpoint.id().to_string(),"coglet":target,"generation":1,"expires":NOW+1000,"methods":METHODS});
        let delegation = json!({"signer":owner.public().to_string(),"signature":hex::encode(owner.sign(&signing::preimage("delegation", &statement).unwrap()).to_bytes()),"statement":statement});
        let grants = METHODS
            .iter()
            .filter(|m| !missing_step || **m != "manage.step")
            .map(|m| Grant {
                method: (*m).into(),
                target: Some(target.clone()),
                expires: NOW + 1000,
                generation: 1,
            })
            .collect();
        backend
            .kernel()
            .open_window(Duration::from_secs(60))
            .await
            .unwrap();
        let invite = backend
            .kernel()
            .invite(endpoint.id(), Duration::from_secs(60), grants)
            .await
            .unwrap();
        backend
            .kernel()
            .register(Registration {
                coglet: target.clone(),
                device: endpoint.id().to_string(),
                grant_generation: 1,
                delegation,
                events: vec![],
                actions: vec![],
            })
            .await
            .unwrap();
        let session = Session::new(
            endpoint.connect(backend.addr(), ALPN).await.unwrap(),
            endpoint.id(),
            Role::Device,
        )
        .unwrap();
        let observer = Arc::new(ScriptedDevice::default());
        let serving = session.clone();
        let handler = observer.clone();
        let device_task = Task(tokio::spawn(async move {
            let _ = serving.serve(handler).await;
        }));
        let enrolled = session.request(json!({"method":"hub.enroll","target":null,"params":{"invite":invite,"offer":{"versions":["2.0"]}},"correlation_id":"01".repeat(16),"timeout_ms":10000})).await.unwrap();
        assert_eq!(
            enrolled["result"]["selection"]["version"], "2.0",
            "{enrolled}"
        );
        tokio::time::timeout(Duration::from_secs(3), async {
            while backend
                .service()
                .gateway_session(&endpoint.id().to_string())
                .is_none()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let f = Self {
            backend,
            endpoint,
            device_task,
            observer,
            target,
        };
        f.backend
            .service()
            .configure_sender(f.policy())
            .await
            .unwrap();
        f
    }
    fn policy(&self) -> SenderPolicy {
        SenderPolicy {
            uid: UID,
            mappings: [
                (actor(31), None),
                (actor(31), Some(ticket())),
                (actor(32), None),
            ]
            .into_iter()
            .map(|(a, ticket)| SenderMapping {
                actor: a,
                ticket,
                device: self.endpoint.id().to_string(),
                target: self.target.clone(),
                methods: METHODS.iter().map(|s| s.to_string()).collect(),
                write_paths: vec!["/data/allowed.txt".into()],
                inbox_senders: vec![actor(33)],
                max_expires_unix_s: NOW + 1000,
            })
            .collect(),
        }
    }
    fn request(&self, method: &str, id: u8, a: &str, t: Option<&str>) -> Value {
        let mut c = json!({"actor":a});
        if let Some(t) = t {
            c["ticket"] = json!(t);
        }
        let mut r = json!({"method":method,"target":self.target,"correlation_id":format!("{id:02x}").repeat(16),"timeout_ms":10000,"params":{}});
        match method {
            "manage.write" => {
                r["params"] = c;
                r["params"]["path"] = json!("/data/allowed.txt");
                r["params"]["text"] = json!("exact client text");
                r["params"]["expected_hash"] = json!("00".repeat(32));
            }
            "hub.inbox" => {
                r["params"] = c;
                r["params"]["message"] = json!({"id":"77".repeat(16),"sender":actor(33),"event":{"source":actor(33),"seq":1,"logical_time":2,"kind":"test.message","payload":{"text":"exact"},"correlation_id":"78".repeat(16)}});
            }
            _ => {
                r["context"] = c;
                if matches!(method, "hub.receipt" | "hub.cancel") {
                    r["params"] = json!({"operation_id":"02".repeat(16)});
                }
            }
        }
        r
    }
    fn seen(&self) -> Vec<Value> {
        self.observer.requests.lock().unwrap().clone()
    }
    async fn send(&self, r: Value) -> coglet_hub::Result<Value> {
        self.backend.service().send_client(peer(), r).await
    }
    async fn denied(&self, r: Value) {
        let before = self.seen();
        assert!(
            self.send(r.clone()).await.is_err(),
            "unexpectedly admitted {r}"
        );
        assert_eq!(self.seen(), before, "denial must not reach device");
    }
    async fn close(self) {
        self.device_task.0.abort();
        self.endpoint.close().await;
        self.backend.close().await;
    }
}

async fn exercise(mock: bool) {
    let f = Fixture::new(mock, false).await;
    // All six canonical methods preserve the original envelope verbatim. Check
    // ticketed and explicitly unticketed requests independently (no substitution).
    for (i, method) in METHODS.iter().enumerate() {
        let r = f.request(method, 2 + i as u8, &actor(31), None);
        let reply = f.send(r.clone()).await.unwrap();
        assert_eq!(reply["type"], "reply", "{method}: {reply}");
        assert_eq!(f.seen().last(), Some(&r));
    }
    for (i, method) in METHODS[..4].iter().enumerate() {
        let r = f.request(method, 20 + i as u8, &actor(31), Some(&ticket()));
        assert_eq!(f.send(r.clone()).await.unwrap()["type"], "reply");
        assert_eq!(f.seen().last(), Some(&r));
    }
    for (i, method) in ["hub.receipt", "hub.cancel"].iter().enumerate() {
        let mut r = f.request(method, 24 + i as u8, &actor(31), Some(&ticket()));
        r["params"]["operation_id"] = json!("14".repeat(16)); // ticketed write ID 20
        assert_eq!(f.send(r.clone()).await.unwrap()["type"], "reply");
        assert_eq!(f.seen().last(), Some(&r));
    }
    // Repeating a mutation reconciles only the original ID and exact context;
    // no second write, inbox, pause or step can escape to the transport.
    for (i, method) in METHODS[..4].iter().enumerate() {
        for (base, t) in [(2, None), (20, Some(ticket()))] {
            let original = f.request(method, base + i as u8, &actor(31), t.as_deref());
            assert_eq!(
                f.send(original.clone()).await.unwrap()["result"]["operation_id"],
                original["correlation_id"]
            );
            let actual = f.seen().pop().unwrap();
            assert_eq!(actual["method"], "hub.receipt");
            assert_eq!(actual["params"]["operation_id"], original["correlation_id"]);
            let mut context = json!({"actor":actor(31)});
            if let Some(t) = t {
                context["ticket"] = json!(t);
            }
            assert_eq!(actual["context"], context);
        }
    }
    for method in METHODS {
        let mut missing = f.request(method, 40, &actor(31), None);
        if matches!(method, "manage.write" | "hub.inbox") {
            missing["params"].as_object_mut().unwrap().remove("actor");
        } else {
            missing["context"].as_object_mut().unwrap().remove("actor");
        }
        f.denied(missing).await;
        f.denied(f.request(method, 41, &actor(34), None)).await;
    }
    for method in ["hub.receipt", "hub.cancel"] {
        // Both actors have independent mappings/grants; ownership still refuses.
        f.denied(f.request(method, 42, &actor(32), None)).await;
        f.denied(f.request(method, 43, &actor(31), Some(&ticket())))
            .await;
    }
    let mut path = f.request("manage.write", 44, &actor(31), None);
    path["params"]["path"] = json!("/data/private.txt");
    f.denied(path).await;
    let mut source = f.request("hub.inbox", 45, &actor(31), None);
    source["params"]["message"]["sender"] = json!(actor(34));
    source["params"]["message"]["event"]["source"] = json!(actor(34));
    f.denied(source).await;
    let mut mismatch = f.request("hub.inbox", 46, &actor(31), None);
    mismatch["params"]["message"]["event"]["source"] = json!(actor(34));
    f.denied(mismatch).await;
    for alias in [
        "write",
        "pause",
        "step",
        "receipt",
        "cancel",
        "inbox",
        "manage.patch",
        "hub.stop",
    ] {
        f.denied(f.request(alias, 47, &actor(31), None)).await;
    }
    let before = f.seen();
    let mut wrong = peer();
    wrong.uid += 1;
    assert!(
        f.backend
            .service()
            .send_client(wrong, f.request("manage.pause", 48, &actor(31), None))
            .await
            .is_err()
    );
    assert_eq!(f.seen(), before);
    f.backend
        .kernel()
        .end_ticket(&actor(31), &ticket())
        .await
        .unwrap();
    for method in METHODS {
        f.denied(f.request(method, 49, &actor(31), Some(&ticket())))
            .await;
    }
    // Ending one ticket must not retire the independent unticketed mapping.
    assert_eq!(
        f.send(f.request("manage.pause", 50, &actor(31), None))
            .await
            .unwrap()["type"],
        "reply"
    );
    f.close().await;
}
async fn missing_grant(mock: bool) {
    let f = Fixture::new(mock, true).await;
    f.denied(f.request("manage.step", 2, &actor(31), None))
        .await;
    assert_eq!(
        f.send(f.request("manage.pause", 3, &actor(31), None))
            .await
            .unwrap()["type"],
        "reply"
    );
    f.close().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reference_sender_exact_context_six_methods_and_denials() {
    exercise(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mock_sender_exact_context_six_methods_and_denials() {
    exercise(true).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reference_sender_mapping_does_not_create_peer_grant() {
    missing_grant(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mock_sender_mapping_does_not_create_peer_grant() {
    missing_grant(true).await;
}

async fn wrong_operation(mock: bool) {
    let f = Fixture::new(mock, false).await;
    let original = f.request("manage.write", 2, &actor(31), None);
    f.send(original.clone()).await.unwrap();
    f.observer
        .wrong_operation
        .store(true, std::sync::atomic::Ordering::SeqCst);
    for (i, method) in METHODS.iter().enumerate() {
        let request = f.request(method, 80 + i as u8, &actor(31), None);
        assert!(
            matches!(f.send(request).await, Err(coglet_hub::Error::Invalid)),
            "{method} accepted foreign operation receipt"
        );
    }
    assert!(
        matches!(f.send(original).await, Err(coglet_hub::Error::Invalid)),
        "reconciliation accepted foreign operation receipt"
    );
    f.close().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reference_sender_rejects_foreign_operation_receipts() {
    wrong_operation(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mock_sender_rejects_foreign_operation_receipts() {
    wrong_operation(true).await;
}

async fn saturated_bulk(mock: bool) {
    use std::sync::atomic::Ordering;
    let f = Fixture::new(mock, false).await;
    f.send(f.request("manage.write", 2, &actor(31), None))
        .await
        .unwrap();
    f.observer.hold_bulk.store(true, Ordering::SeqCst);
    let mut pending = tokio::task::JoinSet::new();
    for i in 0..8 {
        let service = f.backend.service().clone();
        let request = f.request("manage.write", 90 + i, &actor(31), None);
        pending.spawn(async move { service.send_client(peer(), request).await });
        // Each actual device callback is paused, so every prior sender retains
        // its dispatch permit. Serialize first-frame classification, not sleeps.
        tokio::time::timeout(Duration::from_secs(5), async {
            while f.seen().len() < usize::from(i) + 2 {
                assert!(
                    pending.try_join_next().is_none(),
                    "held bulk send retired early"
                );
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
    assert!(matches!(
        f.send(f.request("manage.write", 99, &actor(31), None))
            .await,
        Err(coglet_hub::Error::Full)
    ));
    for (i, method) in ["hub.receipt", "hub.cancel"].iter().enumerate() {
        let request = f.request(method, 100 + i as u8, &actor(31), None);
        let reply = tokio::time::timeout(Duration::from_secs(5), f.send(request.clone()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reply["type"], "reply");
        assert_eq!(f.seen().last(), Some(&request));
    }
    assert!(
        pending.try_join_next().is_none(),
        "control completed only after bulk retired"
    );
    f.observer.hold_bulk.store(false, Ordering::SeqCst);
    f.observer.release_bulk.notify_waiters();
    while let Some(result) = pending.join_next().await {
        assert_eq!(result.unwrap().unwrap()["type"], "reply");
    }
    f.close().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reference_sender_reserved_control_survives_bulk_saturation() {
    saturated_bulk(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mock_sender_reserved_control_survives_bulk_saturation() {
    saturated_bulk(true).await;
}
