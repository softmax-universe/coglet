// Shared signed-install, session, subprocess and receipt fixtures.
// Included at the harness root so existing descendants share private builders.
use coglet_mock::hub::MockHub;
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
    transport::{ALPN, Role, Session},
};
use coglet_runtime::{DeviceConfig, DeviceHandler, TargetPin};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::task::JoinHandle;

const T0: u64 = 1_800_000_000;
const DELEGATION_EXPIRES: u64 = T0 + 1_000;
const GRANT_GEN: u64 = 7;
const TICKET: &str = "abababababababababababababababab";
const OTHER_TICKET: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
const NARROW_TICKET: &str = "efefefefefefefefefefefefefefefef";
const DELEGATION_GEN: u64 = 9;
const METHODS: [&str; 6] = [
    "manage.patch",
    "hub.install",
    "hub.start",
    "hub.stop",
    "hub.status",
    "hub.receipt",
];
const WASM_WAT: &str = "(module (memory (export \"memory\") 1 2) \
    (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) \
    (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))";

#[cfg(feature = "native-engine")]
const NATIVE: bool = true;
#[cfg(not(feature = "native-engine"))]
const NATIVE: bool = false;

type Clock = Arc<AtomicU64>;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Use the runtime package's installed shared validator, built by Cargo.
fn validator_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_coglet-runtime-git-validator"))
}

fn key(seed: u8, role: u8) -> SecretKey {
    let mut bytes = [seed; 32];
    bytes[31] = role;
    SecretKey::from_bytes(&bytes)
}

/// One-shot action run inside the handler's N-th trusted-clock sample.
type Trap = Arc<Mutex<Option<(u64, Box<dyn FnOnce() + Send>)>>>;

fn clock_fn(
    clock: &Clock,
    reads: &Clock,
    trap: &Trap,
) -> Arc<dyn Fn() -> Option<u64> + Send + Sync> {
    let (clock, reads, trap) = (clock.clone(), reads.clone(), trap.clone());
    Arc::new(move || {
        let n = reads.fetch_add(1, Ordering::SeqCst) + 1;
        let action = {
            let mut armed = trap.lock().unwrap();
            if armed.as_ref().is_some_and(|(at, _)| *at == n) {
                armed.take().map(|(_, action)| action)
            } else {
                None
            }
        };
        if let Some(action) = action {
            action();
        }
        Some(clock.load(Ordering::SeqCst))
    })
}

/// Open the runtime's single-writer WAL for an independent test read once every
/// in-process owner has let go of it.
///
/// A live `DeviceHandler` has a detached receiver driver (`resume_receiver`,
/// 250 ms ticks) that, for an installed-or-not WAL file the handler has not
/// cached a coordinator for, transiently opens the file under the handler's own
/// service mutex (`original_setup`) and holds the flock across two fsyncs. A
/// test thread reading the same path outside that mutex can therefore observe
/// `WAL already owned` although no coordinator survives. That is the
/// handler's custody serialising a read-only probe, not a leaked owner, so the
/// observer waits on the lock itself: only `WAL already owned` is retried, any
/// other open error is returned at once, and a lock that is still held at
/// `within` is returned as an error naming the last refusal (never waived).
async fn open_wal_when_unowned(
    wal: &Path,
    within: Duration,
) -> std::result::Result<coglet_runtime::DurableStore, String> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        match coglet_runtime::DurableStore::open(wal) {
            Ok(store) => return Ok(store),
            Err(owned) if owned.starts_with("WAL already owned:") => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(format!("WAL still owned after {within:?}: {owned}"));
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            Err(other) => return Err(other),
        }
    }
}

fn sign(key: &SecretKey, purpose: &str, statement: Value) -> Value {
    let signature = key.sign(&signing::preimage(purpose, &statement).unwrap());
    json!({"signature":hex::encode(signature.to_bytes()),"signer":key.public().to_string(),"statement":statement})
}

fn correlation(n: u64) -> String {
    format!("{n:032x}")
}

