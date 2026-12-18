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
#[cfg(feature = "integration-test-support")]
#[path = "../sole_store_publication_tests.rs"]
pub mod sole_store;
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
    async fn hold(self: Arc<Self>, message: &'static str) {
        tokio::task::spawn_blocking(move || {
            self.entered.fetch_add(1, Ordering::SeqCst);
            let released = self.released.lock().unwrap();
            let (released, _) = self
                .cv
                .wait_timeout_while(released, Duration::from_secs(20), |r| !*r)
                .unwrap();
            assert!(*released, "{message}");
        })
        .await
        .unwrap();
    }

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
                self.gate
                    .clone()
                    .hold("tail handler-return hold timed out")
                    .await;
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
                self.gate.clone().hold("error hold timed out").await;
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
    #[cfg(feature = "integration-test-support")]
    device_connection: iroh::endpoint::Connection,
    #[cfg(feature = "integration-test-support")]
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
    async fn bind(&self) {
        self.handler
            .bind_private_actor(&self.coglet, &self.source, 1, &self.owner)
            .await
            .unwrap();
    }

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

async fn bound_fixture() -> Fixture {
    let f = fixture(true).await;
    f.bind().await;
    f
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
    #[cfg(feature = "integration-test-support")]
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
            "/data/leak-canary":hex::encode("SYNTHETIC-REPLY-SECRET-726db3"),
            "/logs/leak-canary":hex::encode("SYNTHETIC-TAIL-SECRET-1b2d77"),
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
        #[cfg(feature = "integration-test-support")]
        device_connection,
        #[cfg(feature = "integration-test-support")]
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

// Included behavior groups retain fully qualified test names and share fixtures.
include!("private_publication_tests/leak_canaries.rs");
include!("private_publication_tests/publication.rs");
include!("private_publication_tests/prepare.rs");
include!("private_publication_tests/revalidation.rs");
include!("private_publication_tests/terminal.rs");
