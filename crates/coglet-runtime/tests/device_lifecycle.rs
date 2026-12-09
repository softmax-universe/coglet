//! Real-iroh router -> device lifecycle tests against the actual `DeviceHandler`.
//!
//! The router side is `coglet-mock`'s `MockHub` (real iroh endpoint + shared hub
//! kernel); the device side is the production `DeviceHandler` served through a
//! real `Session`. Filesystem patches are signed with the router key and checked
//! by the actual receiver's executable/provenance admission. Authority (enrollment grants, exact
//! scopes, the coglet-signed delegation) is pre-provisioned locally by the
//! operator; no remote delegation acceptance and no test-only flags are used.
//!
//! `hub.start` needs the native engine. Without `--features native-engine` the
//! tests prove start fails closed (no mock fallback); with it they prove
//! start -> running -> stop. A separate native test explicitly invokes the installed
//! guest through the handler's shared RuntimeService (not an adapter socket).
#![cfg(any(target_os = "linux", target_os = "macos"))]
// macOS includes this module only as the shared signed-install harness; all
// lifecycle/fault-injection tests remain Linux-only.
#![cfg_attr(target_os = "macos", allow(dead_code, unused_imports, unused_macros))]

#[cfg(all(
    feature = "native-engine",
    not(feature = "browser-installed-router-tests")
))]
#[path = "support/database_receiver.rs"]
mod database_receiver;

#[path = "support/browser_joined.rs"]
mod browser_joined;
#[cfg(target_os = "linux")]
#[path = "support/browser_registration.rs"]
mod browser_registration;
#[cfg(feature = "browser-installed-router-tests")]
#[path = "support/browser_installed_setup.rs"]
mod installed_browser;
#[cfg(target_os = "linux")]
#[path = "support/work_retirement_store.rs"]
mod work_retirement_store;
// Keep the finite composition positives in the existing required native Linux
// lifecycle CI invocation. The standalone target also executes on macOS (the outer
// Linux gate here is NOT credited as Apple execution).
#[cfg(all(target_os = "linux", feature = "native-engine"))]
#[path = "multi_adapter_daemon.rs"]
mod multi_adapter_daemon;

#[path = "support/incoming_action_listener.rs"]
mod incoming_listener;
#[cfg(target_os = "linux")]
#[path = "support/installed_basis.rs"]
mod installed_basis;
#[cfg(target_os = "linux")]
#[path = "support/patch_receipt_custody.rs"]
mod patch_receipt_custody;
#[cfg(target_os = "linux")]
#[path = "support/device_receiver.rs"]
mod receiver_tests;
#[cfg(target_os = "linux")]
#[path = "support/retired_receipt.rs"]
mod retired_receipt;
#[cfg(target_os = "linux")]
#[path = "support/wal_readiness.rs"]
mod wal_readiness;
#[cfg(target_os = "linux")]
#[path = "support/wal_snapshot.rs"]
mod wal_snapshot;
#[cfg(target_os = "linux")]
use wal_readiness::{wait_wal_code_fence_released, wal_code_fence_released};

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

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wal_observer_waits_for_a_transient_owner_but_not_a_persistent_one() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("state.wal");
    // Hold the real lock until the observer has actually polled and stayed
    // pending. Scheduling cannot release the owner before the observation.
    let owner = coglet_runtime::DurableStore::open(&wal).unwrap();
    assert!(
        coglet_runtime::DurableStore::open(&wal)
            .err()
            .expect("owner really holds the WAL")
            .starts_with("WAL already owned:")
    );
    let waiting = open_wal_when_unowned(&wal, Duration::from_secs(5));
    tokio::pin!(waiting);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), &mut waiting)
            .await
            .is_err(),
        "observer must remain pending while the owner holds the lock"
    );
    drop(owner);
    let store = waiting.await.expect("transient owner releases");
    assert!(store.state().is_none() && store.records().is_empty());
    // A persistent owner (`store`, still held) is never waived: the same
    // helper reports it once its bound passes.
    let refused = open_wal_when_unowned(&wal, Duration::from_millis(100))
        .await
        .err()
        .expect("persistent owner times out");
    assert!(refused.starts_with("WAL still owned after"), "{refused}");
    drop(store);
    drop(
        open_wal_when_unowned(&wal, Duration::from_millis(100))
            .await
            .expect("released owner is observable again"),
    );
    // Non-lock failures are not retried.
    let missing = dir.path().join("absent").join("state.wal");
    let error = open_wal_when_unowned(&missing, Duration::from_secs(5))
        .await
        .err()
        .expect("missing directory is refused");
    assert!(!error.starts_with("WAL"), "{error}");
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
            None => attach(&hub, &endpoint, &handler, Some(&coglet)).await?,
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
            .chain(target.into_iter().flat_map(|target| {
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

#[cfg(target_os = "linux")]
#[path = "support/generation_lifetime.rs"]
mod generation_lifetime;
#[cfg(target_os = "linux")]
#[path = "support/installed_push_cases.rs"]
mod installed_push_cases;
#[cfg(target_os = "linux")]
#[path = "support/preinstall_cancel.rs"]
mod preinstall_cancel;
// M1b.1 shadow-turn skeleton. Its two named tests share this file's real iroh/cogletd
// fixture (Env, MockHub, ChildGuard), so the module lives here instead of a standalone
// tests/shadow_turn.rs that would need a verbatim copy of that fixture.
#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[path = "support/shadow_turn.rs"]
mod shadow_turn;

// ---- tests ---------------------------------------------------------------

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn push_install_stopped_then_stop_and_repeat_receipt() {
    timed!(async {
        let mut env = Env::new(0x21, Options::default()).await.unwrap();
        // Not yet installed: status is the stopped default with no live commit.
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), Value::Null)
        );
        let (bundle, receipt) = pushed_and_installed(&mut env).await;
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
        // Identical install (same correlation id) returns the original receipt;
        // a new correlation id for the same installed identity does too.
        let same_id = receipt["correlation_id"].as_str().unwrap().to_owned();
        assert_eq!(env.install_request(same_id, &bundle.initial).await, receipt);
        let original_id = receipt["result"]["operation_id"].clone();
        let again = env
            .install_request(correlation(1001), &bundle.initial)
            .await;
        assert_eq!(again["result"]["operation_id"], original_id, "{again}");
        assert_eq!(again["result"], receipt["result"]);
        // Install did not start it, and stopping a stopped coglet is idempotent.
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        applied(&env.simple("hub.stop").await);
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        // A known-but-unimplemented method is denied (if its request is schema-valid).
        let fetch = env.request("hub.cancel", json!({"id":"cd".repeat(16)}));
        if let Ok(frame) = env.session.request(fetch).await {
            denied(&frame);
        }
    });
}

#[cfg(not(feature = "native-engine"))]
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_fails_closed_without_native_engine_and_stays_stopped() {
    timed!(async {
        // No schedule pin, and a schedule pin without the feature: both refuse.
        for (seed, schedule) in [(0x22, false), (0x23, true)] {
            let options = Options {
                native_schedule: schedule,
                ..Options::default()
            };
            let mut env = Env::new(seed, options).await.unwrap();
            let (bundle, _) = pushed_and_installed(&mut env).await;
            let started = env.simple("hub.start").await;
            assert_eq!(error_code(&started), "unavailable", "{started}");
            // No mock fallback: the coglet never became running.
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), json!(bundle.tip))
            );
        }
    });
}

