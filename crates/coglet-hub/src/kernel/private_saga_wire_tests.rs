//! Incremental joined ADR-0038 saga over current authenticated 2.0 Sessions.
//! Real router artifacts, receiver acknowledgments, independent Authority DBs,
//! adapter-admitted private events and committed MockEngine history. The crash
//! child adds SIGKILL/reopen of these libraries, not a production daemon binding.
//! Not a native-guest, paired reference/mock or aggregate proof.
use super::*;
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    transport::{
        ALPN, OperationHandler, PublicationRefused, ReplyPublication, RequestContext, Role, Session,
    },
};
use coglet_runtime::{
    DeviceConfig, DeviceHandler, ManageLimits, RuntimeService, SurfaceBinding, SurfaceSession,
    TargetPin,
};
use iroh::{Endpoint, endpoint::presets};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    pin::Pin,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

const METHODS: &[&str] = &["manage.read", "hub.status", "manage.tail_log"];
const PRIVATE_PATH: &str = "/data/private-derived";
const PRIVATE_LOG: &str = "joined-private-log";

#[path = "private_wire_aggregates.rs"]
mod aggregates;
#[path = "private_saga_wire_control_tests.rs"]
mod control;
#[cfg(unix)]
#[path = "private_saga_crash_tests.rs"]
mod crash;
#[path = "private_saga_native_tests.rs"]
mod native;
#[path = "private_read_acceptance.rs"]
mod read_acceptance;
#[path = "private_relay_acceptance.rs"]
mod relay_acceptance;