/// Scenario knobs. Defaults are the happy path.
#[derive(Clone)]
struct Options {
    export_target: Option<String>,
    canonical_hub_store: bool,
    manage: bool,
    delegation_methods: Vec<&'static str>,
    pin_grant_generation: u64,
    pin_delegation_generation: u64,
    native_schedule: bool,
    /// Provision extra identities (other ticket, no ticket, other actor, narrow
    /// ticket) for hub.receipt cross-identity tests.
    extra_scopes: bool,
    /// Second signed local identity must be admitted in ORIGINAL enrollment.
    additional_grants: Vec<Grant>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            export_target: None,
            canonical_hub_store: false,
            manage: false,
            delegation_methods: vec![
                "manage.patch",
                "hub.install",
                "hub.start",
                "hub.stop",
                "hub.status",
                "hub.receipt",
            ],
            pin_grant_generation: GRANT_GEN,
            pin_delegation_generation: DELEGATION_GEN,
            native_schedule: NATIVE,
            extra_scopes: false,
            additional_grants: vec![],
        }
    }
}

impl Options {
    /// Default scenario plus the extra identities hub.receipt tests need.
    fn receipts() -> Self {
        Self {
            extra_scopes: true,
            ..Self::default()
        }
    }
}

struct Env {
    authority_path: PathBuf,
    _dir: tempfile::TempDir,
    root: PathBuf,
    clock: Clock,
    /// Number of trusted-clock samples taken by the handler (deterministic
    /// progress marker for a request blocked after its first authorization).
    reads: Clock,
    trap: Trap,
    hub: MockHub,
    _reference_listener: Option<incoming_listener::Backend>,
    _adapter_root: Option<std::fs::File>,
    hub_key: SecretKey,
    coglet_key: SecretKey,
    coglet: String,
    actor: String,
    other_actor: String,
    ticket: String,
    endpoint: Endpoint,
    device_session: Session,
    session: Session,
    handler: Option<DeviceHandler>,
    serve: JoinHandle<()>,
    config: DeviceConfig,
    seq: u64,
    delegation_methods: Vec<&'static str>,
}

impl Env {
    /// `seed` gives each concurrent test distinct router/device/coglet identities;
    /// session scheduler budgets are shared per authenticated (local, peer).
    async fn new(seed: u8, options: Options) -> Result<Self> {
        Self::new_listener(seed, options, false).await
    }

    async fn new_listener(seed: u8, options: Options, reference: bool) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().to_owned();
        let clock: Clock = Arc::new(AtomicU64::new(T0));
        let reads: Clock = Arc::new(AtomicU64::new(0));
        let trap: Trap = Arc::new(Mutex::new(None));
        let hub_key = if reference {
            SecretKey::from_bytes(&[2; 32])
        } else {
            key(seed, 1)
        };
        let device_key = key(seed, 2);
        let coglet_key = key(seed, 3);
        let coglet = format!("coglet:{}", coglet_key.public());
        let actor = format!("hub:{}", hub_key.public());
        let ticket = TICKET.to_owned();
        let other_actor = format!("hub:{}", key(seed, 9).public());
        let hub = MockHub::with_clock(hub_key.clone(), Arc::new(|| Some(T0))).await?;
        let endpoint = Endpoint::builder(presets::Minimal)
            .secret_key(device_key.clone())
            .bind()
            .await?;

