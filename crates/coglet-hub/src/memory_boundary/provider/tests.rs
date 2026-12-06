//! Actual Session + TCP + sole-Store composition with SYNTHETIC remaining
//! authority. Not original-child/native/private installed qualification.
use super::*;
mod capacity;
mod exclusive;
mod faults;
mod lifecycle;
use crate::{Kernel, operator::service::Service};
use coglet_proto::{
    signing,
    transport::{ALPN, Role, Session},
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

struct Fixture {
    root: tempfile::TempDir,
    store: Store,
    capacity: Arc<Capacity>,
    w: Witness,
    intent: Intent,
    hub: Endpoint,
    device: Endpoint,
    remote: Session,
    serving: tokio::task::JoinHandle<()>,
    service: Arc<Service>,
    pin: CurrentSession,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.serving.abort();
    }
}
impl Fixture {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let make = || async {
            Endpoint::builder(presets::Minimal)
                .clear_ip_transports()
                .bind_addr("127.0.0.1:0")
                .unwrap()
                .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
                .alpns(vec![ALPN.to_vec()])
                .bind()
                .await
                .unwrap()
        };
        let hub = make().await;
        let device = make().await;
        let kernel = Kernel::open(root.path(), hub.id(), Arc::new(|| Some(10))).unwrap();
        kernel.open_window(Duration::from_secs(60)).await.unwrap();
        let invite = kernel
            .invite(device.id(), Duration::from_secs(60), vec![])
            .await
            .unwrap();
        let address = iroh::EndpointAddr::new(hub.id()).with_ip_addr(hub.bound_sockets()[0]);
        let (out, inc) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(device.connect(address, ALPN), async {
                hub.accept().await.unwrap().await.unwrap()
            })
        })
        .await
        .expect("bounded actual loopback Session setup");
        let remote = Session::new(out.unwrap(), device.id(), Role::Device).unwrap();
        let local = Session::new(inc, hub.id(), Role::Hub).unwrap();
        let serving_session = local.clone();
        let serving_kernel = kernel.clone();
        let serving = tokio::spawn(async move {
            let _ = serving_session.serve(Arc::new(serving_kernel)).await;
        });
        let reply=remote.request(json!({"method":"hub.enroll","target":null,"correlation_id":"11".repeat(16),"timeout_ms":5000,"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await.unwrap();
        assert_eq!(reply["type"], "reply");
        let service = Arc::new(Service::unprovisioned(kernel));
        service.attach(local).unwrap();
        let pin = service
            .pin_gateway_session(&device.id().to_string())
            .unwrap();
        let path = root.path().join("kernel.db");
        let mut store = Store::open(&path).unwrap();
        let authority = Authority::open(&path).unwrap();
        let owner = SecretKey::generate();
        let target = format!("coglet:{}", owner.public());
        let scope = Scope {
            actor: format!("hub:{}", hub.id()),
            ticket: None,
        };
        let grant = Grant {
            method: "hub.inbox".into(),
            target: Some(target.clone()),
            generation: 1,
            expires: 1000,
        };
        authority.open_window(Duration::from_secs(60)).unwrap();
        let invite = authority
            .issue_invite(hub.id(), Duration::from_secs(60), vec![grant.clone()])
            .unwrap();
        authority.enroll(hub.id(), Some(&invite)).unwrap();
        authority.provision_scope(hub.id(), &scope, &grant).unwrap();
        let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.id().to_string(),"device":device.id().to_string(),"generation":1,"expires":1000,"methods":["hub.inbox"]});
        let signature = owner.sign(&signing::preimage("delegation", &statement).unwrap());
        authority.accept_delegation(hub.id(),device.id(),&target,&json!({"statement":statement,"signer":owner.public().to_string(),"signature":hex::encode(signature.to_bytes())}),||Some(10)).unwrap();
        let w = Witness {
            hub: hub.id(),
            device: device.id(),
            target,
            scope,
            grant,
            delegation_generation: 1,
        };
        let purpose = Purpose::ProviderDisclosure {
            provider: "synthetic-pool".into(),
        };
        let source = SourceBinding {
            source: "synthetic".into(),
            target: w.target.clone(),
            owner: "synthetic".into(),
            scope: "synthetic".into(),
            generation: 1,
        };
        store.memory_bind_source(&source).unwrap();
        store
            .memory_provision_grant(
                &AccessGrant {
                    source: source.clone(),
                    actor: w.scope.actor.clone(),
                    purpose: purpose.clone(),
                    generation: 1,
                    expires_unix_s: 1000,
                },
                Some(10),
            )
            .unwrap();
        store
            .memory_append_dependencies(&w, &purpose, &[source], Some(10))
            .unwrap();
        let intent = Intent {
            id: "ab".repeat(16),
            command_digest: "cd".repeat(32),
            corpus_revision: "ef".repeat(32),
            deadline_unix_s: 100,
            purpose,
        };
        store.memory_admit(&w, &intent, Some(11)).unwrap();
        let mut tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        initialize(&mut tx).unwrap();
        transaction::set_budget(&mut tx, &w.target, 10000).unwrap();
        tx.commit().unwrap();
        Self {
            root,
            store,
            capacity: Arc::new(Capacity::new(1).unwrap()),
            w,
            intent,
            hub,
            device,
            remote,
            serving,
            service,
            pin,
        }
    }
    fn call(&self) -> Call {
        Call {
            coglet: self.w.target.clone(),
            provider: "synthetic-pool".into(),
            ceiling: 2000,
            request: json!({"id":"ac".repeat(16),"correlation_id":self.intent.id,"capability":"llm.complete","model":"small","input":{"prompt":"synthetic provider owner proof"}}),
        }
    }
    fn exposure(&self) -> (String, i64, i64) {
        self.store.db.query_row("SELECT requests.state,accounts.spent,accounts.reserved FROM requests JOIN accounts USING(coglet)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
}
struct Synthetic {
    deny: Option<Phase>,
    phases: std::cell::RefCell<Vec<Phase>>,
    retain_count: std::cell::Cell<u64>,
    fail_after_retain: bool,
}
impl Synthetic {
    fn healthy() -> Self {
        Self {
            deny: None,
            phases: Default::default(),
            retain_count: Default::default(),
            fail_after_retain: false,
        }
    }
}
// SAFETY: Test-only synthetic check, explicitly NOT an installed implementation.
unsafe impl RemainingAuthority for Synthetic {
    fn check(&mut self, _tx: &Transaction<'_>, phase: Phase) -> Result<()> {
        self.phases.borrow_mut().push(phase);
        if phase == Phase::Retain {
            self.retain_count.set(self.retain_count.get() + 1);
        }
        if self.deny == Some(phase) || (self.fail_after_retain && self.retain_count.get() == 2) {
            return Err(Error::Denied);
        }
        Ok(())
    }
    fn pins(&self) -> Result<serde_json::Value> {
        Ok(json!({"synthetic-not-child-runtime-authority":1}))
    }
}
fn config(port: u16) -> HttpConfig {
    HttpConfig {
        api: Api::OpenAi,
        endpoint: format!("http://127.0.0.1:{port}/v1/chat/completions"),
        model: "fixture".into(),
        secret_name: "synthetic-reference".into(),
        max_output_tokens: 5,
        max_prompt_bytes: 64,
        input_micro_per_token: 1,
        output_micro_per_token: 1,
        timeout: Duration::from_secs(5),
    }
}
fn control(stop: &AtomicBool) -> Control<'_> {
    Control {
        deadline: Instant::now() + Duration::from_secs(10),
        cancelled: stop,
    }
}
fn server(
    before_reply: impl FnOnce() + Send + 'static,
    body: Vec<u8>,
) -> (u16, std::thread::JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut part = [0; 4096];
        loop {
            let n = socket.read(&mut part).unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&part[..n]);
            if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = std::str::from_utf8(&bytes[..i]).unwrap();
                let len: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("Content-Length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                if bytes.len() >= i + 4 + len {
                    break;
                }
            }
        }
        before_reply();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = socket.write_all(head.as_bytes());
        let _ = socket.write_all(&body);
        bytes
    });
    (port, task)
}
fn body() -> Vec<u8> {
    serde_json::to_vec(&json!({"choices":[{"message":{"content":"synthetic answer"}}],"usage":{"prompt_tokens":2,"completion_tokens":3}})).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_actual_session_tcp_retention_reopen_and_no_resend() {
    let mut f = Fixture::new().await;
    let call = f.call();
    let stop = AtomicBool::new(false);
    let mut auth = Synthetic::healthy();
    let path = f.root.path().join("kernel.db");
    let read_path = path.clone();
    let (port, task) = server(
        move || {
            let db = Connection::open(read_path).unwrap();
            let (state, reserved): (String, i64) = db
                .query_row(
                    "SELECT state,reserved FROM requests JOIN accounts USING(coglet)",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(
                (state.as_str(), reserved),
                ("uncertain", 2000),
                "claim committed BEFORE actual HTTP request"
            );
        },
        body(),
    );
    let secrets = std::cell::Cell::new(0);
    let mut secret = |_: &str| {
        secrets.set(secrets.get() + 1);
        Ok("synthetic-secret-canary".into())
    };
    assert_eq!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(port),
            &mut secret,
            &control(&stop),
            &mut auth,
            &|| Some(12)
        )
        .unwrap(),
        Outcome::Retained
    );
    let bytes = task.join().unwrap();
    assert!(
        std::str::from_utf8(&bytes)
            .unwrap()
            .contains("synthetic provider owner proof")
    );
    assert_eq!(f.exposure(), ("terminal".into(), 5, 0));
    assert_eq!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(port),
            &mut secret,
            &control(&stop),
            &mut auth,
            &|| Some(13)
        )
        .unwrap(),
        Outcome::Existing
    );
    assert_eq!(
        secrets.get(),
        1,
        "existing claim never resolves secret or opens socket"
    );
    let db = Connection::open(path).unwrap();
    let reply: Vec<u8> = db
        .query_row("SELECT reply FROM requests", [], |r| r.get(0))
        .unwrap();
    assert!(!reply.is_empty());
    let audit: String = db
        .query_row("SELECT group_concat(record) FROM audit", [], |r| r.get(0))
        .unwrap();
    for private in [
        "synthetic-secret-canary",
        "synthetic answer",
        "synthetic provider owner proof",
    ] {
        assert!(!audit.contains(private));
    }
    assert!(auth.phases.borrow().contains(&Phase::Write));
    assert!(auth.phases.borrow().contains(&Phase::Read));
    assert_eq!(auth.retain_count.get(), 2);
    // Keep actual transport owners live through all operations.
    assert_eq!(f.remote.peer(), f.hub.id());
    assert_ne!(f.device.id(), f.hub.id());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_secret_revoke_before_connect_retains_original_exposure() {
    let mut f = Fixture::new().await;
    let call = f.call();
    let stop = AtomicBool::new(false);
    let mut auth = Synthetic::healthy();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let path = f.root.path().join("kernel.db");
    let mut secret = |_: &str| {
        let authority = Authority::open(&path).unwrap();
        authority.revoke_peer(f.w.hub).unwrap();
        Ok("credential-unique-canary-7df4".into())
    };
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(port),
            &mut secret,
            &control(&stop),
            &mut auth,
            &|| Some(12)
        ),
        Err(RunError::Uncertain)
    ));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_late_retention_refusal_rolls_back_settlement_no_resend() {
    let mut f = Fixture::new().await;
    let call = f.call();
    let stop = AtomicBool::new(false);
    let mut auth = Synthetic {
        fail_after_retain: true,
        ..Synthetic::healthy()
    };
    let (port, task) = server(|| {}, body());
    let mut secret = |_: &str| Ok("credential-unique-canary-7df4".into());
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(port),
            &mut secret,
            &control(&stop),
            &mut auth,
            &|| Some(12)
        ),
        Err(RunError::Uncertain)
    ));
    assert!(!task.join().unwrap().is_empty());
    assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
    assert_eq!(
        auth.retain_count.get(),
        2,
        "actual post-retention authority refusal reached"
    );
    let receipt: Option<Vec<u8>> = f
        .store
        .db
        .query_row("SELECT reply FROM requests", [], |r| r.get(0))
        .unwrap();
    assert!(receipt.is_none());
    assert_eq!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(port),
            &mut secret,
            &control(&stop),
            &mut Synthetic::healthy(),
            &|| Some(13)
        )
        .unwrap(),
        Outcome::Existing
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_reply_expiry_and_missing_usage_remain_uncertain() {
    for malformed in [false, true] {
        let mut f = Fixture::new().await;
        let call = f.call();
        let stop = AtomicBool::new(false);
        let mut auth = Synthetic::healthy();
        let time = Arc::new(AtomicU64::new(12));
        let next = time.clone();
        let (port, task) = server(
            move || {
                if !malformed {
                    next.store(100, Ordering::SeqCst);
                }
            },
            if malformed {
                b"{\"choices\":[]}".to_vec()
            } else {
                body()
            },
        );
        let mut secret = |_: &str| Ok("credential-unique-canary-7df4".into());
        assert!(matches!(
            run(
                &f.capacity,
                &mut f.store,
                &f.pin,
                &f.w,
                &f.intent,
                &call,
                config(port),
                &mut secret,
                &control(&stop),
                &mut auth,
                &|| Some(time.load(Ordering::SeqCst))
            ),
            Err(RunError::Uncertain)
        ));
        assert!(!task.join().unwrap().is_empty());
        assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_configuration_rebinding_and_session_loss_cannot_resend() {
    let mut f = Fixture::new().await;
    let call = f.call();
    let stop = AtomicBool::new(false);
    let mut auth = Synthetic::healthy();
    let mut failed_secret = |_: &str| Err("no secret".into());
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(1),
            &mut failed_secret,
            &control(&stop),
            &mut auth,
            &|| Some(12)
        ),
        Err(RunError::Uncertain)
    ));
    let mut forbidden = |_: &str| -> coglet_llm::Result<String> { panic!("no repeated secret") };
    let mut changed = config(1);
    changed.model = "changed".into();
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            changed,
            &mut forbidden,
            &control(&stop),
            &mut auth,
            &|| Some(13)
        ),
        Err(RunError::NotClaimed)
    ));
    f.service.detach(f.device.id(), 0);
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(1),
            &mut forbidden,
            &control(&stop),
            &mut auth,
            &|| Some(13)
        ),
        Err(RunError::NotClaimed)
    ));
    assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
}