#[derive(Default)]
struct Gate {
    hold: AtomicBool,
    entered: AtomicBool,
    released: Mutex<bool>,
    cv: std::sync::Condvar,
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
}
impl OperationHandler for Held {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        req: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        self.inner.handle(ctx, req)
    }
    fn handle_manage<'a>(
        &'a self,
        ctx: RequestContext,
        req: Value,
        stream: coglet_proto::transport::ManageStream<'a>,
    ) -> Pin<
        Box<
            dyn Future<Output = std::result::Result<Value, coglet_proto::transport::ManageError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let tail = req["method"] == "manage.tail_log" && req["correlation_id"] == id(924);
            let expected_cursor = json!({"type":"reply","correlation_id":req["correlation_id"],"result":{"next_offset":req["params"]["from_offset"]}});
            let result = self.inner.handle_manage(ctx, req, stream).await;
            // Session still owns the real cursor returned by this receiver.
            // Parking its return introduces neither a replacement reply nor
            // private policy, and preparation must drain this invocation.
            if tail && self.gate.hold.load(Ordering::SeqCst) {
                if expected_cursor["result"]["next_offset"] == u64::MAX {
                    assert!(
                        matches!(&result, Err(coglet_proto::transport::ManageError::Rejected(code)) if *code == "invalid_argument"),
                        "hold the receiver's exact typed range error, not a transport failure: {result:?}"
                    );
                } else {
                    assert_eq!(result.as_ref().expect("held real receiver must return a successful empty cursor, not a transport/refusal error"), &expected_cursor);
                }
                let gate = self.gate.clone();
                tokio::task::spawn_blocking(move || {
                    gate.entered.store(true, Ordering::SeqCst);
                    let released = gate.released.lock().unwrap();
                    let (released, _) = gate
                        .cv
                        .wait_timeout_while(released, Duration::from_secs(20), |r| !*r)
                        .unwrap();
                    assert!(*released, "real tail handler-return hold expired");
                })
                .await
                .unwrap();
            }
            result
        })
    }
    fn publication(
        &self,
        ctx: &RequestContext,
        req: &Value,
        reply: &Value,
    ) -> Option<Arc<dyn ReplyPublication>> {
        Some(Arc::new(HeldPublication {
            inner: self.inner.publication(ctx, req, reply)?,
            gate: self.gate.clone(),
            selected: req["correlation_id"] == id(924),
        }))
    }
}
struct HeldPublication {
    inner: Arc<dyn ReplyPublication>,
    gate: Arc<Gate>,
    selected: bool,
}
impl ReplyPublication for HeldPublication {
    fn with_poll(
        &self,
        poll: &mut dyn FnMut() -> std::result::Result<(), PublicationRefused>,
    ) -> std::result::Result<(), PublicationRefused> {
        if self.selected && self.gate.hold.load(Ordering::SeqCst) {
            self.gate.entered.store(true, Ordering::SeqCst);
            let released = self.gate.released.lock().unwrap();
            let (released, _) = self
                .gate
                .cv
                .wait_timeout_while(released, Duration::from_secs(20), |r| !*r)
                .unwrap();
            if !*released {
                return Err(PublicationRefused);
            }
        }
        self.inner.with_poll(poll)
    }
    // Deliberately hold the actual publication worker until release, so the
    // ACK must await drain, not just cancellation notification. The original
    // publication and its fresh checks are retained and always delegated.
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(std::future::pending())
    }
    fn pending(&self) {
        self.inner.pending();
    }
    fn acknowledged(&self) {
        self.inner.acknowledged();
    }
}
struct Enrollment;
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
async fn endpoint(key: SecretKey, listen: bool) -> Endpoint {
    let b = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .secret_key(key);
    if listen {
        b.alpns(vec![ALPN.to_vec()]).bind().await.unwrap()
    } else {
        b.bind().await.unwrap()
    }
}
struct Link {
    hub: Endpoint,
    device: Endpoint,
    session: Session,
    _device_session: Session,
    connection: iroh::endpoint::Connection,
    tasks: Vec<
        tokio::task::JoinHandle<std::result::Result<(), coglet_proto::transport::TransportError>>,
    >,
}
impl Link {
    async fn connect(fx: &Fx, host: &Host) -> Self {
        let hub = endpoint(fx.hub.clone(), true).await;
        let device = endpoint(host.key.clone(), false).await;
        let listener = hub.clone();
        let accepting =
            tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
        let conn = device.connect(hub.addr(), ALPN).await.unwrap();
        let connection = accepting.await.unwrap();
        let session = Session::with_clock(
            connection.clone(),
            hub.id(),
            Role::Hub,
            Arc::new(|| Some(1)),
        )
        .unwrap();
        let ds =
            Session::with_clock(conn, device.id(), Role::Device, Arc::new(|| Some(1))).unwrap();
        let tasks = vec![
            tokio::spawn(session.clone().serve(Arc::new(Enrollment))),
            tokio::spawn(ds.clone().serve(Arc::new(Held {
                inner: host.handler.clone(),
                gate: host.gate.clone(),
            }))),
        ];
        let enroll = json!({"method":"hub.enroll","target":null,"correlation_id":id(900),"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":10000});
        assert_eq!(
            ds.request(enroll).await.unwrap()["result"]["selection"]["version"],
            "2.0"
        );
        Self {
            hub,
            device,
            session,
            _device_session: ds,
            connection,
            tasks,
        }
    }
    async fn close(self) {
        for t in &self.tasks {
            t.abort();
        }
        for t in self.tasks {
            let _ = t.await;
        }
        self.hub.close().await;
        self.device.close().await;
    }
}
// Test roots are normally RAII-owned. A crash child reopens an existing root
// owned by the parent test instead; it must neither copy nor delete that state.
struct HostRoot {
    path: std::path::PathBuf,
    _guard: Option<tempfile::TempDir>,
}
impl HostRoot {
    fn fresh() -> Self {
        let guard = tempfile::tempdir().unwrap();
        Self {
            path: guard.path().into(),
            _guard: Some(guard),
        }
    }
    fn path(&self) -> &std::path::Path {
        &self.path
    }
}
struct Host {
    root: HostRoot,
    key: SecretKey,
    target: String,
    setup: Value,
    config: DeviceConfig,
    handler: Arc<DeviceHandler>,
    gate: Arc<Gate>,
}
fn delegation(fx: &Fx, target: &SecretKey, device: &SecretKey) -> Value {
    delegation_methods(fx, target, device, METHODS)
}
fn delegation_methods(fx: &Fx, target: &SecretKey, device: &SecretKey, methods: &[&str]) -> Value {
    let statement = json!({"purpose":"delegation","hub":fx.hub.public().to_string(),"device":device.public().to_string(),"coglet":cog(target),"generation":1,"expires":1000,"methods":methods});
    let sig = target.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
    json!({"statement":statement,"signer":target.public().to_string(),"signature":hex::encode(sig.to_bytes())})
}
impl Host {
    fn config(
        fx: &Fx,
        target_id: &str,
        device: &SecretKey,
        root: &std::path::Path,
    ) -> DeviceConfig {
        DeviceConfig {
            hub: fx.hub.public(),
            device: device.public(),
            wal_root: root.join("wal"),
            quarantine: root.join("quarantine"),
            catalog: json!([]),
            grants: json!({"coglet":target_id,"operations":[],"resources":[]}),
            kill_switch: None,
            targets: BTreeMap::from([(
                target_id.to_owned(),
                TargetPin {
                    contract_profile: Default::default(),
                    gateway_origin: None,
                    trusted_extension_catalog: None,
                    trusted_extension_catalogs: None,
                    trace_archive: None,
                    manage: ManageLimits {
                        read_paths: vec!["/data/".into(), "@step/".into(), "/logs/".into()],
                        write_paths: vec![],
                    },
                    grant_generation: 0,
                    delegation_generation: 1,
                    native_schedule: None,
                },
            )]),
            adapter: None,
            profile: None,
        }
    }
    fn new(fx: &Fx, target: &SecretKey, device: &SecretKey, actors: &[String]) -> Self {
        Self::with_native(fx, target, device, actors, false)
    }
    fn with_native(
        fx: &Fx,
        target: &SecretKey,
        device: &SecretKey,
        actors: &[String],
        native: bool,
    ) -> Self {
        Self::fixture(fx, target, device, actors, native, &["speech.start"])
    }
    fn fixture(
        fx: &Fx,
        target: &SecretKey,
        device: &SecretKey,
        actors: &[String],
        native: bool,
        subscriptions: &[&str],
    ) -> Self {
        let methods = if native { native::METHODS } else { METHODS };
        let root = HostRoot::fresh();
        let target_id = cog(target);
        let cases: Value =
            serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        setup["manifest"]["id"] = json!(target_id);
        setup["manifest"]["subscriptions"] = json!(subscriptions);
        setup["initial_files"]
            .as_object_mut()
            .unwrap()
            .retain(|p, _| p.starts_with("/code/"));
        let marker = format!("{PRIVATE_LOG}:{target_id}");
        setup["guest_script"]["writes"] =
            json!({PRIVATE_PATH:hex::encode(&marker),"/logs/private-derived":hex::encode(&marker)});
        if native {
            native::pin_guest(&mut setup, &marker);
        }
        let wal_root = root.path().join("wal");
        let wal = wal_root
            .join(coglet_runtime::digest(target_id.as_bytes()))
            .join("state.wal");
        std::fs::create_dir_all(wal.parent().unwrap()).unwrap();
        let mut service = RuntimeService::open(&wal, &setup, 128).unwrap();
        // Current filesystem install, not a legacy Git live_commit projection.
        let files: BTreeMap<String, String> = setup["initial_files"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(p, b)| {
                (
                    p.strip_prefix("/code/").unwrap().into(),
                    b.as_str().unwrap().into(),
                )
            })
            .collect();
        let revision = coglet_proto::manage_patch::code_tree_hash(&files).unwrap();
        let entries: Vec<Value> = files
            .iter()
            .map(|(p, b)| json!({"path":p,"bytes":b}))
            .collect();
        let mut patch =
            json!({"revision":revision,"generation":1,"files":entries,"signature":"0".repeat(128)});
        let preimage = coglet_proto::manage_patch::Patch::from_value(patch.clone())
            .unwrap()
            .preimage(&fx.hub.public().to_string(), &target_id)
            .unwrap();
        patch["signature"] = json!(hex::encode(fx.hub.sign(&preimage).to_bytes()));
        let proof = delegation_methods(fx, target, device, methods);
        service.managed_install(&json!({"initial":revision,"live_commit":revision,"router":fx.hub.public().to_string(),"target":target_id,"patch":patch,"delegation":proof}), &id(901)).unwrap();
        service.managed_start().unwrap();
        if native {
            service
                .enable_native(coglet_runtime::NativeSchedule {
                    trace_id: setup["inputs"]["trace_id"].as_str().unwrap().into(),
                    seed: 0,
                    runtime_bytes: 8_388_608,
                    stack_bytes: 65_536,
                })
                .unwrap();
        }
        drop(service);
        let authority = Authority::open(root.path().join("authority.db")).unwrap();
        authority.open_window(Duration::from_secs(30)).unwrap();
        let grants: Vec<Grant> = methods
            .iter()
            .map(|m| Grant {
                method: (*m).into(),
                target: Some(target_id.clone()),
                expires: 1000,
                generation: 0,
            })
            .collect();
        let invite = authority
            .issue_invite(fx.hub.public(), Duration::from_secs(30), grants.clone())
            .unwrap();
        authority.enroll(fx.hub.public(), Some(&invite)).unwrap();
        for grant in &grants {
            for actor in actors {
                authority
                    .provision_scope(
                        fx.hub.public(),
                        &Scope {
                            actor: actor.clone(),
                            ticket: None,
                        },
                        grant,
                    )
                    .unwrap();
            }
        }
        authority
            .accept_delegation(fx.hub.public(), device.public(), &target_id, &proof, || {
                Some(1)
            })
            .unwrap();
        let mut config = Self::config(fx, &target_id, device, root.path());
        if native {
            let kill = root.path().join("kill.json");
            std::fs::write(&kill, br#"{"latched":false}"#).unwrap();
            config.kill_switch = Some(kill);
            // Explicit native manifest admission policy, separate from receiver
            // method grants and the independently negotiated adapter lease.
            config.catalog =
                json!([{"events":["speech.start"],"reads":[],"actions":[],"exclusive":[]}]);
            config.grants["operations"] = json!(["speech.start"]);
            config.targets.get_mut(&target_id).unwrap().native_schedule = Some(json!({
                "trace_id":setup["inputs"]["trace_id"],"seed":0,
                "runtime_bytes":8_388_608,"stack_bytes":65_536
            }));
        }
        let handler = Arc::new(
            DeviceHandler::new(
                config.clone(),
                authority,
                root.path().join("no-validator"),
                Arc::new(|| Some(1)),
            )
            .unwrap(),
        );
        Self {
            root,
            key: device.clone(),
            target: target_id,
            setup,
            config,
            handler,
            gate: Arc::new(Gate::default()),
        }
    }
    async fn reopen(self, source: &str) -> Self {
        let Self {
            root,
            key,
            target,
            setup,
            config,
            handler,
            gate,
        } = self;
        drop(handler);
        let handler = Arc::new(
            DeviceHandler::new(
                config.clone(),
                Authority::open(root.path().join("authority.db")).unwrap(),
                root.path().join("no-validator"),
                Arc::new(|| Some(1)),
            )
            .unwrap(),
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match handler.private_status(&target, source).await {
                    Ok(Some(_)) => break,
                    Err(e) if e.starts_with("WAL already owned:") => tokio::task::yield_now().await,
                    other => panic!("unexpected reopened binding: {other:?}"),
                }
            }
        })
        .await
        .unwrap();
        gate.hold.store(false, Ordering::SeqCst);
        Self {
            root,
            key,
            target,
            setup,
            config,
            handler,
            gate,
        }
    }
    // Seed actual private history via the PUBLIC adapter ingress + real
    // RuntimeService commit. No WAL editing or fabricated provenance. A fresh
    // local adapter grant is explicit; transfer itself does not install one.
    fn admit_private(&self, fx: &Fx) -> SurfaceSession {
        self.admit_private_event(fx, None)
    }
    fn admit_private_event(&self, fx: &Fx, event: Option<&Value>) -> SurfaceSession {
        let service = self.handler.share_service(&self.target).unwrap();
        let mut adapter = SurfaceSession::with_service(
            SurfaceBinding::new(fx.source.clone(), vec![self.target.clone()]).unwrap(),
            service.clone(),
        )
        .unwrap();
        let frames = [
            (
                "hello",
                json!({"surface":fx.source,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":id(910)}),
            ),
            (
                "capabilities",
                json!({"revision":1,"clock":1000,"entries":[{"name":"speech.control","events":["speech.start"],"reads":[],"actions":[],"exclusive":["audio.mic"],"schemas":{"speech.start":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-start"}}],"correlation_id":id(911)}),
            ),
            (
                "grants",
                json!({"epoch":1,"entries":[{"coglet":self.target,"operations":["speech.start"],"resources":["audio.mic"],"expires":100000000}],"correlation_id":id(912)}),
            ),
            (
                "event",
                event.cloned().unwrap_or_else(|| json!({"source":fx.source,"seq":1,"logical_time":1201,"kind":"speech.start","payload":{"utterance":id(913),"position_ms":0},"correlation_id":id(914)})),
            ),
        ];
        for (kind, body) in frames {
            assert_eq!(
                adapter.send(
                    &coglet_runtime::cbor(&json!({"type":kind,"body":body})).unwrap(),
                    100
                ),
                0,
                "{kind}"
            );
        }
        adapter
    }
    fn commit_private(&self, fx: &Fx) -> u64 {
        self.commit_private_event(fx, None)
    }
    fn commit_private_event(&self, fx: &Fx, event: Option<&Value>) -> u64 {
        let _adapter = self.admit_private_event(fx, event);
        let service = self.handler.share_service(&self.target).unwrap();
        let mut inputs = self.setup["inputs"].clone();
        inputs["logical_time"] = json!(1300);
        let record = service
            .lock()
            .unwrap()
            .run_next(
                &inputs,
                &mut coglet_runtime::MockEngine::new(self.setup["guest_script"].clone()),
            )
            .unwrap()
            .unwrap();
        assert!(
            record["journal"]["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["source"] == fx.source && e["kind"] == "speech.start"),
            "{record}"
        );
        record["journal"]["step"].as_u64().unwrap()
    }
}
fn request(host: &Host, method: &str, actor: &str, n: u64) -> Value {
    static NEXT: AtomicU64 = AtomicU64::new(10000);
    // Only the selected held invocation has a fixed ID for the scheduling
    // wrapper. All other observational invocations have fresh correlations.
    let correlation = if n == 924 {
        id(n)
    } else {
        id(NEXT.fetch_add(1, Ordering::SeqCst))
    };
    let params = if method == "manage.read" {
        json!({"path":PRIVATE_PATH,"offset":0,"limit":4096})
    } else if method == "manage.tail_log" {
        json!({"from_offset":0})
    } else {
        json!({})
    };
    let timeout = if method == "manage.tail_log" {
        400
    } else {
        10000
    };
    json!({"method":method,"target":host.target,"correlation_id":correlation,"params":params,"context":{"actor":actor},"timeout_ms":timeout})
}
fn denial(reply: &Value) {
    assert_eq!(
        reply["error"],
        json!({"code":"permission_denied","message":"permission_denied","retryable":false}),
        "{reply}"
    );
    assert!(reply.get("result").is_none(), "{reply}");
}
async fn all_denied(link: &Link, host: &Host, actor: &str) {
    for method in ["manage.read", "hub.status"] {
        denial(
            &link
                .session
                .request(request(host, method, actor, 925))
                .await
                .unwrap(),
        );
    }
    let tail = link
        .session
        .tail_log(request(host, "manage.tail_log", actor, 926))
        .await
        .unwrap();
    assert!(tail.chunks.is_empty(), "{tail:?}");
    denial(&tail.terminal);
}
async fn positive(link: &Link, host: &Host, actor: &str, step: u64) {
    let req = request(host, "manage.read", actor, 920);
    let read = link.session.request(req.clone()).await.unwrap();
    let marker = format!("{PRIVATE_LOG}:{}", host.target);
    assert_eq!(read["result"]["text"], marker, "{read}");
    assert_eq!(read["correlation_id"], req["correlation_id"]);
    let status = link
        .session
        .request(request(host, "hub.status", actor, 921))
        .await
        .unwrap();
    assert_eq!(status["result"]["step"], step, "{status}");
    let mut tail = request(host, "manage.tail_log", actor, 922);
    tail["params"] = json!({"from_offset":0});
    let tail = link.session.tail_log(tail).await.unwrap();
    let bytes = tail.chunks.concat();
    let retained = host
        .handler
        .share_service(&host.target)
        .unwrap()
        .lock()
        .unwrap()
        .read_log(0, 65536)
        .unwrap();
    assert_eq!(bytes, retained);
    let line: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        line,
        json!({"file_offset":0,"hex":hex::encode(marker),"path":"/logs/private-derived"})
    );
    assert!(tail.terminal.get("result").is_some(), "{tail:?}");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ownership_joined_authenticated_read_transfer_drains_before_ack() {
    joined("manage.read", 930).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ownership_joined_authenticated_status_transfer_drains_before_ack() {
    joined("hub.status", 940).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ownership_joined_authenticated_tail_cursor_transfer_drains_before_ack() {
    joined("manage.tail_log", 950).await;
}
async fn joined(method: &str, op: u64) {
    let seed = match method {
        "manage.read" => 31,
        "hub.status" => 32,
        "manage.tail_log" => 33,
        _ => unreachable!(),
    };
    joined_seeded(method, op, seed).await;
}
async fn joined_seeded(method: &str, op: u64, seed: u8) {
    joined_terminal(method, op, seed, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ownership_joined_authenticated_tail_error_transfer_drains_before_ack() {
    joined_terminal("manage.tail_log", 1620, 81, true).await;
}
async fn joined_terminal(method: &str, op: u64, seed: u8, terminal_error: bool) {
    assert!(!terminal_error || method == "manage.tail_log");
    // Aggregate invocations use separate endpoint pairs, but reconnect within
    // each trace retains its exact authenticated identities.
    let mut fx = Fx::new();
    fx.hub = key(seed);
    fx.dev_a = key(seed + 10);
    fx.dev_b = key(seed + 20);
    let k = fx.open();
    let mut a_registration = fx.reg_a();
    a_registration.delegation = delegation(&fx, &fx.a, &fx.dev_a);
    let mut b_registration = fx.reg_b();
    b_registration.delegation = delegation(&fx, &fx.b, &fx.dev_b);
    k.register(a_registration).await.unwrap();
    k.register(b_registration).await.unwrap();
    let (alice, bob, subscriber) = (cog(&key(21)), cog(&key(22)), cog(&key(23)));
    let actors = [alice.clone(), bob.clone(), subscriber.clone()];
    let old = Host::new(&fx, &fx.a, &fx.dev_a, &actors);
    let new = Host::new(&fx, &fx.b, &fx.dev_b, &actors);
    old.handler
        .provision_private_owner(
            &old.target,
            &fx.source,
            vec!["speech.end".into(), "speech.start".into()],
            BTreeSet::from([alice.clone()]),
        )
        .await
        .unwrap();
    new.handler
        .provision_private_observer(&new.target, &fx.source, 1)
        .await
        .unwrap();
    let step = old.commit_private(&fx);
    let history = old
        .handler
        .share_service(&old.target)
        .unwrap()
        .lock()
        .unwrap()
        .records()
        .to_vec();
    let old_log = old
        .handler
        .share_service(&old.target)
        .unwrap()
        .lock()
        .unwrap()
        .read_log(0, 65536)
        .unwrap();
    let old_link = Link::connect(&fx, &old).await;
    let new_link = Link::connect(&fx, &new).await;
    positive(&old_link, &old, &alice, step).await;
    for actor in [&bob, &subscriber] {
        all_denied(&old_link, &old, actor).await;
    }
    old.gate.hold.store(true, Ordering::SeqCst);
    let mut rebind_checked = false;
    let (_held_send, mut recv) = loop {
        let (mut send, mut recv) = old_link.connection.open_bi().await.unwrap();
        let mut held_request = request(&old, method, &alice, 924);
        if method == "manage.tail_log" {
            held_request["params"]["from_offset"] = if terminal_error {
                json!(u64::MAX)
            } else {
                json!(
                    old.handler
                        .share_service(&old.target)
                        .unwrap()
                        .lock()
                        .unwrap()
                        .log_highwater()
                )
            };
        }
        coglet_proto::wire::write_frame(&mut send, &held_request)
            .await
            .unwrap();
        if method == "manage.tail_log" {
            coglet_proto::wire::write_frame(
            &mut send,
            &json!({"type":"credit","correlation_id":held_request["correlation_id"],"bytes":65536}),
        )
        .await
        .unwrap();
        }
        // A tail's credit direction MUST stay open until the actual receiver
        // returns its cursor at the observation deadline. Early FIN is a transport
        // error, not evidence about cursor publication. Unary requests do use FIN.
        if method != "manage.tail_log" {
            send.finish().unwrap();
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            while !old.gate.entered.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        if rebind_checked {
            break (send, recv);
        }
        // First independently invalidate this actual captured invocation at the
        // SAME ownership epoch. Rebinding before release cannot resurrect it.
        let handler = old.handler.clone();
        let (target, source, actor) = (old.target.clone(), fx.source.clone(), alice.clone());
        let unbinding =
            tokio::spawn(
                async move { handler.unbind_private_actor(&target, &source, &actor).await },
            );
        tokio::time::timeout(Duration::from_secs(5), async {
            while old
                .handler
                .authorize_private_export(&old.target, &fx.source, "speech.start", &alice)
                .is_ok()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(
            !unbinding.is_finished(),
            "captured publication must retain drain custody"
        );
        old.handler
            .bind_private_actor(&old.target, &fx.source, 1, &alice)
            .await
            .unwrap();
        old.gate.release();
        let mut byte = [0u8; 1];
        let result = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut byte))
            .await
            .unwrap();
        assert!(
            matches!(result, Err(iroh::endpoint::ReadError::Reset(code)) if code.into_inner()==1),
            "same-epoch rebind must not revive old capture: {result:?}"
        );
        unbinding.await.unwrap().unwrap();
        old.gate.hold.store(false, Ordering::SeqCst);
        positive(&old_link, &old, &alice, step).await;
        // Rearm only after old worker/drain completed and a fresh owner request
        // succeeded. The second hold below is the distinct transfer invocation.
        *old.gate.released.lock().unwrap() = false;
        old.gate.entered.store(false, Ordering::SeqCst);
        old.gate.hold.store(true, Ordering::SeqCst);
        rebind_checked = true;
    };
    let prep = k
        .prepare_private_transfer(
            "admin",
            fx.req(op, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    old.handler.pin_private_transfer(&prep).await.unwrap();
    new.handler.pin_private_transfer(&prep).await.unwrap();
    let handler = old.handler.clone();
    let (p, key) = (prep.clone(), old.key.clone());
    let mut preparing =
        tokio::spawn(async move { handler.prepare_private_transfer(&p, &key).await });
    let new_ack = new
        .handler
        .prepare_private_transfer(&prep, &new.key)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while old
            .handler
            .private_status(&old.target, &fx.source)
            .await
            .unwrap()
            .unwrap()
            .state
            != coglet_runtime::PrivateState::Fenced
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut preparing)
            .await
            .is_err(),
        "old authenticated publication must drain BEFORE participant ACK"
    );
    assert!(
        fx.open()
            .commit_private_transfer("admin", &id(op), std::slice::from_ref(&new_ack), &fx.hub)
            .await
            .is_err()
    );
    old.gate.release();
    let mut byte = [0u8; 1];
    let result = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut byte))
        .await
        .unwrap();
    assert!(
        matches!(result,Err(iroh::endpoint::ReadError::Reset(code)) if code.into_inner()==1),
        "must reset before first private byte: {result:?}"
    );
    let old_ack = tokio::time::timeout(Duration::from_secs(5), preparing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let acks = [old_ack, new_ack];
    let cert = fx
        .open()
        .commit_private_transfer("admin", &id(op), &acks, &fx.hub)
        .await
        .unwrap();
    for host in [&old, &new] {
        host.handler.commit_private_transfer(&cert).await.unwrap();
        let authority = Connection::open(host.root.path().join("authority.db")).unwrap();
        assert_eq!(
            count(&authority, "SELECT count(*) FROM proto_grants"),
            METHODS.len() as i64,
            "transfer cannot add peer grants beyond the explicitly installed method set"
        );
    }
    old.gate.hold.store(false, Ordering::SeqCst);
    // The SAME old authenticated session cannot disclose private read/status,
    // even though its peer/actor/method/delegation grants remain valid.
    all_denied(&old_link, &old, &alice).await;
    // The new runtime has no private history yet. Read its private-path denial
    // before binding; public empty status/tail would not be private disclosure.
    denial(
        &new_link
            .session
            .request(request(&new, "manage.read", &bob, 926))
            .await
            .unwrap(),
    );
    // Local actor grants are not inherited. After explicit provisioning, a NEW
    // adapter ingress/commit produces the new owner's own history, never old's.
    new.handler
        .bind_private_actor(&new.target, &fx.source, 2, &bob)
        .await
        .unwrap();
    let probe = SurfaceSession::with_service(
        SurfaceBinding::new(fx.source.clone(), vec![new.target.clone()]).unwrap(),
        new.handler.share_service(&new.target).unwrap(),
    )
    .unwrap();
    assert_eq!(
        probe.grant_epoch(),
        0,
        "neither ownership transfer nor actor binding may issue a local adapter epoch"
    );
    drop(probe);
    assert!(
        new.handler
            .bind_private_actor(&new.target, &fx.source, 1, &alice)
            .await
            .is_err()
    );
    let fresh_step = new.commit_private(&fx);
    positive(&new_link, &new, &bob, fresh_step).await;
    for actor in [&alice, &subscriber] {
        all_denied(&new_link, &new, actor).await;
    }
    // Real reconnect + clean library reopen, explicitly not daemon SIGKILL.
    old_link.close().await;
    new_link.close().await;
    let old = old.reopen(&fx.source).await;
    let new = new.reopen(&fx.source).await;
    let old_link = Link::connect(&fx, &old).await;
    let new_link = Link::connect(&fx, &new).await;
    denial(
        &old_link
            .session
            .request(request(&old, "manage.read", &alice, 928))
            .await
            .unwrap(),
    );
    let retained = old.handler.share_service(&old.target).unwrap();
    assert_eq!(
        retained.lock().unwrap().records(),
        history,
        "transfer/reopen must preserve original offline journal"
    );
    assert_eq!(
        retained.lock().unwrap().read_log(0, 65536).unwrap(),
        old_log,
        "deny export, not rewrite history"
    );
    positive(&new_link, &new, &bob, fresh_step).await;
    // Identical artifact retry remains byte-identical and cannot revive history.
    assert_eq!(
        k.commit_private_transfer("admin", &id(op), &acks, &fx.hub)
            .await
            .unwrap()
            .encode(),
        cert.encode()
    );
    old.handler.commit_private_transfer(&cert).await.unwrap();
    new.handler.commit_private_transfer(&cert).await.unwrap();
    denial(
        &new_link
            .session
            .request(request(&new, "manage.read", &subscriber, 929))
            .await
            .unwrap(),
    );
    old_link.close().await;
    new_link.close().await;
}