#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn install_start_running_stop_with_native_engine() {
    timed!(async {
        let mut env = Env::new(0x24, Options::default()).await.unwrap();
        let (bundle, _) = pushed_and_installed(&mut env).await;
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        let started = env.simple("hub.start").await;
        applied(&started);
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("running".into(), json!(bundle.tip))
        );
        // Repeating start is idempotent.
        applied(&env.simple("hub.start").await);
        assert_eq!(state(&env.simple("hub.status").await).0, "running");
        applied(&env.simple("hub.stop").await);
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
        // Durable stop survives a handler/authority restart.
        env.restart_handler().await;
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
        applied(&env.simple("hub.start").await);
        assert_eq!(state(&env.simple("hub.status").await).0, "running");
        // A running coglet restarts into its durable running state, and stop works.
        env.restart_handler().await;
        assert_eq!(state(&env.simple("hub.status").await).0, "running");
        applied(&env.simple("hub.stop").await);
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wal_restart_preserves_installed_and_stopped_state() {
    timed!(async {
        let mut env = Env::new(0x25, Options::default()).await.unwrap();
        let (bundle, receipt) = pushed_and_installed(&mut env).await;
        applied(&env.simple("hub.stop").await);
        for _ in 0..2 {
            env.restart_handler().await;
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), json!(bundle.tip))
            );
        }
        // The durable install receipt is replayed exactly after restart, and
        // the accepted ref still permits only the installed identity.
        assert_eq!(
            env.install_request(correlation(2000), &bundle.initial)
                .await["result"],
            receipt["result"]
        );
        // An install of a different (unaccepted) commit is refused post-restart.
        let other = env.bundle(2, Some(&bundle.tip), &[("note.txt", b"x")]);
        denied(&env.install(&other.initial, &env.delegation()).await);
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn install_rejects_wrong_expired_and_wrong_generation_signed_delegations() {
    timed!(async {
        let mut env = Env::new(0x26, Options::default()).await.unwrap();
        let bundle = env.bundle(1, None, &[]);
        assert_eq!(env.push(&bundle).await["result"]["state"], "applied");
        let methods = Options::default().delegation_methods;
        let hub = env.hub.id().to_string();
        let device = env.endpoint.id().to_string();
        let other_node = key(0x66, 9).public().to_string();
        let other_hub = key(0x67, 9).public().to_string();
        let forged = |hub: String,
                      device: String,
                      generation: u64,
                      expires: u64,
                      signer: &SecretKey,
                      coglet: &str| {
            Env::delegation_for(signer, coglet, hub, device, generation, expires, &methods)
        };
        let impostor = key(0x68, 9);
        let cases = [
            (
                "wrong node",
                forged(
                    hub.clone(),
                    other_node,
                    DELEGATION_GEN,
                    DELEGATION_EXPIRES,
                    &env.coglet_key,
                    &env.coglet,
                ),
            ),
            (
                "wrong hub",
                forged(
                    other_hub,
                    device.clone(),
                    DELEGATION_GEN,
                    DELEGATION_EXPIRES,
                    &env.coglet_key,
                    &env.coglet,
                ),
            ),
            (
                "expired",
                forged(
                    hub.clone(),
                    device.clone(),
                    DELEGATION_GEN,
                    T0,
                    &env.coglet_key,
                    &env.coglet,
                ),
            ),
            (
                "generation behind",
                forged(
                    hub.clone(),
                    device.clone(),
                    DELEGATION_GEN - 1,
                    DELEGATION_EXPIRES,
                    &env.coglet_key,
                    &env.coglet,
                ),
            ),
            (
                "generation ahead",
                forged(
                    hub.clone(),
                    device.clone(),
                    DELEGATION_GEN + 1,
                    DELEGATION_EXPIRES,
                    &env.coglet_key,
                    &env.coglet,
                ),
            ),
            (
                "wrong signer",
                forged(
                    hub.clone(),
                    device.clone(),
                    DELEGATION_GEN,
                    DELEGATION_EXPIRES,
                    &impostor,
                    &env.coglet,
                ),
            ),
        ];
        for (name, delegation) in cases {
            // Session prevalidates signed install envelopes. Invoke the actual
            // receiver directly so malformed/expired signatures reach its gate.
            let request = env.request(
                "hub.install",
                json!({"initial":bundle.initial,"delegation":delegation}),
            );
            let reply = coglet_proto::transport::OperationHandler::handle(
                env.handler.as_ref().unwrap(),
                coglet_proto::transport::RequestContext {
                    invocation: std::sync::Arc::new(()),
                    peer: env.hub.id(),
                    local: env.endpoint.id(),
                    deadline: tokio::time::Instant::now() + Duration::from_secs(5),
                },
                request,
            )
            .await;
            let expected = if name == "wrong signer" {
                "invalid_argument"
            } else {
                "permission_denied"
            };
            assert_eq!(error_code(&reply), expected, "{name}: {reply}");
            // Nothing was installed by a rejected delegation.
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), Value::Null),
                "{name}"
            );
        }
        // Tampering with an otherwise valid signed delegation is also rejected.
        let mut tampered = env.delegation();
        tampered["statement"]["expires"] = json!(DELEGATION_EXPIRES + 1);
        let request = env.request(
            "hub.install",
            json!({"initial":bundle.initial,"delegation":tampered}),
        );
        let rejected = coglet_proto::transport::OperationHandler::handle(
            env.handler.as_ref().unwrap(),
            coglet_proto::transport::RequestContext {
                invocation: std::sync::Arc::new(()),
                peer: env.hub.id(),
                local: env.endpoint.id(),
                deadline: tokio::time::Instant::now() + Duration::from_secs(5),
            },
            request,
        )
        .await;
        assert_eq!(error_code(&rejected), "invalid_argument");
        assert_eq!(state(&env.simple("hub.status").await).1, Value::Null);
        // The exact provisioned delegation still installs.
        let good = env.delegation();
        applied(&env.install(&bundle.initial, &good).await);
        assert_eq!(state(&env.simple("hub.status").await).1, json!(bundle.tip));
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stored_delegation_expiry_and_clock_loss_deny_at_the_exact_second() {
    timed!(async {
        let mut env = Env::new(0x27, Options::default()).await.unwrap();
        let (bundle, receipt) = pushed_and_installed(&mut env).await;
        env.clock.store(DELEGATION_EXPIRES - 1, Ordering::SeqCst);
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        applied(&env.simple("hub.stop").await);
        // now == expires is already expired for every lifecycle method.
        env.clock.store(DELEGATION_EXPIRES, Ordering::SeqCst);
        for method in ["hub.status", "hub.start", "hub.stop"] {
            denied(&env.simple(method).await);
        }
        denied(
            &env.install_request(correlation(3000), &bundle.initial)
                .await,
        );
        env.clock
            .store(DELEGATION_EXPIRES + 10_000, Ordering::SeqCst);
        denied(&env.simple("hub.status").await);
        // Expiry is evaluated from the injected trusted clock, not cached: rewinding
        // it (a test-only fixture clock) restores access, and nothing was mutated.
        env.clock.store(DELEGATION_EXPIRES - 1, Ordering::SeqCst);
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
        assert_eq!(
            env.install_request(correlation(3001), &bundle.initial)
                .await["result"],
            receipt["result"]
        );
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn enrollment_grant_expiry_is_independent_of_delegation_expiry() {
    timed!(async {
        let mut env = Env::new(0x28, Options::default()).await.unwrap();
        let _ = pushed_and_installed(&mut env).await;
        // Grants and scopes expire after the delegation, so only the clock moving
        // past the (later) grant expiry could matter; delegation already denies.
        env.clock.store(T0 + 100_000, Ordering::SeqCst);
        denied(&env.simple("hub.status").await);
        // Pushes use the same enrollment authority and are denied at that time too.
        let bundle = env.bundle(2, None, &[("late.txt", b"x")]);
        let request = env.request(
            "manage.patch",
            json!({"size":bundle.bytes.len(),
                "sha256":hex::encode(Sha256::digest(&bundle.bytes))}),
        );
        if let Ok(frame) = env
            .session
            .patch(request, &mut bundle.bytes.as_slice())
            .await
        {
            denied(&frame);
        }
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_exact_method_and_wrong_generation_pins_are_denied() {
    timed!(async {
        // Delegation only grants install and status: start/stop are outside it even
        // though enrollment grants and scopes exist for them.
        let options = Options {
            delegation_methods: vec!["manage.patch", "hub.install", "hub.status"],
            ..Options::default()
        };
        let mut env = Env::new(0x29, options).await.unwrap();
        let bundle = env.bundle(1, None, &[]);
        assert_eq!(env.push(&bundle).await["result"]["state"], "applied");
        let provisioned = Env::delegation_for(
            &env.coglet_key,
            &env.coglet,
            env.hub.id().to_string(),
            env.endpoint.id().to_string(),
            DELEGATION_GEN,
            DELEGATION_EXPIRES,
            &["manage.patch", "hub.install", "hub.status"],
        );
        applied(&env.install(&bundle.initial, &provisioned).await);
        denied(&env.simple("hub.start").await);
        denied(&env.simple("hub.stop").await);
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
    });

    for (seed, options, name) in [
        (
            0x2a,
            Options {
                pin_delegation_generation: DELEGATION_GEN + 1,
                ..Options::default()
            },
            "delegation pin",
        ),
        (
            0x2b,
            Options {
                pin_grant_generation: GRANT_GEN + 1,
                ..Options::default()
            },
            "grant pin",
        ),
    ] {
        timed!(async {
            let mut env = Env::new(seed, options).await.unwrap();
            let bundle = env.bundle(1, None, &[]);
            // Push uses the grant pin: a wrong grant generation cannot even push.
            let request = env.request(
                "manage.patch",
                json!({"size":bundle.bytes.len(),
                    "sha256":hex::encode(Sha256::digest(&bundle.bytes))}),
            );
            let pushed = env
                .session
                .patch(request, &mut bundle.bytes.as_slice())
                .await;
            // Current patches require BOTH generation pins before credit. A
            // transport error is not a successful authority-negative assertion.
            let rejected = pushed.expect("typed pre-credit authority denial");
            assert_eq!(error_code(&rejected), "permission_denied", "{name}");
            let delegation = env.delegation();
            denied(&env.install(&bundle.initial, &delegation).await);
            denied(&env.simple("hub.status").await);
            denied(&env.simple("hub.start").await);
        });
    }
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unauthorized_peer_context_ticket_and_target_are_denied() {
    timed!(async {
        let mut env = Env::new(0x2c, Options::default()).await.unwrap();
        let (bundle, _) = pushed_and_installed(&mut env).await;
        let wrong_actor = format!("hub:{}", key(0x6a, 1).public());
        let other_ticket = "cd".repeat(16);
        let contexts = [
            ("wrong actor", wrong_actor.clone(), Some(env.ticket.clone())),
            ("wrong ticket", env.actor.clone(), Some(other_ticket)),
            ("missing ticket", env.actor.clone(), None),
        ];
        for (name, actor, ticket) in contexts {
            for method in ["hub.status", "hub.start", "hub.stop"] {
                let request =
                    env.request_with(method, correlation(4000), json!({}), &actor, ticket.clone());
                denied(&env.call(request).await);
                let _ = name;
            }
            let request = env.request_with(
                "hub.install",
                correlation(4001),
                json!({"initial":bundle.initial,"delegation":env.delegation()}),
                &actor,
                ticket.clone(),
            );
            let reply = env.call(request).await;
            assert_eq!(error_code(&reply), "permission_denied", "{name}");
        }
        // Unpinned target.
        let mut request = env.request("hub.status", json!({}));
        request["target"] = json!(format!("coglet:{}", key(0x6b, 3).public()));
        denied(&env.call(request).await);
        // The authorised context still works, so every denial was specific.
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");

        // A different router identity is not the pinned hub, even with a valid
        // iroh session and the correct-looking context.
        let rogue = MockHub::with_clock(key(0x6c, 1), Arc::new(|| Some(T0)))
            .await
            .unwrap();
        let (_device_session, rogue_session, job) =
            attach(&rogue, &env.endpoint, env.handler.as_ref().unwrap(), None)
                .await
                .unwrap();
        let reply = rogue_session
            .request(env.request_with(
                "hub.status",
                correlation(4002),
                json!({}),
                &env.actor,
                Some(env.ticket.clone()),
            ))
            .await
            .unwrap();
        denied(&reply);
        let reply = rogue_session
            .request(env.request_with(
                "hub.stop",
                correlation(4003),
                json!({}),
                &env.actor,
                Some(env.ticket.clone()),
            ))
            .await
            .unwrap();
        denied(&reply);
        let rogue_bundle = env.bundle(2, Some(&bundle.tip), &[("rogue.txt", b"x")]);
        let push = env.request(
            "manage.patch",
            json!({"size":rogue_bundle.bytes.len(),
                "sha256":hex::encode(Sha256::digest(&rogue_bundle.bytes))}),
        );
        if let Ok(frame) = rogue_session
            .patch(push, &mut rogue_bundle.bytes.as_slice())
            .await
        {
            denied(&frame);
        }
        job.abort();
        rogue.shutdown().await;
        // Nothing changed for the real router.
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn install_without_accepted_push_is_refused() {
    timed!(async {
        let mut env = Env::new(0x2d, Options::default()).await.unwrap();
        // Perfectly signed ref and delegation, but no push was ever accepted.
        let never_pushed = env.bundle(1, None, &[]);
        let delegation = env.delegation();
        denied(&env.install(&never_pushed.initial, &delegation).await);
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), Value::Null)
        );
        denied(&env.simple("hub.start").await);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_and_restart_revalidate_installed_artifact_not_newer_staged_ref() {
    timed!(async {
        let mut env = Env::new(0x2e, Options::default()).await.unwrap();
        let (bundle, _) = pushed_and_installed(&mut env).await;
        // Control: the installed commit is readable through status.
        assert_eq!(state(&env.simple("hub.status").await).1, json!(bundle.tip));
        if NATIVE {
            applied(&env.simple("hub.start").await);
            assert_eq!(state(&env.simple("hub.status").await).0, "running");
        }
        // An invalid replacement fails without changing the live installed code.
        let next = env.bundle_wasm(2, Some(&bundle.tip), &[("next.txt", b"n")], "(module)");
        use patch_receipt_custody as custody;
        let request = custody::request(&mut env, &next);
        let rejected = custody::send(&env, &request, &next).await;
        assert_eq!(rejected["result"]["state"], "failed");
        assert_eq!(rejected["result"]["error"]["code"], "invalid_argument");
        let original = custody::original(&env, &request, &next);
        let audit = custody::audit(&env, &request, &next, &rejected["result"]);
        let started = env.simple("hub.start").await;
        if NATIVE {
            applied(&started);
            env.restart_handler().await;
        } else {
            assert_eq!(error_code(&started), "unavailable");
        }
        assert_eq!(
            state(&env.simple("hub.status").await),
            (
                if NATIVE { "running" } else { "stopped" }.into(),
                json!(bundle.tip)
            )
        );
        // A failed installed delta never becomes initial-install staging. Its
        // bare revision selector lacks an applied root proof; do not mistake it
        // for the historical accepted-ref conflict path.
        let refused_install = env.install_request(correlation(5000), &next.initial).await;
        assert_eq!(
            error_code(&refused_install),
            "permission_denied",
            "{refused_install}"
        );
        assert_eq!(
            env.simple("hub.status").await["result"]["live_tree"],
            bundle.tip
        );
        assert_eq!(env.simple("hub.status").await["result"]["generation"], 1);
        // Stop is a safety operation: a refused replacement must not prevent it.
        applied(&env.simple("hub.stop").await);
        let shared = env
            .handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap();
        assert_eq!(shared.lock().unwrap().managed_status()["state"], "stopped");
        // This must also work with no in-memory service after reopening the WAL.
        drop(shared);
        env.restart_handler().await;
        applied(&env.simple("hub.stop").await);
        assert_eq!(custody::original(&env, &request, &next), original);
        assert_eq!(
            custody::audit(&env, &request, &next, &rejected["result"]),
            audit
        );
        let wal = env.retire_handler().await;
        let (saved, cuts) = custody::cuts(&wal);
        assert!(
            cuts.is_empty(),
            "invalid executable cannot create a successor"
        );
        assert_eq!(saved["managed"]["live_commit"], bundle.tip);
        assert_eq!(
            saved["managed"]["identity"]["patch"],
            coglet_proto::manage_patch::Patch::decode(&bundle.bytes)
                .unwrap()
                .value()
                .clone()
        );
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_refuses_tampered_retained_bundle_bytes() {
    timed!(async {
        let mut env = Env::new(0x2f, Options::default()).await.unwrap();
        pushed_and_installed(&mut env).await;
        // Authenticate the unmodified original root first. The default build
        // separately refuses native execution; native mode must actually start.
        let control = env.simple("hub.start").await;
        if NATIVE {
            applied(&control);
        } else {
            assert_eq!(error_code(&control), "unavailable");
        }
        applied(&env.simple("hub.stop").await);
        let wal = env.retire_handler().await;
        let mut store = coglet_runtime::DurableStore::open(&wal).unwrap();
        let mut state = store.state().unwrap().clone();
        let signature = state
            .pointer_mut("/managed/identity/patch/signature")
            .expect("actual retained signed root in original WAL");
        assert_ne!(*signature, json!("00".repeat(64)));
        *signature = json!("00".repeat(64));
        // Model a local disk attacker with a fresh checksum, not an accidental
        // torn-write failure or a no-op on the retired Git audit table.
        store.commit(&state, None).unwrap();
        drop(store);
        let before = std::fs::read(&wal).unwrap();
        env.reopen_handler(false).await;
        for _ in 0..2 {
            assert_eq!(env.simple("hub.start").await["type"], "error");
            assert!(
                env.handler
                    .as_ref()
                    .unwrap()
                    .share_service(&env.coglet)
                    .is_none()
            );
        }
        env.retire_handler().await;
        assert_eq!(
            std::fs::read(&wal).unwrap(),
            before,
            "no repair/reinitialization or guest entry"
        );
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_refuses_after_authority_loses_the_installed_artifact() {
    timed!(async {
        let mut env = Env::new(0x30, Options::default()).await.unwrap();
        pushed_and_installed(&mut env).await;
        applied(&env.simple("hub.stop").await);
        let wal = env.retire_handler().await;
        let mut store = coglet_runtime::DurableStore::open(&wal).unwrap();
        let mut state = store.state().unwrap().clone();
        // Root authority now lives in the original WAL, not a duplicate SQL
        // accepted-ref ledger. Loss of that actual signed artifact fails closed.
        assert!(
            state
                .pointer_mut("/managed/identity")
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("patch")
                .is_some()
        );
        store.commit(&state, None).unwrap();
        drop(store);
        let before = std::fs::read(&wal).unwrap();
        env.reopen_handler(false).await;
        assert_eq!(env.simple("hub.start").await["type"], "error");
        assert!(
            env.handler
                .as_ref()
                .unwrap()
                .share_service(&env.coglet)
                .is_none()
        );
        env.retire_handler().await;
        assert_eq!(std::fs::read(&wal).unwrap(), before);
    });
}

/// Take the real service mutex exactly when the request samples the clock for
/// its in-callback gate (after runtime_boundary's two samples, i.e. after the
/// full initial authority check and while the SQL guard is held). The handler
/// then blocks on the service mutex; advance the trusted clock to `expiry` and
/// release. Returns the reply.
async fn expire_while_service_locked(env: &mut Env, request: Value, expiry: u64) -> Value {
    let shared = env
        .handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .expect("installed service");
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = Arc::new(Mutex::new(None));
    let holder_slot = holder.clone();
    let target = env.reads.load(Ordering::SeqCst) + 3;
    *env.trap.lock().unwrap() = Some((
        target,
        Box::new(move || {
            let (locked_tx, locked_rx) = std::sync::mpsc::channel();
            *holder_slot.lock().unwrap() = Some(std::thread::spawn(move || {
                let guard = shared.lock().unwrap();
                locked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                drop(guard);
            }));
            locked_rx.recv().unwrap();
        }),
    ));
    let session = env.session.clone();
    let call = tokio::spawn(async move { session.request(request).await });
    for _ in 0..4000 {
        if holder.lock().unwrap().is_some() && env.reads.load(Ordering::SeqCst) >= target {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        holder.lock().unwrap().is_some() && env.reads.load(Ordering::SeqCst) >= target,
        "request never reached the in-callback gate"
    );
    // Give the authorized request time to reach its service-mutex wait; the
    // outcome does not depend on this (any later acquire is rechecked).
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!call.is_finished(), "request must be blocked on the mutex");
    env.clock.store(expiry, Ordering::SeqCst);
    release_tx.send(()).unwrap();
    holder.lock().unwrap().take().unwrap().join().unwrap();
    let reply = call.await.unwrap().expect("terminal frame");
    env.clock.store(T0, Ordering::SeqCst);
    reply
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delegation_expiring_while_waiting_for_service_mutex_denies_every_method() {
    timed!(async {
        let mut env = Env::new(0x32, Options::default()).await.unwrap();
        let (bundle, _) = pushed_and_installed(&mut env).await;
        for method in ["hub.start", "hub.status", "hub.install", "hub.stop"] {
            // A running coglet makes a wrongly applied stop observable.
            if NATIVE && method == "hub.stop" {
                applied(&env.simple("hub.start").await);
            }
            let shared = env
                .handler
                .as_ref()
                .unwrap()
                .share_service(&env.coglet)
                .unwrap();
            let before = shared.lock().unwrap().managed_status();
            let request = if method == "hub.install" {
                let delegation = env.delegation();
                env.request(
                    method,
                    json!({"initial":bundle.initial,"delegation":delegation}),
                )
            } else {
                env.request(method, json!({}))
            };
            // Exactly the delegation expiry: grants/scopes are still valid, so
            // only the signed delegation window can deny.
            let reply = expire_while_service_locked(&mut env, request, DELEGATION_EXPIRES).await;
            denied(&reply);
            assert_eq!(shared.lock().unwrap().managed_status(), before, "{method}");
        }
        assert_eq!(
            state(&env.simple("hub.status").await),
            (
                if NATIVE { "running" } else { "stopped" }.into(),
                json!(bundle.tip)
            )
        );
        applied(&env.simple("hub.stop").await);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_requires_present_well_formed_clear_kill_switch() {
    timed!(async {
        let mut env = Env::new(0x31, Options::default()).await.unwrap();
        let (bundle, _) = pushed_and_installed(&mut env).await;
        let kill = env.root.join("kill.json");
        for (contents, expected) in [
            (Some("{\"latched\":true}"), "permission_denied"),
            (None, "unavailable"),
            (Some("not json"), "unavailable"),
            (Some("{}"), "unavailable"),
            (Some("{\"latched\":\"false\"}"), "unavailable"),
            (Some("{\"latched\":false,\"extra\":true}"), "unavailable"),
        ] {
            if let Some(contents) = contents {
                std::fs::write(&kill, contents).unwrap();
            } else {
                std::fs::remove_file(&kill).unwrap();
            }
            let reply = env.simple("hub.start").await;
            assert_eq!(error_code(&reply), expected, "{contents:?}: {reply}");
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), json!(bundle.tip))
            );
            applied(&env.simple("hub.stop").await);
        }
        // An absent configuration path also fails closed, independently of file IO.
        env.config.kill_switch = None;
        env.restart_handler().await;
        assert_eq!(error_code(&env.simple("hub.start").await), "unavailable");
        env.config.kill_switch = Some(kill.clone());
        std::fs::write(kill, b"{\"latched\":false}").unwrap();
        env.restart_handler().await;
        let start = env.simple("hub.start").await;
        if NATIVE {
            applied(&start);
        } else {
            assert_eq!(error_code(&start), "unavailable");
        }
        applied(&env.simple("hub.stop").await);
    });
}

/// Explicit local scheduler invocation, NOT an adapter-socket execution claim.
/// The service and code come from the authenticated handler's real installation.
#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn handler_installed_native_guest_commits_a_real_step_and_journal() {
    timed!(async {
        let mut env = Env::new(0x36, Options::default()).await.unwrap();
        let (bundle, _) = pushed_and_installed(&mut env).await;
        applied(&env.simple("hub.start").await);
        let shared = env
            .handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap();
        let journal = {
            let mut service = shared.lock().unwrap();
            let setup = service.managed_setup().clone();
            let code = hex::decode(
                setup["initial_files"]["/code/bin/step.wasm"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(code, wat::parse_str(WASM_WAT).unwrap());
            let cases: Value =
                serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
            let mut inputs = cases
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == "no-effects")
                .unwrap()["steps"][0]["send"]["inputs"]
                .clone();
            inputs["budgets"] = setup["manifest"]["budgets"].clone();
            inputs["grants"] = env.config.grants["operations"].clone();
            let event = inputs["events"][0].clone();
            coglet_runtime::validate("event", &event).unwrap();
            service.enqueue(event).unwrap();
            assert!(service.records().is_empty());
            let mut engine =
                coglet_runtime::NativeEngine::new(code, &inputs["budgets"], 8_388_608, 65_536)
                    .unwrap();
            let result = service
                .run_next(&inputs, &mut engine)
                .unwrap()
                .expect("queued event executes");
            assert_eq!(result["journal"]["status"], "committed", "{result}");
            assert_eq!(result["journal"]["step"], inputs["step"]);
            assert_eq!(result["journal"]["coglet"], env.coglet);
            assert_eq!(
                result["journal"]["engine"]["policy"],
                coglet_engine_wamr::COMPUTE_MODE
            );
            assert!(result["journal"]["usage"]["compute"].as_u64().unwrap() > 0);
            assert_eq!(service.records(), &[result["journal"].clone()]);
            assert_eq!(service.queued(), 0);
            result["journal"].clone()
        };
        applied(&env.simple("hub.stop").await);
        drop(shared);
        env.restart_handler().await;
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
        let recovered = env
            .handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap();
        assert_eq!(
            recovered.lock().unwrap().records(),
            std::slice::from_ref(&journal)
        );
        // Release all handler/service owners before opening the private WAL;
        // the runtime deliberately enforces a single writer even for this read.
        // Session::serve drops its per-stream task set on abort. Those aborts
        // release handler clones asynchronously; wait for actual coordinator
        // retirement rather than racing its single-writer lock.
        let retired = Arc::downgrade(&recovered);
        drop(recovered);
        env.serve.abort();
        let _ = (&mut env.serve).await;
        drop(env.handler.take());
        tokio::time::timeout(Duration::from_secs(5), async {
            while retired.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("all Session request tasks release the coordinator");
        let wal = env
            .config
            .wal_root
            .join(coglet_runtime::digest(env.coglet.as_bytes()))
            .join("state.wal");
        // Weak upgrade fails when the last Arc begins Drop, before its nested
        // store destructor necessarily releases the OS flock. Observe the lock.
        let durable = open_wal_when_unowned(&wal, Duration::from_secs(5))
            .await
            .expect("retired coordinator releases WAL lock");
        assert_eq!(durable.records(), &[journal]);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn first_install_expiry_leaves_no_code_identity_and_new_ref_retries_cleanly() {
    timed!(async {
        for (seed, restart) in [(0x34, false), (0x35, true)] {
            let mut env = Env::new(seed, Options::default()).await.unwrap();
            let first = env.bundle(1, None, &[("marker.txt", b"old")]);
            assert_eq!(env.push(&first).await["result"]["state"], "applied");
            // Fourth sample: immediately before the first managed WAL frame,
            // after construction. The first three authorize and enter callback.
            let clock = env.clock.clone();
            *env.trap.lock().unwrap() = Some((
                env.reads.load(Ordering::SeqCst) + 4,
                Box::new(move || clock.store(DELEGATION_EXPIRES, Ordering::SeqCst)),
            ));
            let rejected = env.install_request(correlation(6000), &first.initial).await;
            denied(&rejected);
            assert!(
                env.trap.lock().unwrap().is_none(),
                "precommit gate executed"
            );
            assert!(
                env.handler
                    .as_ref()
                    .unwrap()
                    .share_service(&env.coglet)
                    .is_none()
            );
            let wal = env
                .config
                .wal_root
                .join(coglet_runtime::digest(env.coglet.as_bytes()))
                .join("state.wal");
            // Current patch/install admission refuses before creating ANY
            // installed private namespace. Opening a nonexistent WAL here would
            // manufacture the very empty artifact this control must forbid.
            assert!(!wal.exists(), "refused install created an unmanaged WAL");
            assert!(
                !wal.parent().unwrap().exists(),
                "refused install created a private namespace"
            );

            env.clock.store(T0, Ordering::SeqCst);
            if restart {
                env.restart_handler().await;
            }
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), Value::Null)
            );
            // An uninstalled target accepts another root, not a successor base.
            let next = env.bundle(2, None, &[("marker.txt", b"new")]);
            assert_eq!(env.push(&next).await["result"]["state"], "applied");
            let receipt = env.install_request(correlation(6001), &next.initial).await;
            applied(&receipt);
            let shared = env
                .handler
                .as_ref()
                .unwrap()
                .share_service(&env.coglet)
                .unwrap();
            assert_eq!(
                shared.lock().unwrap().managed_setup()["initial_files"]["/code/marker.txt"],
                hex::encode(b"new")
            );
            drop(shared);
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), json!(next.tip))
            );
            assert_eq!(
                env.install_request(correlation(6002), &next.initial).await["result"],
                receipt["result"]
            );
        }
    });
}

#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lifecycle_operation_retries_cannot_reverse_later_transitions_after_restart() {
    timed!(async {
        let mut env = Env::new(0x37, Options::default()).await.unwrap();
        pushed_and_installed(&mut env).await;
        let start = env.request("hub.start", json!({}));
        let started = env.call(start.clone()).await;
        applied(&started);
        let stop = env.request("hub.stop", json!({}));
        let stopped = env.call(stop.clone()).await;
        applied(&stopped);
        assert_eq!(env.call(start.clone()).await["result"], started["result"]);
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        env.restart_handler().await;
        let mut timeout_retry = start.clone();
        timeout_retry["timeout_ms"] = json!(299999);
        assert_eq!(env.call(timeout_retry).await["result"], started["result"]);
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        let mut reused = start;
        reused["method"] = json!("hub.stop");
        assert_eq!(error_code(&env.call(reused).await), "conflict");
        applied(&env.simple("hub.start").await);
        env.restart_handler().await;
        assert_eq!(env.call(stop).await["result"], stopped["result"]);
        assert_eq!(state(&env.simple("hub.status").await).0, "running");
        applied(&env.simple("hub.stop").await);
    });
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

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cogletd_subprocess_enrolls_installs_starts_stops_and_replays_after_sigkill() {
    subprocess_lifecycle(false, false).await;
}

#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[path = "support/policy_producers.rs"]
mod policy_producers;
#[cfg(target_os = "linux")]
#[path = "support/restart_adapter.rs"]
mod restart_adapter;
#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[path = "support/restart_admission.rs"]
mod restart_admission;

#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn running_coglet_resumes_execution_after_daemon_restart() {
    subprocess_lifecycle(true, false).await;
}

#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_revalidation_refuses_tampered_artifact() {
    subprocess_lifecycle(true, true).await;
}

#[cfg(target_os = "linux")]
async fn subprocess_lifecycle(resume: bool, tamper: bool) {
    timed!(async {
        use std::os::unix::fs::PermissionsExt;
        use std::time::{SystemTime, UNIX_EPOCH};
        let mut env = Env::new(0x33, Options::default()).await.unwrap();
        // A distinct device ensures the child's first enrollment consumes a real
        // invite; the in-process fixture device never provisions this hub peer.
        let device_key = key(0x33, 4);
        let device = device_key.public();
        let root = env.root.join("child");
        std::fs::create_dir(&root).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let expires = now.max(T0) + 100_000;
        let delegation = Env::delegation_for(
            &env.coglet_key,
            &env.coglet,
            env.hub.id().to_string(),
            device.to_string(),
            DELEGATION_GEN,
            expires,
            &Options::default().delegation_methods,
        );
        let authority_path = root.join("authority.sqlite");
        {
            let authority = Authority::open(&authority_path).unwrap();
            authority.open_window(Duration::from_secs(60)).unwrap();
            let grants: Vec<_> = METHODS
                .iter()
                .map(|method| Grant {
                    method: (*method).into(),
                    target: Some(env.coglet.clone()),
                    expires,
                    generation: GRANT_GEN,
                })
                .collect();
            let invite = authority
                .issue_invite(env.hub.id(), Duration::from_secs(60), grants.clone())
                .unwrap();
            authority.enroll(env.hub.id(), Some(&invite)).unwrap();
            let scope = Scope {
                actor: env.actor.clone(),
                ticket: Some(env.ticket.clone()),
            };
            for grant in &grants {
                authority
                    .provision_scope(env.hub.id(), &scope, grant)
                    .unwrap();
            }
            authority
                .accept_delegation(env.hub.id(), device, &env.coglet, &delegation, || Some(now))
                .unwrap();
        }
        let identity = root.join("identity");
        // Create privately, not write-then-chmod, so no transient public key file.
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&identity)
            .unwrap()
            .write_all(&device_key.to_bytes())
            .unwrap();
        assert_eq!(
            std::fs::metadata(&identity).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let invite = env
            .hub
            .invite(
                device,
                Duration::from_secs(60),
                vec![Grant {
                    method: "hub.health".into(),
                    target: None,
                    expires,
                    generation: 0,
                }],
            )
            .await
            .unwrap();
        let addr = *env.hub.addr().ip_addrs().next().unwrap();
        let config_path = root.join("router.json");
        let mut config = json!({"hub":env.hub.id().to_string(),"device":device.to_string(),
            "identity_path":identity,"authority_path":authority_path,"validator_path":validator_path(),
            "wal_root":root.join("wal"),"quarantine":root.join("quarantine"),
            "catalog":env.config.catalog,"grants":env.config.grants,"targets":{(env.coglet.clone()):{
                "grant_generation":GRANT_GEN,"delegation_generation":DELEGATION_GEN,
                "native_schedule":if NATIVE { json!({"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8_388_608,"stack_bytes":65_536}) } else { Value::Null }}},
            "kill_switch":env.root.join("kill.json"),"hub_addr":addr,"invite":invite});
        let surface = format!("surface:{}", key(0x33, 5).public());
        let socket = env._dir.path().join("adapter/control");
        if resume {
            let binding = root.join("binding.json");
            std::fs::write(
                &binding,
                serde_json::to_vec(&json!({"surface":surface,"permitted_coglets":[env.coglet]}))
                    .unwrap(),
            )
            .unwrap();
            config["adapter"] = json!({"socket":socket,"binding":binding,"uid":unsafe { libc::geteuid() },"coglet":env.coglet});
            config["catalog"] = restart_adapter::catalog();
            config["grants"] = json!({"coglet":env.coglet,"operations":["speech.start"],"resources":["audio.mic","audio.speaker"]});
        }
        std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        let log = root.join("child.log");
        let mut child = ChildGuard::spawn(&config_path, &log);
        env.session = child_session(&env.hub, device, &mut child, &log).await;
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), Value::Null)
        );
        let manifest = serde_json::to_vec(&json!({"version":"1.0","id":env.coglet,"subscriptions":["speech.start"],"required_capabilities":["speech.start"],"exclusive_outputs":["audio.mic","audio.speaker"],"budgets":{"compute":10000,"compute_mode":native_compute_mode(),"memory_pages":2,"wall_time_us":2_000_000,"max_events":16,"host_bytes":65536}})).unwrap();
        let extra = if resume {
            vec![("manifest.json", manifest.as_slice())]
        } else {
            vec![]
        };
        let bundle = env.bundle(1, None, &extra);
        assert_eq!(env.push(&bundle).await["result"]["state"], "applied");
        let receipt = env.install(&bundle.initial, &delegation).await;
        applied(&receipt);
        let start = env.simple("hub.start").await;
        if NATIVE {
            applied(&start);
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("running".into(), json!(bundle.tip))
            );
        } else {
            assert_eq!(error_code(&start), "unavailable");
            assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        }
        let adapter = if resume {
            Some(restart_adapter::events(&socket, &surface, &env.coglet, 1, 1).await)
        } else {
            None
        };
        let before_step = if resume {
            restart_adapter::step_at_least(&mut env, 1).await
        } else {
            0
        };
        if !resume {
            applied(&env.simple("hub.stop").await);
        }
        let stopped = env.simple("hub.status").await["result"].clone();
        assert_eq!(stopped["state"], if resume { "running" } else { "stopped" });
        let wal = root
            .join("wal")
            .join(coglet_runtime::digest(env.coglet.as_bytes()))
            .join("state.wal");
        assert!(wal.is_file(), "child must create its own real WAL");
        let before = std::fs::read(&wal).unwrap();
        child.kill_and_wait();
        drop(adapter);
        if resume {
            // Supervisor owns this exact reaped child and its stale socket.
            std::fs::remove_file(&socket).unwrap();
        }
        if tamper {
            // Corrupt the ACTUAL retained signed artifact in the original WAL,
            // after reaping its owner. A fresh checksum models disk tampering;
            // the retired SQL ref ledger is no longer install authority.
            let mut store = coglet_runtime::DurableStore::open(&wal).unwrap();
            let mut persisted = store.state().unwrap().clone();
            let signature = persisted
                .pointer_mut("/managed/identity/patch/signature")
                .expect("retained root patch signature");
            assert_ne!(*signature, json!("00".repeat(64)));
            *signature = json!("00".repeat(64));
            store.commit(&persisted, None).unwrap();
            let records = store.records().to_vec();
            drop(store);
            let tampered = std::fs::read(&wal).unwrap();
            config["invite"] = Value::Null;
            std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
            let log = root.join("tampered-restart.log");
            let mut refused = ChildGuard::spawn(&config_path, &log);
            let status = tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    if let Some(status) = refused.0.try_wait().unwrap() {
                        break status;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("tampered install must refuse before endpoint exposure");
            let stderr = std::fs::read_to_string(&log).unwrap();
            assert!(!status.success(), "{stderr}");
            assert!(
                // Retained signatures are now authenticated before publishing
                // the recovered service or checking its later policy binding.
                stderr.contains("cogletd router service: invalid installed identity"),
                "{stderr}"
            );
            assert!(
                !socket.exists(),
                "no adapter listener after failed recovery"
            );
            let store = coglet_runtime::DurableStore::open(&wal).unwrap();
            assert_eq!(store.records(), records.as_slice(), "no new guest attempt");
            drop(store);
            assert_eq!(
                std::fs::read(&wal).unwrap(),
                tampered,
                "no repair or reinitialization"
            );
            return;
        }
        // Wait for the old authenticated transport to disappear before observing
        // a replacement session, rather than accidentally reusing the stale one.
        // QUIC cannot send a graceful close after SIGKILL; allow its bounded
        // idle timeout to retire the old connection (not just process exit).
        let deadline = tokio::time::Instant::now() + Duration::from_secs(50);
        while tokio::time::Instant::now() < deadline {
            if env.hub.session(device).await.is_none() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(env.hub.session(device).await.is_none());
        config["invite"] = Value::Null; // recover already committed enrollment
        std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        let mut restarted = ChildGuard::spawn(&config_path, &root.join("restart.log"));
        env.session =
            child_session(&env.hub, device, &mut restarted, &root.join("restart.log")).await;
        if resume {
            let status = env.simple("hub.status").await;
            assert_eq!(
                status["result"]["state"],
                if tamper { "faulted" } else { "running" },
                "{status}"
            );
            if tamper {
                assert_eq!(status["result"]["step"], before_step);
                assert_eq!(env.simple("hub.start").await["type"], "error");
            } else {
                let _adapter = restart_adapter::events(&socket, &surface, &env.coglet, 2, 3).await;
                assert!(
                    restart_adapter::step_at_least(&mut env, before_step + 1).await > before_step
                );
            }
        } else {
            assert_eq!(env.simple("hub.status").await["result"], stopped);
            assert_eq!(
                std::fs::read(&wal).unwrap(),
                before,
                "recovery must not replace/reinitialize WAL"
            );
        }
        // Exact same correlation and a new correlation both recover the original
        // install receipt from the original child's persisted state.
        if !tamper {
            let replay = env.request_with(
                "hub.install",
                receipt["correlation_id"].as_str().unwrap().into(),
                json!({"initial":bundle.initial,"delegation":delegation}),
                &env.actor,
                Some(env.ticket.clone()),
            );
            assert_eq!(env.call(replay).await, receipt);
            let replay = env.install(&bundle.initial, &delegation).await;
            assert_eq!(replay["result"], receipt["result"]);
        }
        applied(&env.simple("hub.stop").await);
        restarted.kill_and_wait();
        if resume {
            let store = coglet_runtime::DurableStore::open(&wal).unwrap();
            let after: Vec<_> = store
                .records()
                .iter()
                .filter(|record| {
                    record["step"]
                        .as_u64()
                        .is_some_and(|step| step > before_step)
                })
                .collect();
            if tamper {
                assert!(after.is_empty(), "refused recovery must not invoke a guest");
            } else {
                assert!(!after.is_empty());
                for record in after {
                    assert_eq!(record["status"], "committed", "{record}");
                    assert_eq!(record["engine"]["policy"], native_compute_mode());
                    assert!(record["usage"]["compute"].as_u64().unwrap() > 0);
                    assert!(
                        record["events"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|event| event["kind"] == "speech.start"
                                && event["seq"].as_u64().is_some_and(|seq| seq >= 3))
                    );
                }
            }
        }
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_preinstall_original_push_completes_before_install() {
    timed!(async {
        let mut env = Env::new(0x51, Options::receipts()).await.unwrap();
        let bundle = env.bundle(1, None, &[]);
        let pushed = env.push(&bundle).await;
        let id = operation_id(&pushed);
        let mut terminal = Value::Null;
        for _ in 0..200 {
            let receipt = receipt_of(&mut env, &id).await;
            let found = result_of(&receipt);
            assert_eq!(found["operation_id"], id);
            if found["state"] == "applied" {
                terminal = found;
                break;
            }
            assert_eq!(found["state"], "queued", "{receipt}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            terminal["state"], "applied",
            "original preinstall push never completed"
        );
        let status = env.simple("hub.status").await;
        assert_eq!(status["result"]["live_tree"], Value::Null);
        assert_eq!(status["result"]["step"], 0);
        assert_eq!(terminal["step"], 0);
        assert!(terminal.get("generation").is_none());
        assert_eq!(result_of(&receipt_of(&mut env, &id).await), terminal);
        let delegation = env.delegation();
        applied(&env.install(&bundle.initial, &delegation).await);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_original_push_retry_retains_single_boundary() {
    timed!(async {
        let mut env = Env::new(0x52, Options::receipts()).await.unwrap();
        let bundle = env.bundle(1, None, &[]);
        let request = env.request(
            "manage.patch",
            json!({
                "size":bundle.bytes.len(),
                "sha256":hex::encode(Sha256::digest(&bundle.bytes))
            }),
        );
        let first = env
            .session
            .patch(request.clone(), &mut bundle.bytes.as_slice())
            .await
            .unwrap();
        let id = operation_id(&first);
        let terminal = result_of(&receipt_of(&mut env, &id).await);
        assert_eq!(terminal["state"], "applied");
        let before_original = patch_receipt_custody::original(&env, &request, &bundle);
        let before_audit = patch_receipt_custody::audit(&env, &request, &bundle, &terminal);
        for restart in [false, true] {
            if restart {
                env.restart_handler().await;
            }
            let retry = env
                .session
                .patch(request.clone(), &mut bundle.bytes.as_slice())
                .await
                .unwrap();
            assert_eq!(result_of(&retry), terminal);
            assert_eq!(
                patch_receipt_custody::original(&env, &request, &bundle),
                before_original
            );
            assert_eq!(
                patch_receipt_custody::audit(&env, &request, &bundle, &terminal),
                before_audit
            );
            let db = patch_receipt_custody::db(&env);
            for (table, expected) in [
                ("proto_patch_audit", 1),
                ("proto_patch_operations", 1),
                // Preinstall generation is retained by staging; the separate
                // watermark row is created only by installed-code completion.
                ("proto_patch_watermarks", 0),
                ("proto_patch_staging", 1),
            ] {
                let count: i64 = db
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                    .unwrap();
                assert_eq!(count, expected, "{table}");
            }
            let (generation, revision, operation_id): (String, String, String) = db
                .query_row(
                    "SELECT generation,revision,operation_id FROM proto_patch_staging",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(
                (generation, revision, operation_id),
                ("1".into(), bundle.tip.clone(), id.clone())
            );
            patch_receipt_custody::assert_no_private_state(&env);
            assert_eq!(
                env.simple("hub.status").await["result"]["live_tree"],
                Value::Null
            );
        }
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_constructor_refuses_missing_recovery_runtime() {
    timed!(async {
        let env = Env::new(0x53, Options::receipts()).await.unwrap();
        let config = env.config.clone();
        let authority = Authority::open(env.root.join("authority.sqlite")).unwrap();
        let error = std::thread::spawn(move || {
            DeviceHandler::new(config, authority, validator_path(), Arc::new(|| Some(T0)))
                .err()
                .expect("startup must not silently skip durable recovery")
        })
        .join()
        .unwrap();
        assert_eq!(error, "device recovery requires an active Tokio runtime");
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_pending_recovery_selects_current_original_intent() {
    timed!(async {
        use patch_receipt_custody as custody;
        let mut env = Env::new(0x54, Options::receipts()).await.unwrap();
        let (installed, _) = pushed_and_installed(&mut env).await;
        // Actual WAL effects complete, but SQL terminal publication fails. Two
        // original intents must reconcile their OWN WAL outcomes on reopen.
        custody::hold_completion(&env);
        let second = env.bundle(2, Some(&installed.tip), &[("v", b"2")]);
        let third = env.bundle(3, Some(&second.tip), &[("v", b"3")]);
        let mut originals = Vec::new();
        for patch in [&second, &third] {
            let request = custody::request(&mut env, patch);
            let reply = custody::send(&env, &request, patch).await;
            assert_eq!(error_code(&reply), "unavailable", "{reply}");
            let id = request["correlation_id"].as_str().unwrap();
            assert_eq!(custody::sql_receipt(&env, id)["state"], "queued");
            // Receipt reads correctly prefer the already durable WAL outcome
            // even while its SQL mirror is still queued.
            assert_eq!(
                result_of(&receipt_of(&mut env, id).await)["state"],
                "applied"
            );
            originals.push((request.clone(), custody::original(&env, &request, patch)));
        }
        let wal = env.retire_handler().await;
        let (before, before_cuts) = custody::cuts(&wal);
        assert_eq!(before_cuts.len(), 2);
        let receipts: Vec<_> = originals
            .iter()
            .zip([&second, &third])
            .map(|((r, original), patch)| {
                let id = r["correlation_id"].as_str().unwrap();
                let matching: Vec<_> = before_cuts
                    .iter()
                    .filter(|cut| cut["operation_id"] == id)
                    .collect();
                assert_eq!(
                    matching.len(),
                    1,
                    "one actual original code cut per operation"
                );
                let cut = matching[0];
                assert_eq!(
                    cut["patch"],
                    *coglet_proto::manage_patch::Patch::decode(&patch.bytes)
                        .unwrap()
                        .value()
                );
                assert_eq!(cut["intent"], original["digest"]);
                assert_eq!(cut["router"], env.hub.id().to_string());
                assert_eq!(cut["target"], env.coglet);
                assert_eq!(
                    cut["scope"],
                    json!({"actor":env.actor,"ticket":env.ticket,"method":"manage.patch"})
                );
                let receipt = before["managed"]["operations"][id]["receipt"].clone();
                assert_eq!(receipt["state"], "applied");
                assert_eq!(receipt["operation_id"], id);
                receipt
            })
            .collect();
        custody::release_completion(&env);
        env.reopen_handler(true).await;
        tokio::time::timeout(Duration::from_secs(15), async {
            while originals.iter().any(|(r, _)| {
                custody::sql_receipt(&env, r["correlation_id"].as_str().unwrap())["state"]
                    == "queued"
            }) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("original SQL mirrors must recover");
        for (((request, original), patch), terminal) in
            originals.iter().zip([&second, &third]).zip(&receipts)
        {
            let id = request["correlation_id"].as_str().unwrap();
            assert_eq!(wait_applied(&mut env, id).await, *terminal);
            assert_eq!(custody::original(&env, request, patch), *original);
            custody::audit(&env, request, patch, terminal);
        }
        let store = coglet_proto::authority::patches::PatchStore::new(
            Authority::open(env.root.join("authority.sqlite")).unwrap(),
        )
        .unwrap();
        assert!(
            store
                .pending(env.hub.id(), &env.coglet, 0)
                .unwrap()
                .is_empty()
        );
        let status = env.simple("hub.status").await;
        assert_eq!(status["result"]["live_tree"], third.tip);
        assert_eq!(status["result"]["generation"], 3);
        let wal = env.retire_handler().await;
        let (after, after_cuts) = custody::cuts(&wal);
        assert_eq!(
            after_cuts, before_cuts,
            "SQL recovery must not add another code cut"
        );
        for (request, _) in &originals {
            let id = request["correlation_id"].as_str().unwrap();
            assert_eq!(
                after["managed"]["operations"][id],
                before["managed"]["operations"][id]
            );
        }
    });
}

// ---- hub.receipt: original-scope operation receipts -------------------------

/// Actual process death with only a durable queued push present. This proves
/// queued recovery, not ref activation: install has a separate terminal receipt.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_cogletd_sigkill_recovers_original_scope_and_no_duplicate_install() {
    original_push_daemon_crash(false).await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn installed_push_crash_reconciles_exactly_once() {
    original_push_daemon_crash(true).await;
}

#[cfg(target_os = "linux")]
async fn original_push_daemon_crash(installed_target: bool) {
    timed!(async {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        use std::time::{SystemTime, UNIX_EPOCH};
        let seed = if installed_target { 0x5a } else { 0x4a };
        let options = Options::receipts();
        let mut env = Env::new(seed, options.clone()).await.unwrap();
        let device_key = key(seed, 4);
        let device = device_key.public();
        // Retain real failed daemon fixtures, not only the parent assertion.
        // Declared before ChildGuard so children are reaped before preservation.
        struct DaemonEvidence(Option<tempfile::TempDir>, bool);
        impl Drop for DaemonEvidence {
            fn drop(&mut self) {
                // timed! drops the future before its timeout assertion panics.
                // Explicit completion retains diagnostics on that path too.
                if !self.1 {
                    let path = self.0.take().unwrap().keep();
                    eprintln!(
                        "failed manage-patch daemon fixture retained: {}",
                        path.display()
                    );
                    for name in ["child.log", "restart.log"] {
                        if let Ok(log) = std::fs::read_to_string(path.join(name)) {
                            eprintln!("{name}:\n{log}");
                        }
                    }
                }
            }
        }
        let mut evidence = DaemonEvidence(Some(tempfile::tempdir().unwrap()), false);
        let root = evidence.0.as_ref().unwrap().path().to_path_buf();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let expires = now.max(T0) + 100_000;
        let delegation = Env::delegation_for(
            &env.coglet_key,
            &env.coglet,
            env.hub.id().to_string(),
            device.to_string(),
            DELEGATION_GEN,
            expires,
            &options.delegation_methods,
        );
        let authority_path = root.join("authority.sqlite");
        {
            let authority = Authority::open(&authority_path).unwrap();
            authority.open_window(Duration::from_secs(60)).unwrap();
            let grants: Vec<_> = METHODS
                .iter()
                .map(|method| Grant {
                    method: (*method).into(),
                    target: Some(env.coglet.clone()),
                    expires,
                    generation: GRANT_GEN,
                })
                .collect();
            let invite = authority
                .issue_invite(env.hub.id(), Duration::from_secs(60), grants.clone())
                .unwrap();
            authority.enroll(env.hub.id(), Some(&invite)).unwrap();
            // Both tickets are authorized, but only the original may read a
            // receipt. This is not a missing-grant negative control.
            for ticket in [&env.ticket, &OTHER_TICKET.to_owned()] {
                let scope = Scope {
                    actor: env.actor.clone(),
                    ticket: Some(ticket.clone()),
                };
                for grant in &grants {
                    authority
                        .provision_scope(env.hub.id(), &scope, grant)
                        .unwrap();
                }
            }
            authority
                .accept_delegation(env.hub.id(), device, &env.coglet, &delegation, || Some(now))
                .unwrap();
        }
        let identity = root.join("identity");
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&identity)
            .unwrap()
            .write_all(&device_key.to_bytes())
            .unwrap();
        let invite = env
            .hub
            .invite(
                device,
                Duration::from_secs(60),
                vec![Grant {
                    method: "hub.health".into(),
                    target: None,
                    expires,
                    generation: 0,
                }],
            )
            .await
            .unwrap();
        let addr = *env.hub.addr().ip_addrs().next().unwrap();
        let config_path = root.join("router.json");
        let mut config = json!({"hub":env.hub.id().to_string(),"device":device.to_string(),
            "identity_path":identity,"authority_path":authority_path,"validator_path":validator_path(),
            "wal_root":root.join("wal"),"quarantine":root.join("quarantine"),
            "catalog":env.config.catalog,"grants":env.config.grants,"targets":{(env.coglet.clone()):{
                "grant_generation":GRANT_GEN,"delegation_generation":DELEGATION_GEN,
                "native_schedule":if NATIVE { json!({"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8_388_608,"stack_bytes":65_536}) } else { Value::Null }}},
            "kill_switch":env.root.join("kill.json"),"hub_addr":addr,"invite":invite});
        std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        let log = root.join("child.log");
        let mut child = ChildGuard::spawn(&config_path, &log);
        env.session = child_session(&env.hub, device, &mut child, &log).await;
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        let initial = installed_target.then(|| env.bundle(1, None, &[]));
        let bundle = if let Some(initial) = &initial {
            env.push(initial).await;
            applied(&env.install(&initial.initial, &delegation).await);
            env.bundle(2, Some(&initial.tip), &[("revision", b"two")])
        } else {
            env.bundle(1, None, &[])
        };
        let push_request = env.request(
            "manage.patch",
            json!({"size":bundle.bytes.len(),"sha256":hex::encode(Sha256::digest(&bundle.bytes))}),
        );
        let db = rusqlite::Connection::open(&authority_path).unwrap();
        if installed_target {
            // Test-local SQLite read failure BEFORE reconcile_installed invokes
            // the runtime callback. Keep every real watermark row intact under
            // another name; no signed request or receipt is rewritten. Unlike
            // an audit/terminal-UPDATE fault, this cannot leave an applied WAL
            // effect hidden behind a queued SQL mirror.
            db.execute_batch(
                "BEGIN IMMEDIATE;
                 ALTER TABLE proto_patch_watermarks RENAME TO test_saved_patch_watermarks;
                 CREATE VIEW proto_patch_watermarks AS
                   SELECT hub,target,abs(-9223372036854775808) AS generation
                   FROM test_saved_patch_watermarks
                   UNION ALL
                   SELECT hub,target,abs(-9223372036854775808) AS generation
                   FROM proto_patch_staging;
                 COMMIT;",
            )
            .unwrap();
            let fault = db
                .query_row(
                    "SELECT generation FROM proto_patch_watermarks WHERE hub=?1 AND target=?2",
                    rusqlite::params![env.hub.id().to_string(), env.coglet],
                    |r| r.get::<_, String>(0),
                )
                .unwrap_err();
            assert!(fault.to_string().contains("integer overflow"), "{fault}");
        } else {
            db.execute_batch("CREATE TRIGGER test_hold_patch_audit BEFORE INSERT ON proto_patch_audit BEGIN SELECT RAISE(ABORT,'test daemon completion interruption'); END;").unwrap();
        }
        let push_id = push_request["correlation_id"].as_str().unwrap().to_owned();
        let session = env.session.clone();
        let bytes = bundle.bytes.clone();
        let streamed_request = push_request.clone();
        let mut push =
            tokio::spawn(
                async move { session.patch(streamed_request, &mut bytes.as_slice()).await },
            );
        let reply = (&mut push).await.unwrap().unwrap();
        assert_eq!(error_code(&reply), "unavailable", "{reply}");
        if !installed_target {
            assert_eq!(
                db.query_row("SELECT count(*) FROM proto_patch_staging", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
            assert_eq!(
                db.query_row("SELECT count(*) FROM proto_patch_audit", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
            assert!(
                !root
                    .join("wal")
                    .join(coglet_runtime::digest(env.coglet.as_bytes()))
                    .exists()
            );
        }
        let original = patch_receipt_custody::original_at(
            &env,
            &push_request,
            &bundle,
            &authority_path,
            &device.to_string(),
        );
        let queued = result_of(&receipt_of(&mut env, &push_id).await);
        assert_eq!(queued["state"], "queued");
        assert_eq!(queued["step"], Value::Null);
        if let Some(initial) = &initial {
            let status = env.simple("hub.status").await;
            assert_eq!(status["result"]["live_tree"], initial.tip);
            assert_eq!(status["result"]["generation"], 1);
        }
        child.kill_and_wait();
        if let Some(initial) = &initial {
            let wal = root
                .join("wal")
                .join(coglet_runtime::digest(env.coglet.as_bytes()))
                .join("state.wal");
            let store = coglet_runtime::DurableStore::open(&wal).unwrap();
            let saved = store.state().unwrap();
            assert_eq!(saved["managed"]["code_pending"], true);
            assert!(saved["managed"]["operations"].get(&push_id).is_none());
            assert!(
                saved["completed_segments"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|s| s["code_revision"].is_null())
            );
            assert_eq!(saved["managed"]["live_commit"], initial.tip);
            assert_eq!(saved["managed"]["identity"]["patch"]["generation"], 1);
            assert_eq!(
                db.query_row(
                    "SELECT count(*) FROM proto_patch_audit WHERE operation_id=?1",
                    [&push_id],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap(),
                0
            );
        }
        assert_eq!(
            patch_receipt_custody::original_at(
                &env,
                &push_request,
                &bundle,
                &authority_path,
                &device.to_string()
            ),
            original
        );
        for _ in 0..2000 {
            if env.hub.session(device).await.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(env.hub.session(device).await.is_none());
        config["invite"] = Value::Null;
        std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        if installed_target {
            // C2: a view replacing required durable custody must now prevent
            // startup, not be silently recreated or treated as generation zero.
            let refused_log = root.join("restart-custody-refused.log");
            let mut refused = ChildGuard::spawn(&config_path, &refused_log);
            let status = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    if let Some(status) = refused.0.try_wait().unwrap() {
                        break status;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(status.code(), Some(1));
            assert!(
                std::fs::read_to_string(&refused_log)
                    .unwrap()
                    .contains("authority storage unavailable")
            );
            let receipt: String = db
                .query_row(
                    "SELECT receipt FROM proto_patch_operations WHERE operation_id=?1",
                    [&push_id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(serde_json::from_str::<Value>(&receipt).unwrap(), queued);
            // Restore the EXACT original table/rows, not a zero watermark or
            // new operation. Fresh authenticated startup autonomously completes
            // this same admitted ID with no retransmission or second install.
            db.execute_batch(
                "BEGIN IMMEDIATE;
                 DROP VIEW proto_patch_watermarks;
                 ALTER TABLE test_saved_patch_watermarks RENAME TO proto_patch_watermarks;
                 COMMIT;",
            )
            .unwrap();
        }
        let restart_log = root.join("restart.log");
        let mut restarted = ChildGuard::spawn(&config_path, &restart_log);
        env.session = child_session(&env.hub, device, &mut restarted, &restart_log).await;
        if !installed_target {
            assert_eq!(result_of(&receipt_of(&mut env, &push_id).await), queued);
            denied(&env.install(&bundle.initial, &delegation).await);
        }
        if !installed_target {
            assert_eq!(
                patch_receipt_custody::original_at(
                    &env,
                    &push_request,
                    &bundle,
                    &authority_path,
                    &device.to_string()
                ),
                original
            );
            assert!(
                !root
                    .join("wal")
                    .join(coglet_runtime::digest(env.coglet.as_bytes()))
                    .exists()
            );
            db.execute_batch("DROP TRIGGER test_hold_patch_audit")
                .unwrap();
        }
        let wal = root
            .join("wal")
            .join(coglet_runtime::digest(env.coglet.as_bytes()))
            .join("state.wal");
        // One shared 15s deadline covers receipt readiness and WAL quiescence.
        let (terminal, quiescent_snapshot) = tokio::time::timeout(Duration::from_secs(15), async {
            let terminal = loop {
                let receipt = result_of(&receipt_of(&mut env, &push_id).await);
                if receipt["state"] == "applied" {
                    break receipt;
                }
                assert_eq!(receipt["state"], "queued");
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            let snapshot = if installed_target {
                // The terminal receipt can precede the final code_pending
                // true->false WAL frame; retain the exact predicate-checked bytes.
                Some(wait_wal_code_fence_released(&wal).await)
            } else {
                None
            };
            (terminal, snapshot)
        })
        .await
        .unwrap();
        assert_eq!(terminal["operation_id"], push_id);
        assert_eq!(terminal["step"], 0);
        assert_eq!(
            env.simple("hub.status").await["result"]["live_tree"],
            if installed_target {
                json!(bundle.tip)
            } else {
                Value::Null
            }
        );
        if installed_target {
            assert_eq!(env.simple("hub.status").await["result"]["generation"], 2);
        }
        let db = rusqlite::Connection::open(&authority_path).unwrap();
        assert_eq!(
            patch_receipt_custody::original_at(
                &env,
                &push_request,
                &bundle,
                &authority_path,
                &device.to_string()
            ),
            original
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM proto_patch_audit WHERE operation_id=?1",
                [&push_id],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        let (audit_intent, audit_outcome): (String, String) = db
            .query_row(
                "SELECT digest,outcome FROM proto_patch_audit WHERE operation_id=?1",
                [&push_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(audit_intent, original["digest"]);
        assert_eq!(
            serde_json::from_str::<Value>(&audit_outcome).unwrap(),
            terminal
        );
        if !installed_target {
            let staged: (String, String, String) = db
                .query_row(
                    "SELECT operation_id,revision,generation FROM proto_patch_staging",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(staged, (push_id.clone(), bundle.tip.clone(), "1".into()));
            assert!(
                !root
                    .join("wal")
                    .join(coglet_runtime::digest(env.coglet.as_bytes()))
                    .exists()
            );
        }
        let actor = env.actor.clone();
        let denied = receipt_as(&mut env, &push_id, &actor, Some(OTHER_TICKET)).await;
        let unknown = receipt_as(&mut env, &correlation(424_250), &actor, Some(OTHER_TICKET)).await;
        assert_eq!(error_code(&denied), "not_found", "{denied}");
        assert_eq!(error_of(&denied), error_of(&unknown));
        if installed_target {
            let wal = root
                .join("wal")
                .join(coglet_runtime::digest(env.coglet.as_bytes()))
                .join("state.wal");
            // Preserve main's independently validated complete WAL baseline and
            // the foundation's earlier quiescent-capture witness.
            let before = wal_snapshot::wait_unfenced_wal(&wal, Duration::from_secs(15))
                .await
                .expect("installed recovery fence clear before retry baseline");
            assert_eq!(
                before,
                quiescent_snapshot.expect("installed retry requires exact ready bytes")
            );
            assert_eq!(wal_code_fence_released(&before), Ok(true));
            let retry = env.request_with(
                "manage.patch",
                push_id.clone(),
                json!({
                "size":bundle.bytes.len(),"sha256":hex::encode(Sha256::digest(&bundle.bytes))}),
                &env.actor,
                Some(env.ticket.clone()),
            );
            let retried = env
                .session
                .patch(retry, &mut bundle.bytes.as_slice())
                .await
                .unwrap();
            assert_eq!(result_of(&retried), terminal);
            assert_eq!(
                std::fs::read(&wal).unwrap(),
                before,
                "confirmed update must not append another WAL effect"
            );
            restarted.kill_and_wait();
            let saved = coglet_runtime::DurableStore::open(&wal).unwrap();
            let state = saved.state().unwrap();
            let cuts: Vec<_> = state["completed_segments"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|s| !s["code_revision"].is_null())
                .map(|s| &s["code_revision"])
                .collect();
            assert_eq!(cuts.len(), 1);
            let cut = cuts[0];
            assert_eq!(cut["operation_id"], push_id);
            assert_eq!(cut["intent"], original["digest"]);
            assert_eq!(
                cut["patch"],
                coglet_proto::manage_patch::Patch::decode(&bundle.bytes)
                    .unwrap()
                    .value()
                    .clone()
            );
            assert!(cut["signed_ref"].is_null());
            assert_eq!(cut["router"], env.hub.id().to_string());
            assert_eq!(cut["target"], env.coglet);
            assert_eq!(
                cut["scope"],
                json!({"actor":env.actor,"ticket":env.ticket,"method":"manage.patch"})
            );
            assert_eq!(state["managed"]["code_pending"], false);
            assert_eq!(
                state["managed"]["operations"][&push_id]["receipt"],
                terminal
            );
            evidence.1 = true;
            return;
        }
        let installed = env.install(&bundle.initial, &delegation).await;
        applied(&installed);
        let status = env.simple("hub.status").await;
        assert_eq!(status["result"]["live_tree"], bundle.tip);
        assert_eq!(status["result"]["generation"], 1);
        let id = operation_id(&installed);
        assert_eq!(
            result_of(&receipt_of(&mut env, &id).await),
            installed["result"]
        );
        let wal = root
            .join("wal")
            .join(coglet_runtime::digest(env.coglet.as_bytes()))
            .join("state.wal");
        let before = std::fs::read(&wal).unwrap();
        let retry = env.request_with(
            "hub.install",
            id,
            json!({"initial":bundle.initial,"delegation":delegation}),
            &env.actor,
            Some(env.ticket.clone()),
        );
        assert_eq!(env.call(retry).await["result"], installed["result"]);
        assert_eq!(
            std::fs::read(&wal).unwrap(),
            before,
            "retry must not append another effect"
        );
        // Install and retry cannot change the original terminal push.
        assert_eq!(result_of(&receipt_of(&mut env, &push_id).await), terminal);
        restarted.kill_and_wait();
        evidence.1 = true;
    });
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

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn patch_recovery_retirement_waits_for_detached_clock_owner() {
    timed!(async {
        let mut env = Env::new(0x73, Options::receipts()).await.unwrap();
        let old_reads = Arc::downgrade(&env.reads);
        // Model the exact ownership retained by resume_manage_patches after
        // upgrading its Weak<Inner> and moving it into a blocking worker.
        let old_handler = env.handler.as_ref().unwrap().clone();
        let (release, held) = std::sync::mpsc::channel();
        let worker = tokio::task::spawn_blocking(move || {
            held.recv().unwrap();
            drop(old_handler);
        });
        let mut retirement = Box::pin(patch_receipt_custody::retire_before_patch_recovery(
            &mut env,
        ));
        tokio::time::timeout(
            Duration::from_secs(5),
            std::future::poll_fn(|cx| {
                let result = std::future::Future::poll(retirement.as_mut(), cx);
                assert!(result.is_pending(), "detached owner was not retired");
                // The fixture reference is gone; only the old clock closure owns
                // this counter. Retirement must still be pending at that boundary.
                if old_reads.strong_count() == 1 {
                    std::task::Poll::Ready(())
                } else {
                    std::task::Poll::Pending
                }
            }),
        )
        .await
        .unwrap();
        release.send(()).unwrap();
        worker.await.unwrap();
        retirement.await;
        assert_eq!(old_reads.strong_count(), 0);
        assert_eq!(env.reads.load(Ordering::SeqCst), 0);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_preinstall_rechecks_authority_after_queued_admission() {
    timed!(async {
        // Expired signed delegation, revoked delegation, and a new signed
        // delegation that disagrees with the device's pinned generation.
        for mode in 0..3u8 {
            let mut env = Env::new(0x70 + mode, Options::receipts()).await.unwrap();
            use patch_receipt_custody as custody;
            custody::hold_completion(&env);
            let bundle = env.bundle(1, None, &[]);
            let request = custody::request(&mut env, &bundle);
            let id = request["correlation_id"].as_str().unwrap().to_owned();
            let reply = custody::send(&env, &request, &bundle).await;
            assert_eq!(error_code(&reply), "unavailable", "{reply}");
            assert_eq!(
                result_of(&receipt_of(&mut env, &id).await)["state"],
                "queued"
            );
            let original = custody::original(&env, &request, &bundle);
            // A real failed completion transaction rolls back ALL publication.
            // Retire that owner before changing authority, then exercise the
            // production startup drain against the original admitted request.
            custody::retire_before_patch_recovery(&mut env).await;
            let authority = Authority::open(env.root.join("authority.sqlite")).unwrap();
            let renewed = Env::delegation_for(
                &env.coglet_key,
                &env.coglet,
                env.hub.id().to_string(),
                env.endpoint.id().to_string(),
                DELEGATION_GEN + 1,
                T0 + 100_000,
                &Options::receipts().delegation_methods,
            );
            match mode {
                0 => env.clock.store(DELEGATION_EXPIRES, Ordering::SeqCst),
                1 => authority
                    .revoke_delegation(env.hub.id(), &env.coglet)
                    .unwrap(),
                _ => authority
                    .replace_delegation(
                        env.hub.id(),
                        env.endpoint.id(),
                        &env.coglet,
                        &renewed,
                        || Some(T0),
                    )
                    .unwrap(),
            }
            // The old recovery owner is gone and authority is now invalid.
            // Only the new handler can consume the queued original.
            custody::release_completion(&env);
            custody::reopen_after_patch_attempt(&mut env).await;
            let terminal = custody::wait_terminal_sql(&env, &id).await;
            assert_eq!(terminal["state"], "failed", "mode {mode}");
            assert_eq!(terminal["error"]["code"], "permission_denied");
            let audit = custody::audit(&env, &request, &bundle, &terminal);
            let db = custody::db(&env);
            for table in ["proto_patch_staging", "proto_patch_watermarks"] {
                assert_eq!(
                    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                        .get::<_, i64>(0))
                        .unwrap(),
                    0,
                    "mode {mode}: {table}"
                );
            }
            assert_eq!(custody::sql_receipt(&env, &id), terminal);
            assert_eq!(custody::original(&env, &request, &bundle), original);
            custody::assert_no_private_state(&env);
            // Receipt and install authorization are independently denied: a
            // queued original is not permission to disclose or activate it.
            denied(&receipt_of(&mut env, &id).await);
            let proof = env.delegation();
            denied(&env.install(&bundle.initial, &proof).await);
            {
                if mode != 2 {
                    authority
                        .replace_delegation(
                            env.hub.id(),
                            env.endpoint.id(),
                            &env.coglet,
                            &renewed,
                            || Some(env.clock.load(Ordering::SeqCst)),
                        )
                        .unwrap();
                }
                env.config
                    .targets
                    .get_mut(&env.coglet)
                    .unwrap()
                    .delegation_generation = DELEGATION_GEN + 1;
            }
            env.retire_handler().await;
            env.reopen_handler(true).await;
            // New pins may authorize NEW work, never resurrect the terminal
            // original or rewrite its frozen generation.
            assert_eq!(custody::sql_receipt(&env, &id), terminal);
            assert_eq!(custody::audit(&env, &request, &bundle, &terminal), audit);
            assert_eq!(custody::original(&env, &request, &bundle), original);
            let fresh = env.bundle(2, None, &[("renewed", b"new authority")]);
            let fresh_request = custody::request(&mut env, &fresh);
            let fresh_reply = custody::send(&env, &fresh_request, &fresh).await;
            applied(&fresh_reply);
            assert_ne!(operation_id(&fresh_reply), id);
            assert_eq!(custody::sql_receipt(&env, &id), terminal);
            assert_eq!(custody::audit(&env, &request, &bundle, &terminal), audit);
            assert_eq!(custody::original(&env, &request, &bundle), original);
            assert_eq!(
                db.query_row(
                    "SELECT count(*) FROM proto_patch_audit WHERE operation_id=?1",
                    [&id],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
                1
            );
            assert_eq!(
                db.query_row("SELECT operation_id FROM proto_patch_staging", [], |r| {
                    r.get::<_, String>(0)
                })
                .unwrap(),
                operation_id(&fresh_reply)
            );
            custody::assert_no_private_state(&env);
            assert_eq!(
                env.simple("hub.status").await["result"]["live_tree"],
                Value::Null
            );
        }
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_preinstall_superseded_original_never_borrows_new_boundary() {
    timed!(async {
        use patch_receipt_custody as custody;
        let mut env = Env::new(0x73, Options::receipts()).await.unwrap();
        let old = env.bundle(1, None, &[]);
        let old_request = custody::request(&mut env, &old);
        let old_id = old_request["correlation_id"].as_str().unwrap().to_owned();
        custody::hold_original_completion(&env, &old_id);
        let failed_reply = custody::send(&env, &old_request, &old).await;
        assert_eq!(error_code(&failed_reply), "unavailable");
        assert_eq!(custody::sql_receipt(&env, &old_id)["state"], "queued");
        let original_old = custody::original(&env, &old_request, &old);
        custody::assert_no_private_state(&env);
        // A preinstall successor is a higher-generation ROOT, not a delta
        // against an uninstalled staging tree. Only install consumes staging.
        let latest = env.bundle(2, None, &[("revision", b"two")]);
        let new_request = custody::request(&mut env, &latest);
        let reply = custody::send(&env, &new_request, &latest).await;
        applied(&reply);
        let new_id = operation_id(&reply);
        let terminal = result_of(&receipt_of(&mut env, &new_id).await);
        let original_new = custody::original(&env, &new_request, &latest);
        let audit_new = custody::audit(&env, &new_request, &latest, &terminal);
        assert_eq!(custody::sql_receipt(&env, &old_id)["state"], "queued");
        env.retire_handler().await;
        custody::release_completion(&env);
        env.reopen_handler(true).await;
        let refused = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let receipt = custody::sql_receipt(&env, &old_id);
                if receipt["state"] != "queued" {
                    break receipt;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(refused["state"], "failed");
        assert_eq!(refused["operation_id"], old_id);
        assert_eq!(refused["error"]["code"], "conflict");
        assert_eq!(result_of(&receipt_of(&mut env, &old_id).await), refused);
        let audit_old = custody::audit(&env, &old_request, &old, &refused);
        for _ in 0..2 {
            assert_eq!(result_of(&receipt_of(&mut env, &new_id).await), terminal);
            assert_eq!(result_of(&receipt_of(&mut env, &old_id).await), refused);
            assert_eq!(custody::original(&env, &old_request, &old), original_old);
            assert_eq!(custody::original(&env, &new_request, &latest), original_new);
            assert_eq!(
                custody::audit(&env, &old_request, &old, &refused),
                audit_old
            );
            assert_eq!(
                custody::audit(&env, &new_request, &latest, &terminal),
                audit_new
            );
            let db = custody::db(&env);
            let staged: (String, String, String) = db
                .query_row(
                    "SELECT operation_id,generation,revision FROM proto_patch_staging",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(staged, (new_id.clone(), "2".into(), latest.tip.clone()));
            assert_eq!(
                db.query_row("SELECT count(*) FROM proto_patch_audit", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                2
            );
            custody::assert_no_private_state(&env);
            env.restart_handler().await;
        }
        let proof = env.delegation();
        let rejected = env.install(&old.initial, &proof).await;
        denied(&rejected);
        applied(&env.install(&latest.initial, &proof).await);
        let status = env.simple("hub.status").await;
        assert_eq!(status["result"]["live_tree"], latest.tip);
        assert_eq!(status["result"]["generation"], 2);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_git_and_lifecycle_ids_conflict_across_ledgers_and_restart() {
    timed!(async {
        let mut env = Env::new(0x74, Options::receipts()).await.unwrap();
        let initial = env.bundle(1, None, &[]);
        let push = env.push(&initial).await;
        let push_id = operation_id(&push);
        let original = wait_applied(&mut env, &push_id).await;
        let collision = env.install_request(push_id.clone(), &initial.initial).await;
        assert_eq!(error_code(&collision), "conflict", "{collision}");
        assert_eq!(result_of(&receipt_of(&mut env, &push_id).await), original);
        let proof = env.delegation();
        let install = env.install(&initial.initial, &proof).await;
        applied(&install);
        let stopped = env.simple("hub.stop").await;
        applied(&stopped);
        let next = env.bundle(2, Some(&initial.tip), &[("revision", b"next")]);
        for reopen in [false, true] {
            if reopen {
                env.restart_handler().await;
            }
            for receipt in [&install, &stopped] {
                let id = operation_id(receipt);
                let wal = env
                    .config
                    .wal_root
                    .join(coglet_runtime::digest(env.coglet.as_bytes()))
                    .join("state.wal");
                let before = std::fs::read(&wal).unwrap();
                let request = env.request_with("manage.patch", id.clone(),
                    json!({"size":next.bytes.len(),"sha256":hex::encode(Sha256::digest(&next.bytes))}),
                    &env.actor, Some(env.ticket.clone()));
                let result = env
                    .session
                    .patch(request, &mut next.bytes.as_slice())
                    .await
                    .unwrap();
                assert_eq!(error_code(&result), "conflict", "{result}");
                assert_eq!(
                    result_of(&receipt_of(&mut env, &id).await),
                    receipt["result"]
                );
                assert_eq!(std::fs::read(&wal).unwrap(), before);
            }
            let conflict = env.install_request(push_id.clone(), &initial.initial).await;
            assert_eq!(error_code(&conflict), "conflict", "{conflict}");
            assert_eq!(result_of(&receipt_of(&mut env, &push_id).await), original);
        }
        let db = rusqlite::Connection::open(env.root.join("authority.sqlite")).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM proto_patch_audit", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM proto_patch_operations", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    });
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

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_original_scope_roundtrip() {
    timed!(async {
        let mut env = Env::new(0x41, Options::receipts()).await.unwrap();
        let (pushed, installed, stopped) = push_install_stop(&mut env).await;
        for (original, state) in [(&installed, "applied"), (&stopped, "applied")] {
            let id = operation_id(original);
            let polled = receipt_of(&mut env, &id).await;
            // The device returns the very receipt it committed at admission.
            assert_eq!(result_of(&polled), original["result"], "{polled}");
            assert_eq!(polled["result"]["state"], state);
            assert_eq!(polled["result"]["error"], Value::Null);
            coglet_runtime::validate("hub-receipt-applied", &polled["result"]).unwrap();
            // Receipt step is consistent with (<=) status, without atomicity.
            let status = env.simple("hub.status").await;
            assert!(
                status_step(&polled) <= status_step(&status),
                "{polled} {status}"
            );
        }
        // Initial push completed at its own verified quarantine boundary,
        // before install. It does not claim guest execution or a generation.
        let push_id = operation_id(&pushed);
        let polled = receipt_of(&mut env, &push_id).await;
        assert_eq!(result_of(&polled), terminal_initial(&pushed));
        coglet_runtime::validate("hub-receipt-applied", &polled["result"]).unwrap();
        // The receipt carries no applied generation or commit: exactly the four
        // frozen receipt fields.
        let mut keys: Vec<_> = polled["result"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        keys.sort();
        assert_eq!(keys, ["error", "operation_id", "state", "step"]);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_denies_cross_identity() {
    timed!(async {
        let mut env = Env::new(0x42, Options::receipts()).await.unwrap();
        let (pushed, installed, stopped) = push_install_stop(&mut env).await;
        let (actor, other_actor) = (env.actor.clone(), env.other_actor.clone());
        let never = correlation(777_777);
        let identities: [(&str, &str, Option<&str>); 4] = [
            ("another ticket", &actor, Some(OTHER_TICKET)),
            ("no ticket", &actor, None),
            ("another actor", &other_actor, Some(TICKET)),
            // May poll receipts but holds no grant for the original method.
            ("no original-method grant", &actor, Some(NARROW_TICKET)),
        ];
        for original in [&pushed, &installed, &stopped] {
            let id = operation_id(original);
            for (label, who, ticket) in identities {
                let known = receipt_as(&mut env, &id, who, ticket).await;
                let unknown = receipt_as(&mut env, &never, who, ticket).await;
                assert_eq!(error_code(&known), "not_found", "{label}: {known}");
                // Same typed reply as a never-admitted ID: existence is hidden.
                assert_eq!(error_of(&known), error_of(&unknown), "{label}");
            }
        }
        // An unprovisioned actor is denied identically for known and unknown IDs.
        let stranger = format!("hub:{}", key(0xEE, 1).public());
        let id = operation_id(&installed);
        let known = receipt_as(&mut env, &id, &stranger, Some(TICKET)).await;
        let unknown = receipt_as(&mut env, &never, &stranger, Some(TICKET)).await;
        denied(&known);
        assert_eq!(error_of(&known), error_of(&unknown));
        // Another target: the same denial whether or not the ID exists there.
        let other_target = format!("coglet:{}", key(0xEE, 3).public());
        for probe in [&id, &never] {
            let correlation_id = env.next();
            let mut request = env.request_with(
                "hub.receipt",
                correlation_id,
                json!({ "operation_id": probe }),
                &actor,
                Some(TICKET.to_owned()),
            );
            request["target"] = json!(other_target);
            denied(&env.call(request).await);
        }
        // The original caller still reads every receipt.
        for original in [&pushed, &installed, &stopped] {
            let polled = receipt_of(&mut env, &operation_id(original)).await;
            assert_eq!(result_of(&polled), terminal_initial(original));
        }
        // A cross-identity retry of the original method does not borrow it.
        let reused = env.request_with(
            "hub.stop",
            id.clone(),
            json!({}),
            &actor,
            Some(OTHER_TICKET.to_owned()),
        );
        assert_eq!(error_code(&env.call(reused).await), "conflict");
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_survives_restart() {
    timed!(async {
        let mut env = Env::new(0x43, Options::receipts()).await.unwrap();
        let (pushed, installed, stopped) = push_install_stop(&mut env).await;
        let before_status = env.simple("hub.status").await["result"].clone();
        env.restart_handler().await;
        for original in [&pushed, &installed, &stopped] {
            let polled = receipt_of(&mut env, &operation_id(original)).await;
            assert_eq!(result_of(&polled), terminal_initial(original), "{polled}");
        }
        // Original scope survived too: other identities stay denied after restart.
        let (actor, id) = (env.actor.clone(), operation_id(&installed));
        let other = receipt_as(&mut env, &id, &actor, Some(OTHER_TICKET)).await;
        assert_eq!(error_code(&other), "not_found");
        assert_eq!(env.simple("hub.status").await["result"], before_status);
        // Initial pre-install completion survives even without any install.
        let mut early = Env::new(0x44, Options::receipts()).await.unwrap();
        let bundle = early.bundle(1, None, &[]);
        let completed = early.push(&bundle).await;
        applied(&completed);
        let terminal = result_of(&receipt_of(&mut early, &operation_id(&completed)).await);
        assert_eq!(terminal, completed["result"]);
        patch_receipt_custody::assert_no_private_state(&early);
        early.restart_handler().await;
        let polled = receipt_of(&mut early, &operation_id(&completed)).await;
        assert_eq!(result_of(&polled), terminal);
        assert_eq!(polled["result"]["step"], 0);
        patch_receipt_custody::assert_no_private_state(&early);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_identical_retry_no_reexecute() {
    timed!(async {
        let mut env = Env::new(0x45, Options::receipts()).await.unwrap();
        let (_, installed, _) = push_install_stop(&mut env).await;
        let stop = env.request("hub.stop", json!({}));
        let first = env.call(stop.clone()).await;
        applied(&first);
        let status = env.simple("hub.status").await["result"].clone();
        for _ in 0..2 {
            assert_eq!(env.call(stop.clone()).await["result"], first["result"]);
        }
        env.restart_handler().await;
        assert_eq!(env.call(stop.clone()).await["result"], first["result"]);
        let polled = receipt_of(&mut env, &operation_id(&first)).await;
        assert_eq!(result_of(&polled), first["result"]);
        assert_eq!(env.simple("hub.status").await["result"], status);
        // Retrying the install under its original ID returns the original receipt.
        let again = env
            .install_request(operation_id(&installed), &installed_ref(&env).await)
            .await;
        assert_eq!(again["result"], installed["result"]);
    });
}

/// The signed initial ref accepted for the primary coglet (for install retries).
async fn installed_ref(env: &Env) -> Value {
    env.handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .map(|s| s.lock().unwrap().managed_identity().unwrap()["initial"].clone())
        .unwrap_or_else(|| panic!("service not open"))
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_conflicting_intent_typed() {
    timed!(async {
        let mut env = Env::new(0x46, Options::receipts()).await.unwrap();
        let (_, _, stopped) = push_install_stop(&mut env).await;
        let id = operation_id(&stopped);
        let actor = env.actor.clone();
        // Same ID, different method.
        let as_start = env.request_with(
            "hub.start",
            id.clone(),
            json!({}),
            &actor,
            Some(TICKET.to_owned()),
        );
        assert_eq!(error_code(&env.call(as_start).await), "conflict");
        // Same ID, same method, different ticket scope.
        let other_ticket = env.request_with(
            "hub.stop",
            id.clone(),
            json!({}),
            &actor,
            Some(OTHER_TICKET.to_owned()),
        );
        assert_eq!(error_code(&env.call(other_ticket).await), "conflict");
        // Neither conflict changed the original receipt.
        let polled = receipt_of(&mut env, &id).await;
        assert_eq!(result_of(&polled), stopped["result"]);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_install_retry_cannot_borrow_scope_or_reuse_stop_id() {
    timed!(async {
        let mut env = Env::new(0x4b, Options::receipts()).await.unwrap();
        let (_, installed, stopped) = push_install_stop(&mut env).await;
        let initial = installed_ref(&env).await;
        let delegation = env.delegation();
        let actor = env.actor.clone();
        for restart in [false, true] {
            if restart {
                env.restart_handler().await;
            }
            for (id, ticket) in [
                (operation_id(&installed), OTHER_TICKET),
                (operation_id(&stopped), TICKET),
            ] {
                let request = env.request_with(
                    "hub.install",
                    id,
                    json!({"initial":initial,"delegation":delegation}),
                    &actor,
                    Some(ticket.to_owned()),
                );
                let reply = env.call(request).await;
                assert_eq!(error_code(&reply), "conflict", "{reply}");
            }
            assert_eq!(
                result_of(&receipt_of(&mut env, &operation_id(&installed)).await),
                installed["result"]
            );
        }
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_queued_never_applied_without_boundary() {
    timed!(async {
        use patch_receipt_custody as custody;
        let mut env = Env::new(0x47, Options::receipts()).await.unwrap();
        // Fail the actual preinstall completion transaction AFTER verification.
        // Durable admission remains, but staging/audit/terminal receipt roll back.
        custody::hold_completion(&env);
        let bundle = env.bundle(1, None, &[]);
        let request = custody::request(&mut env, &bundle);
        let response = custody::send(&env, &request, &bundle).await;
        assert_eq!(error_code(&response), "unavailable", "{response}");
        let id = request["correlation_id"].as_str().unwrap();
        let original = custody::original(&env, &request, &bundle);
        let queued = result_of(&receipt_of(&mut env, id).await);
        assert_eq!(queued["state"], "queued");
        assert_eq!(queued["operation_id"], id);
        assert!(queued["step"].is_null() && queued["error"].is_null());
        for _ in 0..2 {
            assert_eq!(result_of(&receipt_of(&mut env, id).await), queued);
            assert_eq!(custody::original(&env, &request, &bundle), original);
            let db = custody::db(&env);
            for table in [
                "proto_patch_staging",
                "proto_patch_audit",
                "proto_patch_watermarks",
            ] {
                let count: i64 = db
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                    .unwrap();
                assert_eq!(count, 0, "rolled-back {table} must not publish completion");
            }
            assert_eq!(
                env.simple("hub.status").await["result"]["live_tree"],
                Value::Null
            );
            custody::assert_no_private_state(&env);
            env.restart_handler().await;
        }
        // An unknown ID never becomes a fabricated queued/applied receipt.
        let unknown = receipt_of(&mut env, &correlation(424_242)).await;
        assert_eq!(error_code(&unknown), "not_found");
        custody::release_completion(&env);
        let terminal = wait_applied(&mut env, id).await;
        assert_eq!(terminal["operation_id"], id);
        assert_eq!(terminal["step"], 0);
        assert_eq!(custody::original(&env, &request, &bundle), original);
        let audit = custody::audit(&env, &request, &bundle, &terminal);
        custody::assert_no_private_state(&env);
        env.restart_handler().await;
        assert_eq!(result_of(&receipt_of(&mut env, id).await), terminal);
        assert_eq!(custody::audit(&env, &request, &bundle, &terminal), audit);
        applied(&env.install(&bundle.initial, &env.delegation()).await);
        let status = env.simple("hub.status").await;
        assert_eq!(status["result"]["live_tree"], bundle.tip);
        assert_eq!(status["result"]["generation"], 1);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn installed_push_original_id_queued_then_applied() {
    timed!(async {
        let options = Options::receipts();
        let mut env = Env::new(0x48, options).await.unwrap();
        let (initial, installed) = pushed_and_installed(&mut env).await;
        use patch_receipt_custody as custody;
        let bundle = env.bundle(2, Some(&initial.tip), &[("revision", b"queued successor")]);
        let request = custody::request(&mut env, &bundle);
        let original_id = request["correlation_id"].as_str().unwrap();
        let attempts = custody::interrupt_installed_completion(&mut env, original_id).await;
        let interrupted = env
            .session
            .patch(request.clone(), &mut bundle.bytes.as_slice())
            .await;
        assert!(
            interrupted.is_err(),
            "panic before terminal reply must reset the stream"
        );
        assert!(attempts.load(Ordering::SeqCst) > 0);
        assert_eq!(custody::sql_receipt(&env, original_id)["state"], "queued");
        let original = custody::original(&env, &request, &bundle);
        let wal = env.retire_handler().await;
        let (before, cuts) = custody::cuts(&wal);
        assert!(
            cuts.is_empty(),
            "genuinely pre-effect, not a queued SQL mirror"
        );
        assert!(before["managed"]["operations"].get(original_id).is_none());
        assert_eq!(before["managed"]["live_commit"], initial.tip);
        assert_eq!(before["managed"]["code_pending"], true);
        env.reopen_handler(true).await;
        let recovered = custody::wait_terminal_sql(&env, original_id).await;
        applied(&installed);
        assert_eq!(recovered["state"], "applied");
        assert_eq!(recovered["operation_id"], original_id);
        assert_eq!(custody::original(&env, &request, &bundle), original);
        let audit = custody::audit(&env, &request, &bundle, &recovered);
        let mut terminal = Value::Null;
        for _ in 0..2 {
            let polled = receipt_of(&mut env, original_id).await;
            let result = result_of(&polled);
            assert_eq!(result["state"], "applied", "{polled}");
            assert_eq!(result["operation_id"], original_id);
            if terminal.is_null() {
                terminal = result.clone();
            } else {
                assert_eq!(terminal, result);
            }
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), json!(bundle.tip))
            );
            assert_eq!(result, recovered);
            assert_eq!(custody::original(&env, &request, &bundle), original);
            assert_eq!(custody::audit(&env, &request, &bundle, &result), audit);
            assert_eq!(env.simple("hub.status").await["result"]["generation"], 2);
            env.restart_handler().await;
        }
        let wal = env.retire_handler().await;
        let (after, cuts) = custody::cuts(&wal);
        assert_eq!(
            after["managed"]["code_pending"], false,
            "autonomous recovery clears the admission fence"
        );
        assert_eq!(cuts.len(), 1);
        assert_eq!(cuts[0]["operation_id"], original_id);
        assert_eq!(
            cuts[0]["patch"],
            coglet_proto::manage_patch::Patch::decode(&bundle.bytes)
                .unwrap()
                .value()
                .clone()
        );
        assert_eq!(
            after["managed"]["operations"][original_id]["receipt"],
            recovered
        );
        env.reopen_handler(true).await;
        // A historical install retry cannot overwrite the new live code.
        let delegation = env.delegation();
        let reply = env.install(&initial.initial, &delegation).await;
        assert_eq!(
            result_of(&reply),
            result_of(&installed),
            "exact original install retry returns its retained receipt"
        );
        assert_eq!(state(&env.simple("hub.status").await).1, bundle.tip);
        let wal = env.retire_handler().await;
        let (retried, retried_cuts) = custody::cuts(&wal);
        assert_eq!(retried_cuts, cuts);
        assert_eq!(retried["completed_segments"], after["completed_segments"]);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_request_validation_and_fixtures() {
    timed!(async {
        let mut env = Env::new(0x49, Options::receipts()).await.unwrap();
        let (_, installed, _) = push_install_stop(&mut env).await;
        let id = operation_id(&installed);
        // The frozen hub-receipt-* corpus consists of response-schema cases,
        // not RPC envelopes. In particular, '*-unknown' adds an unknown FIELD;
        // it is not a lookup of an unknown operation ID. Validate the unchanged
        // corpus and separately validate actual receiver responses below.
        let fixtures: Value =
            serde_json::from_str(include_str!("../../../spec/fixtures/hub/cases.json")).unwrap();
        let cases: Vec<_> = fixtures
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["name"].as_str().unwrap().starts_with("hub-receipt-"))
            .collect();
        assert!(!cases.is_empty());
        for case in cases {
            let valid =
                coglet_runtime::validate(case["type"].as_str().unwrap(), &case["value"]).is_ok();
            assert_eq!(valid, case["valid"].as_bool().unwrap(), "{}", case["name"]);
        }
        let polled = receipt_of(&mut env, &id).await;
        coglet_runtime::validate("hub-receipt-applied", &polled["result"]).unwrap();
        let unknown = receipt_of(&mut env, &correlation(424_249)).await;
        assert_eq!(error_code(&unknown), "not_found", "{unknown}");
        // Exercise the actual receiver directly for malformed envelopes: Session
        // validates outgoing requests and would otherwise hide receiver bugs.
        use coglet_proto::transport::{OperationHandler, RequestContext};
        let context = || RequestContext {
            invocation: std::sync::Arc::new(()),
            peer: env.config.hub,
            local: env.config.device,
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        };
        let handler = env.handler.as_ref().unwrap().clone();
        let receiver_context = context();
        let correlation_id = env.next();
        let actor = env.actor.clone();
        let mut missing = env.request_with(
            "hub.receipt",
            correlation_id,
            json!({}),
            &actor,
            Some(TICKET.to_owned()),
        );
        missing["params"] = json!({});
        let frame = handler.handle(receiver_context.clone(), missing).await;
        assert_eq!(error_code(&frame), "invalid_argument", "{frame}");
        let correlation_id = env.next();
        let mut bad_id = env.request_with(
            "hub.receipt",
            correlation_id,
            json!({"operation_id": "not-a-correlation-id"}),
            &actor,
            Some(TICKET.to_owned()),
        );
        bad_id["params"]["operation_id"] = json!("nope");
        let frame = handler.handle(receiver_context.clone(), bad_id).await;
        assert_eq!(error_code(&frame), "invalid_argument", "{frame}");
        let correlation_id = env.next();
        let mut no_context = env.request_with(
            "hub.receipt",
            correlation_id,
            json!({ "operation_id": id }),
            &actor,
            None,
        );
        no_context.as_object_mut().unwrap().remove("context");
        let frame = handler.handle(receiver_context, no_context).await;
        assert_eq!(error_code(&frame), "invalid_argument", "{frame}");
    });
}
