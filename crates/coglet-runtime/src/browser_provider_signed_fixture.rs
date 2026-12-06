//! Test-local lifecycle/session helpers adapted from tests/device_lifecycle.rs
//! and tests/support/browser_joined.rs, kept inside cfg(test) so the existing
//! private original-TLS fixture needs no production/public constructor.
#![allow(dead_code)]
use crate::{DeviceConfig, DeviceHandler, TargetPin};
use coglet_mock::hub::MockHub;
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
    transport::{ALPN, Role, Session},
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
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
    PathBuf::from(
        std::env::var_os("COGLET_SIGNED_TEST_VALIDATOR")
            .expect("build the production validator and set COGLET_SIGNED_TEST_VALIDATOR"),
    )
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
) -> std::result::Result<crate::DurableStore, String> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        match crate::DurableStore::open(wal) {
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
    manage: bool,
    delegation_methods: Vec<&'static str>,
    pin_grant_generation: u64,
    pin_delegation_generation: u64,
    native_schedule: bool,
    /// Provision extra identities (other ticket, no ticket, other actor, narrow
    /// ticket) for hub.receipt cross-identity tests.
    extra_scopes: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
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
        }
    }
}

struct Env {
    _dir: tempfile::TempDir,
    root: PathBuf,
    clock: Clock,
    /// Number of trusted-clock samples taken by the handler (deterministic
    /// progress marker for a request blocked after its first authorization).
    reads: Clock,
    trap: Trap,
    hub: MockHub,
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
        let dir = tempfile::tempdir()?;
        let root = dir.path().to_owned();
        let clock: Clock = Arc::new(AtomicU64::new(T0));
        let reads: Clock = Arc::new(AtomicU64::new(0));
        let trap: Trap = Arc::new(Mutex::new(None));
        let hub_key = key(seed, 1);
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
        let authority_path = root.join("authority.sqlite");
        {
            let authority = Authority::open(&authority_path)?;
            authority.open_window(Duration::from_secs(30))?;
            let mut grants: Vec<Grant> = METHODS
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
                .collect();
            // Both identities are authorized by the ORIGINAL local invite;
            // a later scope/delegation cannot expand peer enrollment grants.
            grants.extend(METHODS.into_iter().map(|method| Grant {
                method: method.into(),
                target: Some(format!("coglet:{}", key(seed, 6).public())),
                expires: T0 + 100_000,
                generation: GRANT_GEN,
            }));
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
        let (device_session, session, serve) = attach(&hub, &endpoint, &handler).await?;
        Ok(Self {
            _dir: dir,
            root,
            clock,
            reads,
            trap,
            hub,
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
    ///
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
        let record = crate::cbor(&json!({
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

    async fn call(&self, request: Value) -> Value {
        self.session
            .request(request)
            .await
            .expect("session request completes with a terminal frame")
    }

    /// Replace the handler/authority as a process restart would: same WAL root,
    /// same Authority file, same device identity and connection.
    ///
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
            .join(crate::digest(self.coglet.as_bytes()))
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
) -> Result<(Session, Session, JoinHandle<()>)> {
    let invite = hub
        .invite(
            endpoint.id(),
            Duration::from_secs(60),
            vec![Grant {
                method: "hub.health".into(),
                target: None,
                expires: u64::MAX,
                generation: 0,
            }],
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
use crate::{NativeEngine, RuntimeService, SurfaceBinding, SurfaceSession, cbor, digest};
use coglet_types::browser_work::{BROWSER_PIN, BrowserBinding, INTENT_PIN, SUMMARY};
const INTENT: &str = include_str!("../../../spec/catalogs/intent.catalog.v2.json");
const BROWSER: &str =
    include_str!("../../../apps/softmax-mac/Resources/Catalogs/browser.catalog.v1.json");
const OPS: &[&str] = &[
    "intent.assign",
    "intent.complete",
    "browser.open",
    "browser.keep",
    "browser.stopped",
];
#[track_caller]
fn send(s: &mut SurfaceSession, kind: &str, body: Value, now: u64) {
    let status = s.send(&cbor(&json!({"type":kind,"body":body})).unwrap(), now);
    if status != 0 {
        let diagnostics: Vec<_> = std::iter::from_fn(|| s.pop()).collect();
        panic!("{kind} at {now} status {status}: {diagnostics:?}");
    }
}
fn session_with_grants(
    service: Arc<Mutex<RuntimeService>>,
    source: &str,
    target: &str,
    raw: &str,
    ops: &[&str],
    grants: &[&str],
) -> SurfaceSession {
    session_with_grants_epoch(service, source, target, raw, ops, grants, 1)
}
fn session_with_grants_epoch(
    service: Arc<Mutex<RuntimeService>>,
    source: &str,
    target: &str,
    raw: &str,
    ops: &[&str],
    grants: &[&str],
    epoch: u64,
) -> SurfaceSession {
    // The original speech adapter negotiates in the installed owner's REAL
    // existing native epoch (installation may already have anchored it).
    // Portable router/browser adapters below retain their explicit fixture clocks.
    let initial_now = if ops.contains(&"speech.work_intent") {
        service.lock().unwrap().supervised_now().unwrap()
    } else {
        100
    };
    let mut s = SurfaceSession::with_service(
        SurfaceBinding::new(source.into(), vec![target.into()]).unwrap(),
        service,
    )
    .unwrap();
    send(
        &mut s,
        "hello",
        json!({"surface":source,"offer":{"versions":["0.1"]},"clock":100,"correlation_id":"a".repeat(32)}),
        initial_now,
    );
    let a: Value = serde_json::from_str(raw).unwrap();
    let mut entries = vec![];
    let mut resources = vec![];
    for (name, res) in a["entries"].as_object().unwrap() {
        let mut e =
            json!({"name":name,"events":[],"reads":[],"actions":[],"exclusive":res,"schemas":{}});
        let mut present = false;
        for op in ops {
            let spec = &a["operations"][*op];
            if spec["entry"] != *name {
                continue;
            }
            present = true;
            let dir = match spec["direction"].as_str().unwrap() {
                "event" => "events",
                "read" => "reads",
                _ => "actions",
            };
            e[dir].as_array_mut().unwrap().push(json!(op));
            e["schemas"][*op] = spec["input"].clone();
        }
        if present || !res.as_array().unwrap().is_empty() {
            entries.push(e);
            resources.extend(res.as_array().unwrap().iter().cloned());
        }
    }
    send(
        &mut s,
        "capabilities",
        json!({"revision":1,"clock":101,"entries":entries,"correlation_id":"b".repeat(32)}),
        initial_now + 1,
    );
    send(
        &mut s,
        "grants",
        json!({"epoch":epoch,"entries":[{"coglet":target,"operations":grants,"resources":resources,"expires":60_000_000}],"correlation_id":"c".repeat(32)}),
        initial_now + 2,
    );
    s
}
fn step(service: &mut RuntimeService, code: &[u8], manifest: &Value, now: u64) -> Value {
    step_granted(service, code, manifest, now, OPS)
}
fn step_granted(
    service: &mut RuntimeService,
    code: &[u8],
    manifest: &Value,
    now: u64,
    grants: &[&str],
) -> Value {
    try_step_granted(service, code, manifest, now, grants).expect("admitted ordinary wake")
}
fn try_step_granted(
    service: &mut RuntimeService,
    code: &[u8],
    manifest: &Value,
    now: u64,
    grants: &[&str],
) -> Option<Value> {
    let budgets = &manifest["budgets"];
    let mut engine =
        NativeEngine::new(code.to_vec(), budgets, 128 * 1024 * 1024, 256 * 1024).unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut inputs = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]["inputs"]
        .clone();
    inputs["coglet"] = manifest["id"].clone();
    inputs["logical_time"] = json!(now);
    inputs["budgets"] = budgets.clone();
    inputs["grants"] = json!(grants);
    service.run_next(&inputs, &mut engine).unwrap()
}
fn action(result: &Value, operation: &str) -> Value {
    // Journal output is actual compiled guest output, not pre-seeded pending actions.
    let actions = result["journal"]["actions"]
        .as_array()
        .expect("step actions");
    assert_eq!(
        actions.len(),
        1,
        "operation={operation}, status={}, failure={}",
        result["journal"]["status"],
        result["journal"]["failure"]
    );
    assert_eq!(actions[0]["capability"], operation);
    actions[0].clone()
}
fn receipt_outcome(
    service: &mut RuntimeService,
    browser: &SurfaceSession,
    action: &Value,
    seq: u64,
    result: Value,
    now: u64,
) {
    let corr = action["correlation_id"].clone();
    service
        .record_surface_accept(
            browser,
            &json!({"id":action["id"],"correlation_id":corr,"accepted":true}),
            now,
        )
        .unwrap();
    service.record_surface_outcome(browser,&json!({"source":browser.surface(),"kind":"action.outcome","seq":seq,"logical_time":now+1,"correlation_id":corr,
        "payload":{"id":action["id"],"correlation_id":corr,"status":"succeeded","result":result}}),now+1).unwrap();
}
#[path = "browser_provider_signed_tests.rs"]
mod tests;
