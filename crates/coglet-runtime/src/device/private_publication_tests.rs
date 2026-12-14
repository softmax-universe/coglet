//! ADR-0038 manage.read unary reply publication fence, over the REAL encrypted
//! iroh `Session -> DeviceHandler -> Authority -> runtime WAL` path. The
//! `Held` wrapper delegates every handler call and the real receiver
//! publication; it only parks `enter` (and optionally ignores cancellation) so a
//! reply can be HELD between handler return and transport write while local
//! administration changes ownership. It never grants anything itself.
//! Incremental receiver proof, not full ADR acceptance: tail tests share this
//! fixture but do not qualify a full router saga, native guest or daemon restart.
use super::*;
use coglet_proto::{
    private_ownership::{Preparation, Terms},
    signing,
    transport::{ALPN, PublicationRefused, ReplyPublication, Role, Session},
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};
use std::time::Duration;

#[path = "../private_metadata_tests.rs"]
mod metadata;
#[path = "../sole_store_publication_tests.rs"]
mod sole_store;
#[path = "../private_tail_wire_tests.rs"]
mod tail;

struct Enrollment;
#[derive(Debug, Default)]
struct PinnedProxy(Mutex<Option<std::net::SocketAddr>>);
impl iroh::endpoint::transports::PathSelector for PinnedProxy {
    fn select(
        &self,
        ctx: &iroh::endpoint::transports::PathSelectionContext<'_>,
    ) -> iroh::endpoint::transports::PathSelection {
        use iroh::endpoint::transports::{Addr, PathSelection};
        let mut selection = PathSelection::none();
        if let Some(remote) = *self.0.lock().unwrap()
            && let Some(path) = ctx
                .paths()
                .find(|p| p.network_path().remote() == Addr::Ip(remote))
        {
            selection.set(&path);
        }
        selection
    }
}
impl OperationHandler for Enrollment {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        req: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            json!({"type":"reply","correlation_id":req["correlation_id"],"result":{"selection":{"version":"2.0"},"device":ctx.peer.to_string(),"hub":ctx.local.to_string()}})
        })
    }
}

#[derive(Default)]
struct Gate {
    hold: AtomicBool,
    hold_errors: AtomicBool,
    hold_tail_return: AtomicBool,
    tail_returned_error: AtomicBool,
    released: Mutex<bool>,
    cv: std::sync::Condvar,
    entered: AtomicUsize,
    pending: AtomicUsize,
    polled: AtomicUsize,
    /// First reply poll arms `cut`; the forwarder then drops peer-to-device.
    arm_cut: AtomicBool,
    cut: Arc<AtomicBool>,
    reverse_drops: Arc<AtomicUsize>,
}
impl Gate {
    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.cv.notify_all();
    }
}

struct Held {
    inner: Arc<DeviceHandler>,
    gate: Arc<Gate>,
    honor_cancel: bool,
}
impl OperationHandler for Held {
    fn handle_manage<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
        stream: coglet_proto::transport::ManageStream<'a>,
    ) -> Pin<
        Box<
            dyn Future<Output = std::result::Result<Value, coglet_proto::transport::ManageError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let tail = request["method"] == "manage.tail_log";
            let result = self.inner.handle_manage(context, request, stream).await;
            // Park AFTER the real receiver has returned its actual cursor or
            // typed error. The publication remains in Session's SendSlot; no
            // fabricated policy, response or raw stream is introduced here.
            if tail && self.gate.hold_tail_return.load(Ordering::SeqCst) {
                self.gate
                    .tail_returned_error
                    .store(result.is_err(), Ordering::SeqCst);
                let gate = self.gate.clone();
                tokio::task::spawn_blocking(move || {
                    gate.entered.fetch_add(1, Ordering::SeqCst);
                    let released = gate.released.lock().unwrap();
                    let (released, _) = gate
                        .cv
                        .wait_timeout_while(released, Duration::from_secs(20), |r| !*r)
                        .unwrap();
                    assert!(*released, "tail handler-return hold timed out");
                })
                .await
                .unwrap();
            }
            result
        })
    }
    fn handle<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let reply = self.inner.handle(context, request).await;
            if reply.get("error").is_some() && self.gate.hold_errors.load(Ordering::SeqCst) {
                let gate = self.gate.clone();
                tokio::task::spawn_blocking(move || {
                    gate.entered.fetch_add(1, Ordering::SeqCst);
                    let released = gate.released.lock().unwrap();
                    let (released, _) = gate
                        .cv
                        .wait_timeout_while(released, Duration::from_secs(20), |r| !*r)
                        .unwrap();
                    assert!(*released, "error hold timed out");
                })
                .await
                .unwrap();
            }
            reply
        })
    }
    fn publication(
        &self,
        context: &RequestContext,
        request: &Value,
        reply: &Value,
    ) -> Option<Arc<dyn ReplyPublication>> {
        let inner = self.inner.publication(context, request, reply)?;
        Some(Arc::new(HeldPublication {
            inner,
            gate: self.gate.clone(),
            honor_cancel: self.honor_cancel,
        }))
    }
}
struct HeldPublication {
    inner: Arc<dyn ReplyPublication>,
    gate: Arc<Gate>,
    honor_cancel: bool,
}
impl ReplyPublication for HeldPublication {
    fn acknowledged(&self) {
        self.inner.acknowledged();
    }
    fn with_poll(
        &self,
        poll: &mut dyn FnMut() -> std::result::Result<(), PublicationRefused>,
    ) -> std::result::Result<(), PublicationRefused> {
        self.gate.polled.fetch_add(1, Ordering::SeqCst);
        if self.gate.arm_cut.load(Ordering::SeqCst) {
            self.gate.cut.store(true, Ordering::SeqCst);
        }
        if !self.gate.hold.load(Ordering::SeqCst) {
            return self.inner.with_poll(poll);
        }
        self.gate.entered.fetch_add(1, Ordering::SeqCst);
        let released = self.gate.released.lock().unwrap();
        let (released, _) = self
            .gate
            .cv
            .wait_timeout_while(released, Duration::from_secs(20), |r| !*r)
            .unwrap();
        if !*released {
            return Err(PublicationRefused);
        }
        drop(released);
        self.inner.with_poll(poll)
    }
    fn pending(&self) {
        self.gate.pending.fetch_add(1, Ordering::SeqCst);
    }
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        if self.honor_cancel {
            self.inner.cancelled()
        } else {
            Box::pin(std::future::pending())
        }
    }
}