        // Operator provisioning of the device's own durable Authority.
        let authority_path = root.join(if options.canonical_hub_store {
            "kernel.db"
        } else {
            "authority.sqlite"
        });
        {
            let authority = Authority::open(&authority_path)?;
            authority.open_window(Duration::from_secs(30))?;
            let grants: Vec<Grant> = METHODS
                .iter()
                .copied()
                .chain(
                    [
                        "manage.read",
                        "manage.write",
                        "hub.inbox",
                        "hub.cancel",
                        "manage.pause",
                        "manage.step",
                        "hub.actions",
                        "manage.tail_log",
                    ]
                    .into_iter()
                    .filter(|_| options.manage),
                )
                .map(|method| Grant {
                    method: method.into(),
                    target: Some(coglet.clone()),
                    expires: T0 + 100_000,
                    generation: GRANT_GEN,
                })
                .chain(options.additional_grants.clone())
                .collect();
            let invite =
                authority.issue_invite(hub.id(), Duration::from_secs(30), grants.clone())?;
            authority.enroll(hub.id(), Some(&invite))?;
            let scope = Scope {
                actor: actor.clone(),
                ticket: Some(ticket.clone()),
            };
            for grant in &grants {
                authority.provision_scope(hub.id(), &scope, grant)?;
            }
            // Further provisioned identities for cross-identity receipt tests:
            // same actor/other ticket, same actor without a ticket, another actor,
            // and a ticket that may poll receipts but holds no lifecycle grant.
            let other_actor = format!("hub:{}", key(seed, 9).public());
            for (who, ticket) in [
                (&actor, Some(OTHER_TICKET)),
                (&actor, None),
                (&other_actor, Some(TICKET)),
            ]
            .into_iter()
            .filter(|_| options.extra_scopes)
            {
                let scope = Scope {
                    actor: who.clone(),
                    ticket: ticket.map(str::to_owned),
                };
                for grant in grants
                    .iter()
                    .filter(|g| METHODS.contains(&g.method.as_str()))
                {
                    authority.provision_scope(hub.id(), &scope, grant)?;
                }
            }
            let narrow = Scope {
                actor: actor.clone(),
                ticket: Some(NARROW_TICKET.to_owned()),
            };
            for grant in grants.iter().filter(|g| {
                options.extra_scopes && (g.method == "hub.receipt" || g.method == "hub.status")
            }) {
                authority.provision_scope(hub.id(), &narrow, grant)?;
            }
            let delegation = Self::delegation_for(
                &coglet_key,
                &coglet,
                hub.id().to_string(),
                endpoint.id().to_string(),
                DELEGATION_GEN,
                DELEGATION_EXPIRES,
                &options.delegation_methods,
            );
            authority
                .accept_delegation(hub.id(), endpoint.id(), &coglet, &delegation, || Some(T0))?;
        }