fn step_request(target: &str, actor: &str) -> Value {
    json!({"method":"manage.step", "target":target, "correlation_id":"ab".repeat(16),
        "params":{}, "context":{"actor":actor}, "timeout_ms":10000})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn terminal_step_publication_and_owner_status_receipt_scope_controls() {
    let f = fixture_operation(true, false, true).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let request = step_request(&f.coglet, &f.owner);
    f.handler
        .share_service(&f.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .test_private_completion_controls(&f.owner, request["correlation_id"].as_str().unwrap());
    let positive = f.hub_session.request(request.clone()).await.unwrap();
    assert_eq!(
        positive["result"]["receipt"]["state"], "applied",
        "{positive}"
    );
    assert!(positive["result"]["step"].is_u64(), "{positive}");
    f.wait_idle().await;
    let status = json!({"method":"hub.status","target":f.coglet,"correlation_id":"aa".repeat(16),"params":{},"context":{"actor":f.owner},"timeout_ms":10000});
    let receipt = json!({"method":"hub.receipt","target":f.coglet,"correlation_id":"ac".repeat(16),"params":{"operation_id":request["correlation_id"]},"context":{"actor":f.owner},"timeout_ms":10000});
    let owner_status = f.hub_session.request(status.clone()).await.unwrap();
    assert_eq!(
        owner_status["result"]["step"], positive["result"]["step"],
        "{owner_status}"
    );
    assert_eq!(
        owner_status["result"]["error"],
        Value::Null,
        "{owner_status}"
    );
    let owner_receipt = f.hub_session.request(receipt.clone()).await.unwrap();
    assert_eq!(
        owner_receipt["result"], positive["result"]["receipt"],
        "{owner_receipt}"
    );
    f.wait_idle().await;
    let mut foreign_status = status;
    foreign_status["context"]["actor"] = json!(f.revoked);
    let mut foreign_receipt = receipt.clone();
    foreign_receipt["context"]["actor"] = json!(f.revoked);
    let mut wrong_ticket_receipt = receipt;
    wrong_ticket_receipt["context"]["ticket"] = json!(TICKET);
    let mut foreign = request.clone();
    foreign["context"]["actor"] = json!(f.revoked);
    let mut ticket = request.clone();
    ticket["context"]["ticket"] = json!(TICKET);
    for req in [
        foreign,
        ticket,
        foreign_status,
        foreign_receipt,
        wrong_ticket_receipt,
        json!({"method":"hub.receipt","target":f.coglet,"correlation_id":"ad".repeat(16),"params":{"operation_id":"ff".repeat(16)},"context":{"actor":f.owner},"timeout_ms":10000}),
    ] {
        let denied = f.hub_session.request(req).await.unwrap();
        assert_eq!(denied["error"]["code"], "permission_denied", "{denied}");
        assert!(denied.get("result").is_none(), "{denied}");
    }
    let retry = f.hub_session.request(request).await.unwrap();
    assert_eq!(
        positive, retry,
        "denial must not rewrite or rerun the operation"
    );
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn terminal_step_held_reply_does_not_survive_revoke_rebind() {
    let f = fixture_operation(false, false, true).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    f.gate.hold.store(true, Ordering::SeqCst);
    let session = f.hub_session.clone();
    let request = step_request(&f.coglet, &f.owner);
    let held = tokio::spawn(async move { session.request(request).await });
    f.wait_entered(1).await;
    let admin = f.handler.clone();
    let (coglet, source, actor) = (f.coglet.clone(), f.source.clone(), f.owner.clone());
    let unbinding =
        tokio::spawn(async move { admin.unbind_private_actor(&coglet, &source, &actor).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while f
            .handler
            .authorize_private_export(&f.coglet, &f.source, "speech.position", &f.owner)
            .is_ok()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    f.gate.release();
    assert!(finished(held).await.is_err(), "old reply was resurrected");
    unbinding.await.unwrap().unwrap();
    f.wait_idle().await;
    f.gate.hold.store(false, Ordering::SeqCst);
    let retry = f
        .hub_session
        .request(step_request(&f.coglet, &f.owner))
        .await
        .unwrap();
    assert_eq!(retry["result"]["receipt"]["state"], "applied", "{retry}");
    f.finish().await;
}

fn read(target: &str, path: &str, actor: &str, id: u64) -> Value {
    json!({"method":"manage.read","target":target,"correlation_id":format!("{id:032x}"),
        "params":{"path":path,"offset":0,"limit":4096},
        "context":{"actor":actor},"timeout_ms":10000})
}

/// Trusted clock sentinel: the handler's clock returns `None` (clock loss).
const CLOCK_LOST: u64 = u64::MAX;
const TICKET: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

/// Loopback UDP forwarder: device -> hub always; hub -> device unless `cut`.
fn forward(
    hub: std::net::SocketAddr,
    cut: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    drops: Arc<AtomicUsize>,
) -> std::net::SocketAddr {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let local = socket.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut buffer, mut device) = (vec![0u8; 65536], None);
        while !stop.load(Ordering::SeqCst) {
            let Ok((n, from)) = socket.recv_from(&mut buffer) else {
                continue;
            };
            if from == hub {
                if cut.load(Ordering::SeqCst) {
                    drops.fetch_add(1, Ordering::SeqCst);
                }
                if let (Some(device), false) = (device, cut.load(Ordering::SeqCst)) {
                    let _ = socket.send_to(&buffer[..n], device);
                }
            } else {
                device = Some(from);
                let _ = socket.send_to(&buffer[..n], hub);
            }
        }
    });
    local
}

struct Fixture {
    connection: iroh::endpoint::Connection,
    device_connection: iroh::endpoint::Connection,
    proxy: Option<std::net::SocketAddr>,
    _root: tempfile::TempDir,
    hub: Endpoint,
    device: Endpoint,
    hub_key: SecretKey,
    device_key: SecretKey,
    hub_session: Session,
    // Retain endpoint-side connection custody independently of serve tasks so
    // aborting a responder tests stream reset, not last-handle connection close.
    _device_session: Session,
    handler: Arc<DeviceHandler>,
    gate: Arc<Gate>,
    coglet: String,
    source: String,
    path: String,
    owner: String,
    revoked: String,
    clock: Arc<AtomicU64>,
    proxy_stop: Arc<AtomicBool>,
    tasks: Vec<
        tokio::task::JoinHandle<std::result::Result<(), coglet_proto::transport::TransportError>>,
    >,
}

impl Fixture {
    async fn finish(self) {
        self.proxy_stop.store(true, Ordering::SeqCst);
        for task in &self.tasks {
            task.abort();
        }
        drop(self.handler);
        self.hub.close().await;
        self.device.close().await;
    }
    async fn wait_entered(&self, n: usize) {
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while self.gate.entered.load(Ordering::SeqCst) < n {
            assert!(std::time::Instant::now() < until, "reply never held");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    async fn wait_idle(&self) {
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while self.handler.active_private_publications(&self.coglet) != 0 {
            assert!(std::time::Instant::now() < until, "registration leaked");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

async fn fixture(honor_cancel: bool) -> Fixture {
    fixture_with(honor_cancel, false).await
}

/// `cut_acks == false` (as in `fixture`): 1024-byte windows make the reply block
/// in poll_write. `cut_acks == true`: large windows let the whole reply and its
/// FIN be accepted; the device reaches the peer only through a loopback UDP
/// forwarder that, from the first reply poll on, drops every peer-to-device
/// datagram (including ACKs). No byte is acknowledged, so the transport waits in
/// SendStream::stopped() with no further write poll. Stopped by `finish`.
async fn fixture_with(honor_cancel: bool, cut_acks: bool) -> Fixture {
    fixture_operation(honor_cancel, cut_acks, false).await
}

async fn fixture_operation(honor_cancel: bool, cut_acks: bool, managed: bool) -> Fixture {
    fixture_history(honor_cancel, cut_acks, managed, true).await
}

async fn fixture_history(
    honor_cancel: bool,
    cut_acks: bool,
    managed: bool,
    private: bool,
) -> Fixture {
    fixture_tail_history(honor_cancel, cut_acks, managed, private, false).await
}

async fn fixture_tail_history(
    honor_cancel: bool,
    cut_acks: bool,
    managed: bool,
    private: bool,
    big_log: bool,
) -> Fixture {
    fixture_tail_composed(
        honor_cancel,
        cut_acks,
        managed,
        private,
        big_log,
        false,
        |h, _, _, _, _| h,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn fixture_tail_composed(
    honor_cancel: bool,
    cut_acks: bool,
    managed: bool,
    private: bool,
    big_log: bool,
    non_speech: bool,
    compose: impl FnOnce(DeviceHandler, &std::path::Path, &str, &str, &str) -> DeviceHandler,
) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let serial = NEXT.fetch_add(1, Ordering::SeqCst);
    let key = |role: &str| {
        use sha2::{Digest, Sha256};
        SecretKey::from_bytes(&Sha256::digest(format!("private-read-slice:{serial}:{role}")).into())
    };
    let (hub_key, device_key) = (key("hub"), key("device"));
    let coglet_key = SecretKey::from_bytes(&[10; 32]);
    let coglet = format!("coglet:{}", coglet_key.public());
    let owner = format!("hub:{}", hub_key.public());
    let actor_of = |n: u8| format!("hub:{}", SecretKey::from_bytes(&[n; 32]).public());
    let (revoked, granted_unbound) = (actor_of(21), actor_of(22));

    let window: u32 = if cut_acks { 1 << 20 } else { 1024 };
    let gate = Arc::new(Gate::default());
    gate.arm_cut.store(cut_acks, Ordering::SeqCst);
    let pinned = Arc::new(PinnedProxy::default());
    let endpoint = |secret: SecretKey, alpn: bool, pinned: Arc<PinnedProxy>| async move {
        let builder = Endpoint::builder(presets::Minimal)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")
            .unwrap()
            .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
            .transport_config(
                iroh::endpoint::QuicTransportConfig::builder()
                    .send_window(window.into())
                    .stream_receive_window(window.into())
                    .build(),
            )
            .secret_key(secret);
        let builder = if non_speech && cut_acks {
            builder.path_selector(pinned.clone())
        } else {
            builder
        };
        if alpn {
            builder.alpns(vec![ALPN.to_vec()]).bind().await.unwrap()
        } else {
            builder.bind().await.unwrap()
        }
    };
    let hub = endpoint(hub_key.clone(), true, pinned.clone()).await;
    let device = endpoint(device_key.clone(), false, pinned.clone()).await;
    let listener = hub.clone();
    let accepted = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
    let proxy_stop = Arc::new(AtomicBool::new(false));
    let target = if cut_acks {
        let hub_ip = *hub.addr().ip_addrs().next().expect("hub direct address");
        let via = forward(
            hub_ip,
            gate.cut.clone(),
            proxy_stop.clone(),
            gate.reverse_drops.clone(),
        );
        *pinned.0.lock().unwrap() = Some(via);
        iroh::EndpointAddr::new(hub.id()).with_ip_addr(via)
    } else {
        hub.addr()
    };
    let connection = device.connect(target, ALPN).await.unwrap();
    let hub_connection = accepted.await.unwrap();
    let device_connection = connection.clone();
    let hub_session = Session::with_clock(
        hub_connection.clone(),
        hub.id(),
        Role::Hub,
        Arc::new(|| Some(10)),
    )
    .unwrap();
    let device_session =
        Session::with_clock(connection, device.id(), Role::Device, Arc::new(|| Some(10))).unwrap();

    let authority = Authority::open(root.path().join("authority.db")).unwrap();
    authority.open_window(Duration::from_secs(30)).unwrap();
    let grants: Vec<_> = [
        "manage.read",
        "manage.step",
        "hub.status",
        "hub.receipt",
        "manage.tail_log",
    ]
    .into_iter()
    .map(|method| Grant {
        method: method.into(),
        target: Some(coglet.clone()),
        expires: 1000,
        generation: 7,
    })
    .collect();
    let invite = authority
        .issue_invite(hub.id(), Duration::from_secs(30), grants.clone())
        .unwrap();
    authority.enroll(hub.id(), Some(&invite)).unwrap();
    for grant in &grants {
        for actor in [&owner, &revoked, &granted_unbound] {
            authority
                .provision_scope(
                    hub.id(),
                    &Scope {
                        actor: actor.clone(),
                        ticket: None,
                    },
                    grant,
                )
                .unwrap();
        }
    }
    for grant in &grants {
        authority
            .provision_scope(
                hub.id(),
                &Scope {
                    actor: owner.clone(),
                    ticket: Some(TICKET.into()),
                },
                grant,
            )
            .unwrap();
    }
    let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.id().to_string(),"coglet":coglet,"generation":9,"expires":1000,"methods":["manage.read","manage.step","hub.status","hub.receipt","manage.tail_log"]});
    let proof = json!({"statement":statement,"signer":coglet_key.public().to_string(),"signature":hex::encode(coglet_key.sign(&signing::preimage("delegation",&statement).unwrap()).to_bytes())});
    authority
        .accept_delegation(hub.id(), device.id(), &coglet, &proof, || Some(10))
        .unwrap();

    let wal_root = root.path().join("wal");
    let wal = wal_root.join(digest(coglet.as_bytes())).join("state.wal");
    create_private_dir(wal.parent().unwrap()).unwrap();
    let delegation = proof.clone();
    let operation = step_request(&coglet, &owner);
    let (source, step) = if private || non_speech {
        let install = |service: &mut RuntimeService| {
            // Seed the actual current filesystem identity. A legacy Git
            // live_commit cannot produce a schema-valid 2.0 hub.status reply.
            let files: BTreeMap<String, String> = service.managed_setup()["initial_files"]
                .as_object()
                .unwrap()
                .iter()
                .filter_map(|(p, b)| {
                    p.strip_prefix("/code/")
                        .map(|p| (p.into(), b.as_str().unwrap().to_owned()))
                })
                .collect();
            let revision = coglet_proto::manage_patch::code_tree_hash(&files).unwrap();
            let entries: Vec<Value> = files
                .iter()
                .map(|(p, b)| json!({"path":p,"bytes":b}))
                .collect();
            let mut patch = json!({"revision":revision,"generation":1,"files":entries,"signature":"0".repeat(128)});
            let preimage = coglet_proto::manage_patch::Patch::from_value(patch.clone())
                .unwrap()
                .preimage(&hub_key.public().to_string(), &coglet)
                .unwrap();
            patch["signature"] = json!(hex::encode(hub_key.sign(&preimage).to_bytes()));
            let request = json!({"initial":revision,"live_commit":revision,"router":hub_key.public().to_string(),
                        "target":coglet,"patch":patch,"delegation":delegation});
            service.managed_install(&request, &"f".repeat(32)).unwrap();
            service.managed_start().unwrap();
            request
        };
        let script = json!({"calls":[],"writes":{
            "/data/derived-private":hex::encode("private-derived"),
            "/logs/derived-private":hex::encode(if big_log { "x".repeat(40000) } else { "private-log".into() })},
            "termination":"committed","usage":{"compute":10,"memory_pages":1,"wall_time_us":20,"host_bytes":0}});
        if non_speech {
            crate::execution::seed_store_history(&wal, &coglet, install, script, private)
        } else {
            crate::execution::seed_classified_history(
                &wal,
                &coglet,
                |service| {
                    install(service);
                },
                managed.then_some(&operation),
                Some(script),
            )
        }
    } else {
        (format!("surface:{}", key("unused-source").public()), 0)
    };

    let path = format!("@step/{step}");
    let config = DeviceConfig {
        hub: hub.id(),
        device: device.id(),
        wal_root: wal_root.clone(),
        quarantine: root.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":coglet,"operations":[],"resources":[]}),
        kill_switch: None,
        targets: BTreeMap::from([(
            coglet.clone(),
            TargetPin {
                contract_profile: Default::default(),
                gateway_origin: None,
                trusted_extension_catalog: non_speech.then(crate::execution::store_catalog_pin),
                trusted_extension_catalogs: None,
                trace_archive: None,
                manage: ManageLimits {
                    read_paths: vec![
                        "@step/".into(),
                        crate::heard::PATH.into(),
                        "/data/".into(),
                        "/logs/".into(),
                    ],
                    write_paths: vec![],
                },
                grant_generation: 7,
                delegation_generation: 9,
                native_schedule: None,
            },
        )]),
        adapter: None,
        profile: None,
    };
    let clock = Arc::new(AtomicU64::new(10));
    let trusted = clock.clone();
    let handler = DeviceHandler::new_for_work_recovery(
        config,
        authority.clone(),
        root.path().join("no-git-validator"),
        Arc::new(move || Some(trusted.load(Ordering::SeqCst)).filter(|t| *t != CLOCK_LOST)),
    )
    .unwrap();
    let handler = Arc::new(
        compose(handler, root.path(), &coglet, &source, &owner)
            .start_composed_receiver()
            .unwrap(),
    );
    let serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
    let held = Arc::new(Held {
        inner: handler.clone(),
        gate: gate.clone(),
        honor_cancel,
    });
    let serving_device = tokio::spawn(device_session.clone().serve(held));
    let enroll = json!({"method":"hub.enroll","target":null,"correlation_id":"01".repeat(16),"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":10000});
    assert_eq!(
        device_session.request(enroll).await.unwrap()["result"]["selection"]["version"],
        "2.0"
    );
    Fixture {
        connection: hub_connection,
        device_connection,
        proxy: *pinned.0.lock().unwrap(),
        _root: root,
        hub,
        device,
        hub_key,
        device_key,
        hub_session,
        _device_session: device_session,
        handler,
        gate,
        proxy_stop,
        coglet,
        source,
        path,
        owner,
        revoked,
        clock,
        tasks: vec![serving_hub, serving_device],
    }
}

fn client_read(
    f: &Fixture,
    id: u64,
    actor: &str,
) -> tokio::task::JoinHandle<std::result::Result<Value, coglet_proto::transport::TransportError>> {
    let session = f.hub_session.clone();
    let request = read(&f.coglet, &f.path, actor, id);
    tokio::spawn(async move { session.request(request).await })
}

async fn finished<T>(task: tokio::task::JoinHandle<T>) -> T {
    tokio::time::timeout(Duration::from_secs(15), task)
        .await
        .expect("client read never finished")
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authorized_read_publishes_through_the_fence_and_releases_registration() {
    let f = fixture(true).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let reply = f
        .hub_session
        .request(read(&f.coglet, &f.path, &f.owner, 1))
        .await
        .unwrap();
    assert!(
        reply["result"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("speech.start")),
        "{reply}"
    );
    f.wait_idle().await;

    // A reply HELD at the fence and released unchanged is delivered intact.
    f.gate.hold.store(true, Ordering::SeqCst);
    let held = client_read(&f, 2, &f.owner);
    f.wait_entered(1).await;
    assert!(!held.is_finished(), "no byte may be written while held");
    f.gate.release();
    let reply = finished(held).await.unwrap();
    assert!(
        reply["result"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("speech.start")),
        "{reply}"
    );
    f.wait_idle().await;
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn held_reply_with_old_revision_is_refused_after_revoke_and_rebind() {
    // Cancellation is ignored: only the per-poll durable revision check can stop it.
    let f = fixture(false).await;
    for actor in [&f.owner, &f.revoked] {
        f.handler
            .bind_private_actor(&f.coglet, &f.source, 1, actor)
            .await
            .unwrap();
    }
    f.gate.hold.store(true, Ordering::SeqCst);
    let held = client_read(&f, 3, &f.revoked);
    f.wait_entered(1).await;

    // Revoke durably (the unbind then waits for the held registration), then
    // rebind the same actor at the same epoch.
    let admin = f.handler.clone();
    let (coglet, source, revoked) = (f.coglet.clone(), f.source.clone(), f.revoked.clone());
    let unbinding =
        tokio::spawn(async move { admin.unbind_private_actor(&coglet, &source, &revoked).await });
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while f
        .handler
        .authorize_private_export(&f.coglet, &f.source, "speech.position", &f.revoked)
        .is_ok()
    {
        assert!(
            std::time::Instant::now() < until,
            "revocation never durable"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.revoked)
        .await
        .unwrap();
    assert!(
        f.handler
            .authorize_private_export(&f.coglet, &f.source, "speech.position", &f.revoked)
            .is_ok(),
        "the actor is bound again at the same epoch"
    );
    f.gate.release();
    // The captured pre-revocation reply is NOT resurrected: the stream is reset
    // and no frame (let alone private text) reaches the peer.
    assert!(finished(held).await.is_err());
    unbinding.await.unwrap().unwrap();
    f.wait_idle().await;

    // The rebound actor reads fresh data through a new publication.
    f.gate.hold.store(false, Ordering::SeqCst);
    let fresh = f
        .hub_session
        .request(read(&f.coglet, &f.path, &f.revoked, 4))
        .await
        .unwrap();
    assert!(
        fresh["result"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("speech.start")),
        "{fresh}"
    );
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blocked_private_read_write_releases_fences_and_resets_before_unbind() {
    let f = fixture(true).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    // Both endpoints advertised 1024-byte windows BEFORE connection. Do not
    // consume reply bytes: a real larger read reply exhausts QUIC flow credit.
    let (mut send, mut recv) = f.connection.open_bi().await.unwrap();
    coglet_proto::wire::write_frame(&mut send, &read(&f.coglet, &f.path, &f.owner, 80))
        .await
        .unwrap();
    send.finish().unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.gate.pending.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("must observe actual poll_write Pending, not only held admission");
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
    // These durable local operations require the runtime lock; completion while
    // the peer is not reading establishes Pending released the publication lock.
    f.handler
        .unbind_private_actor(&f.coglet, &f.source, &f.owner)
        .await
        .unwrap();
    assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    let result = tokio::time::timeout(Duration::from_secs(3), recv.read_to_end(16384))
        .await
        .unwrap();
    assert!(
        matches!(result, Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) if code == 1u32.into()),
        "expected actual code-1 reset, got {result:?}"
    );
    let after = f
        .hub_session
        .request(read(&f.coglet, &f.path, &f.owner, 81))
        .await
        .unwrap();
    assert_eq!(after["error"]["code"], "permission_denied");
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn identical_read_invocations_cannot_exchange_revision_captures() {
    let f = fixture(true).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let request = read(&f.coglet, &f.path, &f.owner, 70);
    let context = || RequestContext {
        peer: f.hub.id(),
        local: f.device.id(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        invocation: Arc::new(()),
    };
    let a = context();
    let reply_a = f.handler.handle(a.clone(), request.clone()).await;
    assert_eq!(reply_a["type"], "reply", "{reply_a}");
    f.handler
        .unbind_private_actor(&f.coglet, &f.source, &f.owner)
        .await
        .unwrap();
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let b = context();
    let reply_b = f.handler.handle(b.clone(), request.clone()).await;
    assert_eq!(reply_a, reply_b);
    let old = f.handler.publication(&a, &request, &reply_a).unwrap();
    let fresh = f.handler.publication(&b, &request, &reply_b).unwrap();
    let mut disclosed = false;
    assert!(
        old.with_poll(&mut || {
            disclosed = true;
            Ok(())
        })
        .is_err()
    );
    assert!(!disclosed, "old invocation must not take later capture");
    assert!(
        fresh
            .with_poll(&mut || {
                disclosed = true;
                Ok(())
            })
            .is_ok()
    );
    assert!(disclosed, "fresh invocation remains independently usable");
    drop((old, fresh));
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn publication_authority_serializes_through_the_actual_poll_callback() {
    let f = fixture(true).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let request = read(&f.coglet, &f.path, &f.owner, 71);
    let context = RequestContext {
        peer: f.hub.id(),
        local: f.device.id(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        invocation: Arc::new(()),
    };
    let reply = f.handler.handle(context.clone(), request.clone()).await;
    let publication = f.handler.publication(&context, &request, &reply).unwrap();
    let gate = Arc::new(Gate::default());
    let g = gate.clone();
    let p = publication.clone();
    let polling = tokio::task::spawn_blocking(move || {
        p.with_poll(&mut || {
            g.entered.store(1, Ordering::SeqCst);
            let released = g.released.lock().unwrap();
            let (released, _) =
                g.cv.wait_timeout_while(released, Duration::from_secs(5), |r| !*r)
                    .unwrap();
            assert!(*released);
            Ok(())
        })
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        while gate.entered.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // Authority's actual mutex is still held inside the callback, not merely
    // the unrelated per-target ownership fence. Revoke cannot pass this poll.
    let independent = rusqlite::Connection::open(f._root.path().join("authority.db")).unwrap();
    coglet_hub::sqlite::busy_timeout(&independent, Duration::ZERO).unwrap();
    assert!(
        independent.execute_batch("BEGIN IMMEDIATE").is_err(),
        "publication callback must retain cross-connection writer fence"
    );
    let authority = f.handler.inner.authority.clone();
    let (hub, target) = (f.hub.id(), f.coglet.clone());
    let revoking = tokio::task::spawn_blocking(move || authority.revoke_delegation(hub, &target));
    gate.release();
    polling.await.unwrap().unwrap();
    revoking.await.unwrap().unwrap();
    let mut disclosed = false;
    assert!(
        publication
            .with_poll(&mut || {
                disclosed = true;
                Ok(())
            })
            .is_err()
    );
    assert!(!disclosed);
    drop(publication);
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prepare_resets_held_private_stream_before_ack() {
    prepare_resets_path_before_ack(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prepare_resets_held_derived_file_stream_before_ack() {
    prepare_resets_path_before_ack(true).await;
}

async fn prepare_resets_path_before_ack(derived: bool) {
    prepare_resets_kind_before_ack(if derived { "derived" } else { "read" }).await;
}

async fn prepare_resets_kind_before_ack(kind: &str) {
    let mut f = fixture_operation(true, false, kind == "hub.receipt").await;
    if kind == "derived" {
        f.path = "/data/derived-private".into();
    }
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    f.gate.hold.store(true, Ordering::SeqCst);
    let request = if kind.starts_with("hub.") {
        metadata::metadata_request(&f, kind, 5)
    } else {
        read(&f.coglet, &f.path, &f.owner, 5)
    };
    let session = f.hub_session.clone();
    let old_request = request.clone();
    let held = tokio::spawn(async move { session.request(old_request).await });
    f.wait_entered(1).await;
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);

    let terms = Terms {
        router: f.hub.id().to_string(),
        source: f.source.clone(),
        transfer_id: "ab".repeat(16),
        old_coglet: f.coglet.clone(),
        new_coglet: format!("coglet:{}", SecretKey::from_bytes(&[11; 32]).public()),
        old_runtime: f.device.id().to_string(),
        new_runtime: SecretKey::from_bytes(&[12; 32]).public().to_string(),
        old_delegation_generation: 9,
        new_delegation_generation: 4,
        old_epoch: 1,
        new_epoch: 2,
        event_kinds: vec!["speech.position".into()],
    };
    let preparation = Preparation::sign(terms, &f.hub_key).unwrap();
    f.handler.pin_private_transfer(&preparation).await.unwrap();
    let admin = f.handler.clone();
    let prep = preparation.clone();
    let key = f.device_key.clone();
    let preparing = tokio::spawn(async move { admin.prepare_private_transfer(&prep, &key).await });
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if f.handler
                .private_status(&f.coglet, &f.source)
                .await
                .unwrap()
                .unwrap()
                .state
                == PrivateState::Fenced
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        !preparing.is_finished(),
        "ack must await blocking stream custody"
    );
    f.gate.release();
    preparing.await.unwrap().unwrap();
    // Ack exists only after the late worker checked the durable fence, reset
    // the owned stream and dropped its registration.
    assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    assert!(
        finished(held).await.is_err(),
        "the held stream must be reset, never published"
    );
    let after = f.hub_session.request(request).await.unwrap();
    assert_eq!(after["error"]["code"], "permission_denied", "{after}");
    assert!(after.get("result").is_none(), "{after}");
    f.finish().await;
}

// ---------------------------------------------------------------------------
// Periodic durable revalidation while NO write poll occurs. Every change below
// is committed to the shared Authority database through an INDEPENDENT
// connection / Authority instance (or the trusted clock), never through this
// handler's local bind/unbind/prepare path, so only the revalidation in
// `ReplyPublication::cancelled` can observe it. This exercises periodic
// detection, not instantaneous external revocation or a real-time bound.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Hold {
    /// Reply blocked in `poll_write` (peer flow credit exhausted).
    Write,
    /// Whole reply + FIN accepted; transport awaits `SendStream::stopped()`.
    Fin,
}

#[derive(Clone, Copy, Debug)]
enum Change {
    GrantRevoked,
    DelegationRevoked,
    PeerRevoked,
    TicketEnded,
    Expired,
    ClockLost,
}

fn authority_path(f: &Fixture) -> std::path::PathBuf {
    f._root.path().join("authority.db")
}

fn apply(f: &Fixture, change: Change) {
    let independent = || Authority::open(authority_path(f)).unwrap();
    match change {
        Change::GrantRevoked => {
            let mut db = rusqlite::Connection::open(authority_path(f)).unwrap();
            coglet_hub::sqlite::busy_timeout(&db, Duration::from_secs(5)).unwrap();
            let tx = db.transaction().unwrap();
            Authority::revoke_grant_in(&tx, f.hub.id(), "manage.read", Some(&f.coglet), 8).unwrap();
            tx.commit().unwrap();
        }
        Change::DelegationRevoked => independent()
            .revoke_delegation(f.hub.id(), &f.coglet)
            .unwrap(),
        Change::PeerRevoked => independent().revoke_peer(f.hub.id()).unwrap(),
        Change::TicketEnded => independent()
            .end_ticket(&Scope {
                actor: f.owner.clone(),
                ticket: Some(TICKET.into()),
            })
            .unwrap(),
        // Grant, scope and delegation all expire at 1000.
        Change::Expired => f.clock.store(1000, Ordering::SeqCst),
        Change::ClockLost => f.clock.store(CLOCK_LOST, Ordering::SeqCst),
    }
}

/// Send one read, never consume the reply, and wait until the transport is
/// provably in the requested state with its registration held.
async fn hold_reply(
    f: &Fixture,
    hold: Hold,
    id: u64,
    ticket: bool,
) -> (iroh::endpoint::SendStream, iroh::endpoint::RecvStream) {
    let mut request = read(&f.coglet, &f.path, &f.owner, id);
    if ticket {
        request["context"]["ticket"] = json!(TICKET);
    }
    hold_request(f, hold, request).await
}

async fn hold_request(
    f: &Fixture,
    hold: Hold,
    request: Value,
) -> (iroh::endpoint::SendStream, iroh::endpoint::RecvStream) {
    let (mut send, recv) = f.connection.open_bi().await.unwrap();
    coglet_proto::wire::write_frame(&mut send, &request)
        .await
        .unwrap();
    send.finish().unwrap();
    match hold {
        Hold::Write => {
            tokio::time::timeout(Duration::from_secs(5), async {
                while f.gate.pending.load(Ordering::SeqCst) == 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("must observe an actual Pending poll_write");
        }
        Hold::Fin => {
            tokio::time::timeout(Duration::from_secs(5), async {
                while f.gate.polled.load(Ordering::SeqCst) == 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("reply never polled");
            // No later poll: the writer is past its last write, in `stopped()`.
            // A large reply may take several Ready polls; wait for quiescence.
            let mut polled = 0;
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    polled = f.gate.polled.load(Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    if f.gate.polled.load(Ordering::SeqCst) == polled {
                        break;
                    }
                }
            })
            .await
            .expect("write polls never quiesced");
            assert!(polled >= 1);
            assert_eq!(f.gate.pending.load(Ordering::SeqCst), 0, "FIN state");
        }
    }
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
    (send, recv)
}

async fn assert_code1_reset(recv: &mut iroh::endpoint::RecvStream) {
    let result = tokio::time::timeout(Duration::from_secs(3), recv.read_to_end(16384))
        .await
        .unwrap();
    assert!(
        matches!(result, Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) if code == 1u32.into()),
        "expected actual code-1 reset, got {result:?}"
    );
}

fn cut_acks(hold: Hold) -> bool {
    matches!(hold, Hold::Fin)
}

/// Negative: change authority WITHOUT any local unbind/prepare while the reply
/// is blocked; the stream must be reset (code 1) and the registration released
/// within the detection window.
async fn revoked_independently(hold: Hold, change: Change) {
    let f = fixture_with(true, cut_acks(hold)).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let ticket = matches!(change, Change::TicketEnded);
    let (_send, mut recv) = hold_reply(&f, hold, 90, ticket).await;
    // Fresh checks pass while authority is intact: no spurious cancellation.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(
        f.handler.active_private_publications(&f.coglet),
        1,
        "{hold:?}/{change:?}: authorized stream cancelled without a change"
    );
    let polled = f.gate.polled.load(Ordering::SeqCst);
    let changed = std::time::Instant::now();
    apply(&f, change);
    tokio::time::timeout(Duration::from_secs(5), f.wait_idle())
        .await
        .unwrap_or_else(|_| panic!("{hold:?}/{change:?}: stream never cancelled"));
    assert!(
        changed.elapsed() < Duration::from_secs(3),
        "detection window exceeded: {:?}",
        changed.elapsed()
    );
    assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    // Registration release means the reset was QUEUED. A peer that reads before
    // the RESET_STREAM frame lands can still consume bytes it already holds
    // (unrecallable); give the loopback frame time to arrive before reading.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_code1_reset(&mut recv).await;
    assert_eq!(
        f.gate.polled.load(Ordering::SeqCst),
        polled,
        "periodic check, not a resumed write poll, must notice the change"
    );
    f.finish().await;
}

/// Positive control: with authority untouched, a blocked/unacknowledged reply
/// survives many revalidation intervals and is delivered intact once read.
async fn authorized_survives(hold: Hold) {
    let f = fixture_with(true, cut_acks(hold)).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let (_send, mut recv) = hold_reply(&f, hold, 91, false).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
    let bytes = tokio::time::timeout(Duration::from_secs(5), recv.read_to_end(16384))
        .await
        .unwrap()
        .unwrap_or_else(|e| panic!("{hold:?}: authorized reply was reset: {e:?}"));
    assert!(bytes.len() >= 4, "complete frame length prefix");
    let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
    assert_eq!(
        bytes.len(),
        size + 4,
        "one complete frame, no trailing bytes"
    );
    let reply = coglet_proto::wire::decode(&bytes[4..]).unwrap();
    assert_eq!(reply["type"], "reply");
    assert_eq!(reply["correlation_id"], format!("{:032x}", 91));
    let request = read(&f.coglet, &f.path, &f.owner, 92);
    let expected = f
        .handler
        .handle(
            RequestContext {
                peer: f.hub.id(),
                local: f.device.id(),
                deadline: tokio::time::Instant::now() + Duration::from_secs(10),
                invocation: Arc::new(()),
            },
            request,
        )
        .await;
    assert_eq!(expected["type"], "reply", "{expected}");
    assert_eq!(
        reply["result"], expected["result"],
        "complete expected result"
    );
    assert!(
        reply["result"]["text"]
            .as_str()
            .unwrap()
            .contains("speech.start")
    );
    // Restore the peer-to-device path: retransmission is acknowledged and the
    // registration is released only now, after delivery.
    f.gate.cut.store(false, Ordering::SeqCst);
    f.wait_idle().await;
    f.finish().await;
}

macro_rules! revalidation_cases {
    ($($name:ident: $hold:expr, $change:expr;)*) => {$(
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $name() {
            revoked_independently($hold, $change).await;
        }
    )*};
}
revalidation_cases! {
    blocked_write_grant_revoked_by_independent_connection: Hold::Write, Change::GrantRevoked;
    blocked_write_delegation_revoked_by_independent_authority: Hold::Write, Change::DelegationRevoked;
    blocked_write_peer_revoked_by_independent_authority: Hold::Write, Change::PeerRevoked;
    blocked_write_ticket_ended_by_independent_authority: Hold::Write, Change::TicketEnded;
    blocked_write_grant_and_delegation_expiry: Hold::Write, Change::Expired;
    blocked_write_trusted_clock_loss: Hold::Write, Change::ClockLost;
    fin_await_grant_revoked_by_independent_connection: Hold::Fin, Change::GrantRevoked;
    fin_await_delegation_revoked_by_independent_authority: Hold::Fin, Change::DelegationRevoked;
    fin_await_peer_revoked_by_independent_authority: Hold::Fin, Change::PeerRevoked;
    fin_await_ticket_ended_by_independent_authority: Hold::Fin, Change::TicketEnded;
    fin_await_grant_and_delegation_expiry: Hold::Fin, Change::Expired;
    fin_await_trusted_clock_loss: Hold::Fin, Change::ClockLost;
}

// Terminal step replies are compact, so hold FIN acknowledgement rather than
// pretending their bytes fill the read fixture's 1024-byte receive window.
async fn terminal_step_fin_method_check(revoke_step: bool) {
    let f = fixture_operation(true, true, true).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let request = step_request(&f.coglet, &f.owner);
    let context = RequestContext {
        peer: f.hub.id(),
        local: f.device.id(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        invocation: Arc::new(()),
    };
    let expected = f.handler.handle(context, request.clone()).await;
    assert!(expected.get("result").is_some(), "{expected}");
    let (_send, mut recv) = hold_request(&f, Hold::Fin, request.clone()).await;
    let polls = f.gate.polled.load(Ordering::SeqCst);
    let mut db = rusqlite::Connection::open(authority_path(&f)).unwrap();
    coglet_hub::sqlite::busy_timeout(&db, Duration::from_secs(5)).unwrap();
    let tx = db.transaction().unwrap();
    Authority::revoke_grant_in(
        &tx,
        f.hub.id(),
        if revoke_step {
            "manage.step"
        } else {
            "manage.read"
        },
        Some(&f.coglet),
        8,
    )
    .unwrap();
    tx.commit().unwrap();
    if revoke_step {
        tokio::time::timeout(Duration::from_secs(5), f.wait_idle())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_code1_reset(&mut recv).await;
    } else {
        // Unrelated read grant cannot replace the step grant in revalidation.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
        let bytes = recv.read_to_end(16384).await.unwrap();
        let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert_eq!(bytes.len(), size + 4);
        let reply = coglet_proto::wire::decode(&bytes[4..]).unwrap();
        assert_eq!(reply, expected, "whole authorized original-ID result");
        f.gate.cut.store(false, Ordering::SeqCst);
        f.wait_idle().await;
    }
    assert_eq!(
        f.gate.polled.load(Ordering::SeqCst),
        polls,
        "idle method check must not rely on a later write poll"
    );
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn terminal_step_fin_revoked_step_grant_resets_without_write_poll() {
    terminal_step_fin_method_check(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn terminal_step_fin_unrelated_read_revoke_does_not_cancel_owner_result() {
    terminal_step_fin_method_check(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blocked_write_authorized_survives_revalidation() {
    authorized_survives(Hold::Write).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fin_await_authorized_survives_revalidation() {
    authorized_survives(Hold::Fin).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn derived_file_read_owner_positive_and_held_revision_negative() {
    let mut f = fixture(false).await;
    f.path = "/data/derived-private".into();
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    for (n, path, expected) in [
        (1, "/data/derived-private", "private-derived"),
        (2, "/logs/derived-private", "private-log"),
    ] {
        let reply = f
            .hub_session
            .request(read(&f.coglet, path, &f.owner, n))
            .await
            .unwrap();
        assert_eq!(reply["result"]["text"], expected, "{reply}");
        f.wait_idle().await;
        let foreign = f
            .hub_session
            .request(read(&f.coglet, path, &f.revoked, n + 10))
            .await
            .unwrap();
        let missing = f
            .hub_session
            .request(read(&f.coglet, "/data/missing", &f.revoked, n + 20))
            .await
            .unwrap();
        assert_eq!(foreign["error"], missing["error"]);
        assert_eq!(foreign["error"]["code"], "permission_denied", "{foreign}");
        assert!(foreign.get("result").is_none());
    }
    f.gate.hold.store(true, Ordering::SeqCst);
    let held = client_read(&f, 31, &f.owner);
    f.wait_entered(1).await;
    assert!(!held.is_finished());
    let admin = f.handler.clone();
    let (target, source, actor) = (f.coglet.clone(), f.source.clone(), f.owner.clone());
    let unbind =
        tokio::spawn(async move { admin.unbind_private_actor(&target, &source, &actor).await });
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while f
        .handler
        .authorize_private_export(&f.coglet, &f.source, "speech.position", &f.owner)
        .is_ok()
    {
        assert!(std::time::Instant::now() < until, "revocation not durable");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    f.gate.release();
    assert!(
        finished(held).await.is_err(),
        "stale captured bytes must be reset, not rebound"
    );
    unbind.await.unwrap().unwrap();
    f.wait_idle().await;
    f.gate.hold.store(false, Ordering::SeqCst);
    let fresh = f
        .hub_session
        .request(read(&f.coglet, &f.path, &f.owner, 32))
        .await
        .unwrap();
    assert_eq!(fresh["result"]["text"], "private-derived");
    f.wait_idle().await;
    f.finish().await;
}