        let mut targets = BTreeMap::new();
        let native_schedule = options.native_schedule.then(|| {
            json!({"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8_388_608,"stack_bytes":65_536})
        });
        targets.insert(
            coglet.clone(),
            serde_json::from_value::<TargetPin>(json!({
                "grant_generation": options.pin_grant_generation,
                "delegation_generation": options.pin_delegation_generation,
                "native_schedule": native_schedule,
                "manage": if options.manage { json!({"read_paths":["/data/","@step/"],"write_paths":["/data/notes/"]}) } else { json!({}) },
            }))?,
        );
        std::fs::write(root.join("kill.json"), b"{\"latched\":false}")?;
        let config = DeviceConfig {
            hub: hub.id(),
            device: endpoint.id(),
            wal_root: root.join("wal"),
            quarantine: root.join("quarantine"),
            catalog: json!([]),
            grants: json!({"coglet":coglet,"operations":[],"resources":[]}),
            kill_switch: Some(root.join("kill.json")),
            targets,
            adapter: None,
            profile: None,
        };
        let handler = DeviceHandler::new(
            config.clone(),
            Authority::open(&authority_path)?,
            validator_path(),
            clock_fn(&clock, &reads, &trap),
        )?;
        let reference_listener = if reference {
            Some(incoming_listener::Backend::Reference(
                incoming_listener::Reference::start().await?,
            ))
        } else {
            None
        };
        let (device_session, session, serve) = match &reference_listener {
            Some(reference) => {
                incoming_listener::attach_reference(reference, &endpoint, &handler, &coglet).await?
            }
            None => attach_targets(&hub, &endpoint, &handler, &[Some(coglet.as_str()), options.export_target.as_deref()].into_iter().flatten().collect::<Vec<_>>()).await?,
        };
        Ok(Self {
            authority_path,
            _dir: dir,
            root,
            clock,
            reads,
            trap,
            hub,
            _reference_listener: reference_listener,
            _adapter_root: None,
            hub_key,
            coglet_key,
            coglet,
            actor,
            other_actor,
            ticket,
            endpoint,
            device_session,
            session,
            handler: Some(handler),
            serve,
            config,
            seq: 0,
            delegation_methods: options.delegation_methods,
        })
    }

    fn delegation_for(
        coglet_key: &SecretKey,
        coglet: &str,
        hub: String,
        device: String,
        generation: u64,
        expires: u64,
        methods: &[&str],
    ) -> Value {
        sign(
            coglet_key,
            "delegation",
            json!({"purpose":"delegation","coglet":coglet,"hub":hub,"device":device,
                "generation":generation,"expires":expires,"methods":methods}),
        )
    }

    /// The operator-provisioned delegation (the one stored by `Authority`).
    fn delegation(&self) -> Value {
        Self::delegation_for(
            &self.coglet_key,
            &self.coglet,
            self.hub.id().to_string(),
            self.endpoint.id().to_string(),
            DELEGATION_GEN,
            DELEGATION_EXPIRES,
            &self.delegation_methods,
        )
    }

    fn next(&mut self) -> String {
        self.seq += 1;
        correlation(self.seq)
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next();
        self.request_with(
            method,
            id,
            params,
            &self.actor.clone(),
            Some(self.ticket.clone()),
        )
    }

    fn request_with(
        &self,
        method: &str,
        id: String,
        params: Value,
        actor: &str,
        ticket: Option<String>,
    ) -> Value {
        let mut context = json!({"actor":actor});
        if let Some(ticket) = ticket {
            context["ticket"] = json!(ticket);
        }
        json!({"method":method,"target":self.coglet,"correlation_id":id,"timeout_ms":30_000,
            "params":params,"context":context})
    }

    /// Real current signed filesystem patch. Install names its exact code-tree
    /// hash; executable/provenance admission runs in the production receiver.
    fn bundle(&self, generation: u64, old: Option<&str>, extra: &[(&str, &[u8])]) -> PatchFixture {
        self.bundle_wasm(generation, old, extra, WASM_WAT)
    }

    fn bundle_wasm(
        &self,
        generation: u64,
        old: Option<&str>,
        extra: &[(&str, &[u8])],
        wasm_wat: &str,
    ) -> PatchFixture {
        self.bundle_guest(generation, old, extra, wasm_wat, 10000)
    }

    fn bundle_guest(
        &self,
        generation: u64,
        old: Option<&str>,
        extra: &[(&str, &[u8])],
        wat: &str,
        compute: u64,
    ) -> PatchFixture {
        let wasm = wat::parse_str(wat).unwrap();
        let mode = native_compute_mode();
        let manifest = json!({"version":"1.0","id":self.coglet,"subscriptions":[],
            "required_capabilities":[],"exclusive_outputs":[],
            "budgets":{"compute":compute,"compute_mode":mode,"memory_pages":2,
                "wall_time_us":2_000_000,"max_events":16,"host_bytes":65536}});
        self.bundle_code(generation, old, extra, &wasm, &manifest)
    }

    /// Signed filesystem patch for a compiled guest and explicit manifest.
    fn bundle_code(
        &self,
        generation: u64,
        old: Option<&str>,
        extra: &[(&str, &[u8])],
        wasm: &[u8],
        manifest: &Value,
    ) -> PatchFixture {
        use coglet_proto::manage_patch::{Patch, code_tree_hash};
        let record = coglet_runtime::cbor(&json!({
            "version":"2.0","source_tree":"ab".repeat(32),
            "recipe_sha256":"11".repeat(32),"policy_sha256":"22".repeat(32),
            "transform_sha256":"33".repeat(32),
            "original_sha256":hex::encode(Sha256::digest(wasm)),
            "rewritten_sha256":hex::encode(Sha256::digest(wasm))
        }))
        .unwrap();
        let mut files = BTreeMap::from([
            (
                "manifest.json".into(),
                hex::encode(serde_json::to_vec(manifest).unwrap()),
            ),
            ("bin/step.wasm".into(), hex::encode(wasm)),
            ("build/provenance.cbor".into(), hex::encode(record)),
        ]);
        for (path, bytes) in extra {
            files.insert((*path).into(), hex::encode(bytes));
        }
        let tip = code_tree_hash(&files).unwrap();
        let changes: Vec<_> = files
            .iter()
            .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
            .collect();
        let mut value = json!({"revision":tip,"generation":generation,"files":changes,"signature":"00".repeat(64)});
        if let Some(base) = old {
            value["base"] = json!(base);
        }
        let preimage = Patch::from_value(value.clone())
            .unwrap()
            .preimage(&self.hub.id().to_string(), &self.coglet)
            .unwrap();
        value["signature"] = json!(hex::encode(self.hub_key.sign(&preimage).to_bytes()));
        let bytes = coglet_proto::wire::encode(&value).unwrap();
        // `initial` is the install selector, not a signed ref statement. The
        // actual signature is inside the retained deterministic patch bytes.
        PatchFixture {
            bytes,
            initial: json!(tip),
            tip,
        }
    }

    async fn push(&mut self, bundle: &PatchFixture) -> Value {
        let request = self.request(
            "manage.patch",
            json!({"size":bundle.bytes.len(),
                "sha256":hex::encode(Sha256::digest(&bundle.bytes))}),
        );
        self.session
            .patch(request, &mut bundle.bytes.as_slice())
            .await
            .expect("patch reply")
    }

    async fn install(&mut self, initial: &Value, delegation: &Value) -> Value {
        let request = self.request(
            "hub.install",
            json!({"initial":initial,"delegation":delegation}),
        );
        self.call(request).await
    }
    async fn install_request(&mut self, id: String, initial: &Value) -> Value {
        let request = self.request_with(
            "hub.install",
            id,
            json!({"initial":initial,"delegation":self.delegation()}),
            &self.actor.clone(),
            Some(self.ticket.clone()),
        );
        self.call(request).await
    }
    async fn simple(&mut self, method: &str) -> Value {
        let request = self.request(method, json!({}));
        self.call(request).await
    }
    async fn call(&self, request: Value) -> Value {
        self.session
            .request(request)
            .await
            .expect("session request completes with a terminal frame")
    }

    /// Replace the handler/authority as a process restart would: same WAL root,
    /// same Authority file, same device identity and connection.
    async fn restart_handler(&mut self) {
        self.retire_handler().await;
        self.reopen_handler(true).await;
    }

    /// Test-local owner retirement, never a copy of a still-owned WAL.
    async fn retire_handler(&mut self) -> PathBuf {
        let retired = self.handler.as_ref().and_then(|handler| {
            handler
                .share_service(&self.coglet)
                .map(|service| Arc::downgrade(&service))
        });
        self.serve.abort();
        let _ = (&mut self.serve).await;
        drop(self.handler.take());
        if let Some(retired) = retired {
            tokio::time::timeout(Duration::from_secs(5), async {
                while retired.upgrade().is_some() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("old handler releases the coordinator");
        }
        // Aborting Session::serve aborts stream tasks, but they may still hold
        // the old handler until their async cancellation is driven. A new
        // handler has an independent coordinator map; do not race its first
        // request against the old coordinator's OS flock destruction.
        let wal = self
            .config
            .wal_root
            .join(coglet_runtime::digest(self.coglet.as_bytes()))
            .join("state.wal");
        if wal.exists() {
            drop(
                open_wal_when_unowned(&wal, Duration::from_secs(5))
                    .await
                    .expect("old stream tasks release the WAL lock"),
            );
        }
        wal
    }

    async fn reopen_handler(&mut self, recover_running: bool) {
        let handler = DeviceHandler::new(
            self.config.clone(),
            Authority::open(&self.authority_path).unwrap(),
            validator_path(),
            clock_fn(&self.clock, &self.reads, &self.trap),
        )
        .unwrap();
        if recover_running {
            handler.recover_running().await.unwrap();
        }
        self.serve = tokio::spawn(serve(self.device_session.clone(), handler.clone()));
        self.handler = Some(handler);
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.serve.abort();
    }
}

struct PatchFixture {
    bytes: Vec<u8>,
    initial: Value,
    tip: String,
}

#[cfg(feature = "native-engine")]
fn native_compute_mode() -> String {
    coglet_engine_wamr::COMPUTE_MODE.into()
}
#[cfg(not(feature = "native-engine"))]
fn native_compute_mode() -> String {
    "fixture.interpreter".into()
}

async fn serve(session: Session, handler: DeviceHandler) {
    let _ = session.serve(Arc::new(handler)).await;
}

/// Device enrolls with the (mock) router over real iroh, then serves the handler.
/// Returns (device-side session, router-side session, serve task).
async fn attach(
    hub: &MockHub,
    endpoint: &Endpoint,
    handler: &DeviceHandler,
    target: Option<&str>,
) -> Result<(Session, Session, JoinHandle<()>)> {
    attach_targets(hub, endpoint, handler, &target.into_iter().collect::<Vec<_>>()).await
}
async fn attach_targets(
    hub: &MockHub, endpoint: &Endpoint, handler: &DeviceHandler, targets: &[&str],
) -> Result<(Session, Session, JoinHandle<()>)> {
    let invite = hub
        .invite(
            endpoint.id(),
            Duration::from_secs(60),
            std::iter::once(Grant {
                method: "hub.health".into(),
                target: None,
                expires: u64::MAX,
                generation: 0,
            })
            .chain(targets.iter().copied().flat_map(|target| {
                ["hub.actions", "hub.events"]
                    .into_iter()
                    .map(move |method| Grant {
                        method: method.into(),
                        target: Some(target.into()),
                        expires: T0 + 1000,
                        generation: GRANT_GEN,
                    })
            }))
            .collect(),
        )
        .await?;
    let connection = endpoint.connect(hub.addr(), ALPN).await?;
    let device = Session::new(connection, endpoint.id(), Role::Device)?;
    device
        .request(
            json!({"method":"hub.enroll","target":null,"timeout_ms":5000,
            "correlation_id":"ab".repeat(16),
            "params":{"offer":{"versions":["2.0"]},"invite":invite}}),
        )
        .await?;
    let job = tokio::spawn(serve(device.clone(), handler.clone()));
    for _ in 0..200 {
        if let Some(session) = hub.session(endpoint.id()).await {
            return Ok((device, session, job));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Err("router never registered the device session".into())
}

// ---- reply helpers -------------------------------------------------------

fn error_code(reply: &Value) -> String {
    assert_eq!(reply["type"], "error", "expected error frame: {reply}");
    reply["error"]["code"].as_str().unwrap().to_owned()
}
fn applied(reply: &Value) -> &Value {
    assert_eq!(reply["type"], "reply", "expected success: {reply}");
    assert_eq!(reply["result"]["state"], "applied", "{reply}");
    assert_eq!(reply["result"]["error"], Value::Null);
    &reply["result"]
}
fn denied(reply: &Value) {
    assert_eq!(error_code(reply), "permission_denied", "{reply}");
}
fn state(reply: &Value) -> (String, Value) {
    assert_eq!(reply["type"], "reply", "status failed: {reply}");
    (
        reply["result"]["state"].as_str().unwrap().to_owned(),
        reply["result"]["live_tree"].clone(),
    )
}

/// push -> install, returning (bundle, install receipt).
async fn pushed_and_installed(env: &mut Env) -> (PatchFixture, Value) {
    let bundle = env.bundle(1, None, &[]);
    let pushed = env.push(&bundle).await;
    assert_eq!(pushed["result"]["state"], "applied", "{pushed}");
    let delegation = env.delegation();
    let receipt = env.install(&bundle.initial, &delegation).await;
    applied(&receipt);
    (bundle, receipt)
}

macro_rules! timed {
    ($body:expr) => {
        tokio::time::timeout(Duration::from_secs(120), $body)
            .await
            .expect("test exceeded its bounded deadline")
    };
}
/// Own every subprocess immediately: assertions/timeouts also SIGKILL and reap.
struct ChildGuard(std::process::Child);
impl ChildGuard {
    fn spawn(config: &Path, log: &Path) -> Self {
        let stderr = std::fs::File::create(log).unwrap();
        Self(
            Command::new(env!("CARGO_BIN_EXE_cogletd"))
                .arg("--router-service")
                .arg(config)
                .env("TOKIO_WORKER_THREADS", "2")
                .stdout(std::process::Stdio::null())
                .stderr(stderr)
                .spawn()
                .unwrap(),
        )
    }
    fn kill_and_wait(&mut self) {
        self.0.kill().unwrap();
        let status = self.0.wait().unwrap();
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(libc::SIGKILL));
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn child_session(
    hub: &MockHub,
    device: iroh::EndpointId,
    child: &mut ChildGuard,
    log: &Path,
) -> Session {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        if let Some(status) = child.0.try_wait().unwrap() {
            panic!(
                "cogletd exited {status}: {}",
                std::fs::read_to_string(log).unwrap()
            );
        }
        if let Some(session) = hub.session(device).await {
            // Hub registration precedes enrollment; requests queue until the child
            // starts its handler. A completed lifecycle request proves readiness.
            return session;
        }
        tokio::task::yield_now().await;
    }
    panic!(
        "cogletd never connected: {}",
        std::fs::read_to_string(log).unwrap()
    );
}
fn begin_push(env: &mut Env, bundle: &PatchFixture) -> (String, JoinHandle<Value>) {
    begin_push_with_timeout(env, bundle, 30_000)
}

fn begin_push_with_timeout(
    env: &mut Env,
    bundle: &PatchFixture,
    timeout_ms: u64,
) -> (String, JoinHandle<Value>) {
    let mut request = env.request(
        "manage.patch",
        json!({
        "size":bundle.bytes.len(),"sha256":hex::encode(Sha256::digest(&bundle.bytes))}),
    );
    request["timeout_ms"] = json!(timeout_ms);
    let id = request["correlation_id"].as_str().unwrap().to_owned();
    let session = env.session.clone();
    let bytes = bundle.bytes.clone();
    (
        id,
        tokio::spawn(async move { session.patch(request, &mut bytes.as_slice()).await.unwrap() }),
    )
}

async fn wait_applied(env: &mut Env, id: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let receipt = result_of(&receipt_of(env, id).await);
            if receipt["state"] == "applied" {
                break receipt;
            }
            assert_eq!(receipt["state"], "queued");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

/// `hub.receipt {operation_id}` as `actor`/`ticket`, against `env.coglet`.
async fn receipt_as(env: &mut Env, id: &str, actor: &str, ticket: Option<&str>) -> Value {
    let correlation_id = env.next();
    let request = env.request_with(
        "hub.receipt",
        correlation_id,
        json!({ "operation_id": id }),
        actor,
        ticket.map(str::to_owned),
    );
    env.call(request).await
}

async fn receipt_of(env: &mut Env, id: &str) -> Value {
    let (actor, ticket) = (env.actor.clone(), env.ticket.clone());
    receipt_as(env, id, &actor, Some(&ticket)).await
}

/// Expected terminal projection for an initial push's earlier admission
/// observation. No reply is injected; callers poll the actual device above.
fn terminal_initial(reply: &Value) -> Value {
    let mut result = reply["result"].clone();
    if result["state"] == "queued" {
        result["state"] = json!("applied");
        result["step"] = json!(0);
    }
    result
}

fn result_of(reply: &Value) -> Value {
    assert_eq!(reply["type"], "reply", "expected a receipt: {reply}");
    reply["result"].clone()
}

/// Typed error body without the per-request correlation ID.
fn error_of(reply: &Value) -> Value {
    assert_eq!(reply["type"], "error", "expected an error: {reply}");
    reply["error"].clone()
}

fn operation_id(reply: &Value) -> String {
    reply["result"]["operation_id"].as_str().unwrap().to_owned()
}

fn status_step(reply: &Value) -> u64 {
    reply["result"]["step"].as_u64().unwrap()
}

/// push -> install -> stop under the primary scope; returns the three replies.
async fn push_install_stop(env: &mut Env) -> (Value, Value, Value) {
    let bundle = env.bundle(1, None, &[]);
    let pushed = env.push(&bundle).await;
    assert_eq!(pushed["result"]["state"], "applied", "{pushed}");
    let delegation = env.delegation();
    let installed = env.install(&bundle.initial, &delegation).await;
    applied(&installed);
    let stopped = env.simple("hub.stop").await;
    applied(&stopped);
    (pushed, installed, stopped)
}
