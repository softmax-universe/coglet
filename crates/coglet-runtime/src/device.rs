//! Authenticated router→device lifecycle. Authority and accepted refs are never
//! inferred from a remote proof. Boot admission precedes daemon readiness.
use crate::output_lease::OutputGate;
use crate::policy_local::ProducerProfile;
use crate::{DurableStore, Result, RuntimeService, admit_manifest, digest, validate};
#[path = "initial_push.rs"]
mod initial_push;
#[path = "installed_push.rs"]
mod installed_push;
#[path = "manage_patch_receiver.rs"]
mod manage_patch_receiver;
#[path = "producer_ops.rs"]
mod producer_ops;
#[path = "receipt.rs"]
mod receipt;
use coglet_proto::{
    authority::{
        Authority, Grant, Scope,
        accepted_refs::{Acceptance, AcceptedRefStore, Mode, PushOperation, StoreError},
        patches::{InstallPatch, PatchStore},
    },
    git_metadata::{RefKind, VerifiedRef},
    quarantine::BundleSink,
    transfer::DurableSink,
    transport::{GitStream, OperationHandler, RequestContext, TransportError},
    validator::{Limits, ValidationError, Validator, VerifiedContents},
};
use iroh::EndpointId;
use receipt::receipt_scope;
#[path = "manage_control.rs"]
mod manage_control;
#[path = "manage_tail.rs"]
mod manage_tail;
#[cfg(test)]
#[path = "manage_tail_tests.rs"]
mod manage_tail_tests;
pub use manage_control::ManageLimits;
#[cfg(test)]
#[path = "manage_control_tests.rs"]
mod manage_control_tests;

#[path = "receiver_fetch.rs"]
mod receiver_fetch;
pub use receiver_fetch::PublishedSnapshot;
#[path = "receiver_actions.rs"]
mod receiver_actions;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

/// Raw `/code` bytes admitted into a WAL snapshot. Hex encoding roughly doubles
/// durable size; the WAL transaction cap is 64MiB.
pub const MAX_CODE_BYTES: usize = 8 * 1024 * 1024;
const QUEUE: usize = 128;

/// Immediate-before-effect gate: request deadline plus trusted-time recheck
/// against the authority windows captured under the SQL guard.
type Gate<'a> = &'a dyn Fn() -> Result<u64>;

/// Local operator pins. Private keys never belong here.
#[derive(Clone, Debug)]
pub struct DeviceConfig {
    pub hub: EndpointId,
    pub device: EndpointId,
    pub wal_root: PathBuf,
    pub quarantine: PathBuf,
    pub catalog: Value,
    pub grants: Value,
    pub kill_switch: Option<PathBuf>,
    pub targets: BTreeMap<String, TargetPin>,
    pub adapter: Option<AdapterConfig>,
    /// ADR-0033 opt-in producer profile. `None` keeps legacy behavior: no local
    /// endpoint, no output gate. Never provisioned remotely.
    pub profile: Option<ProducerProfile>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetPin {
    /// Explicit publications only; empty by default. Keys are exact Git refs.
    #[serde(default)]
    pub fetch_snapshots: BTreeMap<String, PublishedSnapshot>,
    #[serde(default)]
    pub manage: ManageLimits,
    pub grant_generation: u64,
    pub delegation_generation: u64,
    #[serde(default)]
    pub native_schedule: Option<Value>,
}

/// Optional local adapter listener for one installed coglet. Sharing the service
/// `Arc` does not schedule Wasm by itself.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterConfig {
    pub socket: PathBuf,
    pub binding: PathBuf,
    pub uid: u32,
    pub coglet: String,
}

struct Inner {
    config: DeviceConfig,
    authority: Authority,
    store: AcceptedRefStore,
    patches: PatchStore,
    validator: PathBuf,
    clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    services: Mutex<BTreeMap<String, Arc<Mutex<RuntimeService>>>>,
    receiver_drains: BTreeMap<String, Arc<tokio::sync::Mutex<()>>>,
    patch_recovery: BTreeMap<String, Arc<tokio::sync::Notify>>,
    adapter_started: AtomicBool,
    /// Per-target output gates; empty without a producer profile. Every gate is
    /// created CLOSED here, before any adapter listener exists.
    gates: BTreeMap<String, Arc<OutputGate>>,
    /// Minted fresh per process; never persisted. Leases bind to it.
    daemon_instance: String,
    /// Targets whose emergency obligation THIS process retained.
    retained_here: Mutex<BTreeSet<String>>,
    producer_started: AtomicBool,
}

// Recovery tasks hold only Weak<Inner> between bounded passes. Wake dormant
// tasks when their owning handler retires so no idle task retains a WAL owner.
impl Drop for Inner {
    fn drop(&mut self) {
        for notify in self.patch_recovery.values() {
            notify.notify_one();
        }
    }
}

/// Session handler for `hub.git.push` / install / start / stop / status.
#[derive(Clone)]
pub struct DeviceHandler {
    inner: Arc<Inner>,
}

impl DeviceHandler {
    /// `authority` must already contain peers, scopes, grants and the current
    /// delegation. This constructor never provisions or accepts a delegation.
    pub fn new(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Result<Self> {
        if config.hub == config.device {
            return Err("hub and device pins must differ".into());
        }
        if !config.catalog.is_array() || !config.grants.is_object() {
            return Err("catalog must be an array and grants an object".into());
        }
        create_private_dir(&config.wal_root)?;
        create_private_dir(&config.quarantine)?;
        let store = AcceptedRefStore::new(authority.clone()).map_err(store_text)?;
        let patches =
            PatchStore::new(authority.clone()).map_err(manage_patch_receiver::store_text)?;
        let mut gates = BTreeMap::new();
        if let Some(profile) = &config.profile {
            profile.validate(&config.targets)?;
            for target in config.targets.keys() {
                gates.insert(target.clone(), OutputGate::new_closed());
            }
        }
        let daemon_instance = producer_ops::random_hex32()?;
        let receiver_drains = config
            .targets
            .keys()
            .map(|id| (id.clone(), Arc::new(tokio::sync::Mutex::new(()))))
            .collect();
        let patch_recovery = config
            .targets
            .keys()
            .map(|id| (id.clone(), Arc::new(tokio::sync::Notify::new())))
            .collect();
        let handler = Self {
            inner: Arc::new(Inner {
                config,
                receiver_drains,
                patch_recovery,
                authority,
                store,
                patches,
                validator: validator.as_ref().to_owned(),
                clock,
                services: Mutex::new(BTreeMap::new()),
                adapter_started: AtomicBool::new(false),
                gates,
                daemon_instance,
                retained_here: Mutex::new(BTreeSet::new()),
                producer_started: AtomicBool::new(false),
            }),
        };
        handler.resume_initial_pushes()?;
        handler.resume_manage_patches()?;
        handler.resume_receiver()?;
        Ok(handler)
    }

    pub fn config(&self) -> &DeviceConfig {
        &self.inner.config
    }

    /// Complete restart admission before binding any device endpoint. Integrity
    /// or persistence errors abort startup; ordinary admission refusals durably
    /// fault only their installed coglet. No receipt or guest step is created.
    pub async fn recover_running(&self) -> Result<()> {
        for coglet in self.inner.config.targets.keys() {
            let handler = self.clone();
            let target = coglet.clone();
            let opened = tokio::task::spawn_blocking(move || -> Result<_> {
                let Some(setup) = handler.original_setup(&target)? else {
                    return Ok(None);
                };
                let service = handler.open_service(&target, &setup)?;
                let locked = service.lock().map_err(|_| "unavailable")?;
                let identity = locked
                    .managed_identity()
                    .ok_or("missing installed identity")?;
                handler.verify_install_identity(&target, identity)?;
                let running = locked.managed_status()["state"] == "running";
                drop(locked);
                Ok(Some((service, running)))
            })
            .await
            .map_err(|_| "recovery task failed")??;
            let Some((service, running)) = opened else {
                continue;
            };
            if running {
                let verified = self.recover_setup(coglet).await;
                let handler = self.clone();
                let target = coglet.clone();
                tokio::task::spawn_blocking(move || -> Result<()> {
                    let admission = (|| -> Result<()> {
                        let (_, setup, _) = verified?.ok_or("missing installed artifact")?;
                        let recovery = service
                            .lock()
                            .map_err(|_| "unavailable")?
                            .managed_recovery()?;
                        let pin = handler.pin(&target)?;
                        if recovery.grant_generation != pin.grant_generation
                            || recovery.delegation_generation != pin.delegation_generation
                        {
                            return Err("changed start authority generations".into());
                        }
                        admit_manifest(
                            &setup["manifest"],
                            &handler.inner.config.catalog,
                            &handler.inner.config.grants,
                        )?;
                        let scope = Scope {
                            actor: recovery.scope.actor.clone(),
                            ticket: recovery.scope.ticket.clone(),
                        };
                        let grant = Self::grant("hub.start", &target, recovery.grant_generation);
                        handler.inner.authority.runtime_boundary_operation(
                            handler.inner.config.hub,
                            handler.inner.config.device,
                            &target,
                            &scope,
                            &grant,
                            recovery.delegation_generation,
                            None,
                            Some(&recovery.operation_id),
                            handler.clock_fn(),
                            |proof, recheck| {
                                if recovery.delegation != *proof {
                                    return Err("permission_denied".into());
                                }
                                let mut locked = service.lock().map_err(|_| "unavailable")?;
                                locked.managed_verify_code(&setup)?;
                                locked.managed_recovery()?;
                                handler.require_kill_clear()?;
                                recheck()?;
                                handler.enable_native(&target, &mut locked)?;
                                handler.require_kill_clear()?;
                                recheck()?;
                                Ok(())
                            },
                        )
                    })();
                    if let Err(error) = &admission {
                        // The reason stays local: status reports only the fence.
                        eprintln!("cogletd restart admission refused: {error}");
                        service
                            .lock()
                            .map_err(|_| "unavailable")?
                            .managed_recovery_fault()?;
                    }
                    Ok(())
                })
                .await
                .map_err(|_| "recovery task failed")??;
            }
            self.start_adapter(coglet);
        }
        Ok(())
    }

    /// Installed coordinator, if this process already opened it. Tests may share
    /// this `Arc` with an adapter listener; it is not a security bypass.
    pub fn share_service(&self, coglet: &str) -> Option<Arc<Mutex<RuntimeService>>> {
        self.inner.services.lock().ok()?.get(coglet).cloned()
    }

    fn pin(&self, coglet: &str) -> std::result::Result<&TargetPin, &'static str> {
        self.inner
            .config
            .targets
            .get(coglet)
            .ok_or("permission_denied")
    }

    fn pinned_peer(&self, context: &RequestContext) -> std::result::Result<(), &'static str> {
        if context.peer != self.inner.config.hub || context.local != self.inner.config.device {
            Err("permission_denied")
        } else {
            Ok(())
        }
    }

    fn scope(request: &Value) -> Scope {
        Scope {
            actor: request["context"]["actor"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            ticket: request["context"]["ticket"].as_str().map(str::to_owned),
        }
    }

    fn grant(method: &str, coglet: &str, generation: u64) -> Grant {
        Grant {
            method: method.into(),
            target: Some(coglet.into()),
            expires: 0,
            generation,
        }
    }

    fn clock_fn(&self) -> impl Fn() -> Option<u64> + Send + 'static {
        let clock = self.inner.clock.clone();
        move || clock()
    }

    fn wal(&self, coglet: &str) -> PathBuf {
        self.inner
            .config
            .wal_root
            .join(digest(coglet.as_bytes()))
            .join("state.wal")
    }

    async fn setup_from_bundle(
        &self,
        bytes: &[u8],
        metadata: &VerifiedRef,
        coglet: &str,
    ) -> Result<Value> {
        if bytes.is_empty() || bytes.len() > 64 * 1024 * 1024 {
            return Err("resource_exhausted".into());
        }
        let mut sink = BundleSink::create(&self.inner.config.quarantine, bytes.len() as u64)
            .await
            .map_err(|e| e.to_string())?;
        for chunk in bytes.chunks(32768) {
            DurableSink::append(&mut sink, chunk)
                .await
                .map_err(|e| e.to_string())?;
        }
        let hash = hex::encode(Sha256::digest(bytes));
        let envelope = sink
            .check_envelope(metadata, &hash, Limits::default().objects)
            .await
            .map_err(|e| e.to_string())?;
        let bundle = envelope
            .validate(&Validator::new(&self.inner.validator), Limits::default())
            .await
            .map_err(validation_text)?;
        setup_from_contents(bundle.contents(), coglet)
    }

    fn peek_identity(&self, coglet: &str) -> Result<Value> {
        // Keep transient WAL opens under the same custody mutex as open_service.
        let services = self
            .inner
            .services
            .lock()
            .map_err(|_| "unavailable".to_owned())?;
        if let Some(service) = services.get(coglet).cloned() {
            drop(services);
            let locked = service.lock().map_err(|_| "unavailable".to_owned())?;
            return locked
                .managed_identity()
                .cloned()
                .ok_or_else(|| "permission_denied".into());
        }
        let path = self.wal(coglet);
        if !path.is_file() {
            return Err("not_installed".into());
        }
        let store = DurableStore::open(&path)?;
        let Some(state) = store.state() else {
            return Err("not_installed".into());
        };
        let identity = state
            .pointer("/managed/identity")
            .cloned()
            .filter(Value::is_object)
            .ok_or_else(|| "permission_denied".into());
        drop(store);
        drop(services);
        identity
    }

    fn verify_install_identity(&self, target: &str, identity: &Value) -> Result<()> {
        if identity.get("initial").is_some_and(Value::is_string) {
            let router = self.inner.config.hub.to_string();
            let patch = coglet_proto::manage_patch::Patch::from_value(identity["patch"].clone())
                .map_err(|_| "invalid installed identity".to_owned())?;
            patch
                .verify(&router, target)
                .map_err(|_| "invalid installed identity".to_owned())?;
            if identity["router"] != router
                || identity["target"] != target
                || patch.value().get("base").is_some()
                || patch.value()["revision"] != identity["initial"]
                || identity["live_commit"] != identity["initial"]
            {
                return Err("invalid installed identity".into());
            }
            return Ok(());
        }
        VerifiedRef::verify(
            &identity["initial"],
            RefKind::Hub,
            &self.inner.config.hub.to_string(),
            target,
        )
        .map(|_| ())
        .map_err(|_| "invalid installed identity".into())
    }

    async fn recover_setup(&self, coglet: &str) -> Result<Option<(Value, Value, Value)>> {
        let handler = self.clone();
        let coglet_owned = coglet.to_owned();
        let recovered = tokio::task::spawn_blocking(move || {
            let Some(root) = handler.original_setup(&coglet_owned)? else {
                return Ok(None);
            };
            let service = handler.open_service(&coglet_owned, &root)?;
            let locked = service.lock().map_err(|_| "unavailable".to_owned())?;
            Ok::<_, String>(Some((
                locked
                    .managed_identity()
                    .cloned()
                    .ok_or("permission_denied")?,
                root,
                locked
                    .managed_code_ref()
                    .cloned()
                    .ok_or("permission_denied")?,
            )))
        })
        .await
        .map_err(|_| "unavailable".to_owned())??;
        let Some((identity, _root, active)) = recovered else {
            return Ok(None);
        };
        if identity.get("initial").is_some_and(Value::is_string) {
            // Filesystem-patch install: replay the retained signed root and
            // successor patches, re-run local executable/manifest/provenance
            // policy and compare with the actual recovered /code. No Git
            // validator, signed ref or accepted-ref archive is consulted.
            let handler = self.clone();
            let coglet_owned = coglet.to_owned();
            let service = self.share_service(coglet).ok_or("unavailable")?;
            let identity_owned = identity.clone();
            let setup = tokio::task::spawn_blocking(move || -> Result<Value> {
                handler.verify_install_identity(&coglet_owned, &identity_owned)?;
                let locked = service.lock().map_err(|_| "unavailable".to_owned())?;
                let files = locked.managed_patch_replay()?;
                handler
                    .verify_patch_code(&coglet_owned, &files)
                    .map_err(|e| e.reason().to_owned())?;
                let setup = setup_from_files(&files, &coglet_owned)?;
                locked.managed_verify_code(&setup)?;
                Ok(setup)
            })
            .await
            .map_err(|_| "unavailable".to_owned())??;
            return Ok(Some((identity, setup, active)));
        }
        let initial = active.clone();
        let handler = self.clone();
        let coglet_owned = coglet.to_owned();
        let loaded = tokio::task::spawn_blocking(move || {
            let metadata = VerifiedRef::verify(
                &initial,
                RefKind::Hub,
                &handler.inner.config.hub.to_string(),
                &coglet_owned,
            )
            .map_err(|_| "permission_denied".to_owned())?;
            let bytes = handler
                .inner
                .store
                .installed_bundle(&metadata)
                .map_err(store_text)?;
            Ok::<_, String>((metadata, bytes))
        })
        .await
        .map_err(|_| "unavailable".to_owned())??;
        let verified = self.setup_from_bundle(&loaded.1, &loaded.0, coglet).await?;
        let service = self.share_service(coglet).ok_or("unavailable")?;
        let checked = verified.clone();
        tokio::task::spawn_blocking(move || {
            service
                .lock()
                .map_err(|_| "unavailable".to_owned())?
                .managed_verify_code(&checked)
        })
        .await
        .map_err(|_| "unavailable".to_owned())??;
        Ok(Some((identity, verified, active)))
    }

    fn apply_install(
        &self,
        coglet: &str,
        request: &Value,
        setup: &Value,
        proof: &Value,
        patch: &InstallPatch,
        gate: Gate<'_>,
    ) -> Result<Value> {
        if request["params"]["delegation"] != *proof {
            return Err("permission_denied".into());
        }
        let pin = self.pin(coglet)?;
        if proof["statement"]["generation"] != pin.delegation_generation {
            return Err("permission_denied".into());
        }
        admit_manifest(
            &setup["manifest"],
            &self.inner.config.catalog,
            &self.inner.config.grants,
        )?;
        if setup["manifest"]["id"] != coglet || self.inner.config.grants["coglet"] != coglet {
            return Err("permission_denied".into());
        }
        let wasm = hex::decode(
            setup["initial_files"]["/code/bin/step.wasm"]
                .as_str()
                .ok_or("permission_denied")?,
        )
        .map_err(|_| "permission_denied".to_owned())?;
        let operation_id = request["correlation_id"].as_str().unwrap();
        let router = self.inner.config.hub.to_string();
        // Immutable install identity: the exact original signed root patch and
        // its separate admission context; never a Git statement or staged read.
        let mut identity = json!({
            "initial": patch.tree,
            "patch": patch.signed,
            "router": router,
            "target": coglet,
            "delegation": proof,
            "live_commit": patch.tree,
            "config": {
                "catalog": self.inner.config.catalog,
                "grants": self.inner.config.grants,
                "wasm_sha256": digest(&wasm)
            }
        });
        let mut code_scope = json!({"actor":patch.actor,"method":"manage.patch"});
        if let Some(ticket) = &patch.ticket {
            code_scope["ticket"] = json!(ticket);
        }
        identity["policy_admission"] = json!({"router":router,
            "code":{"signed_ref":null,"patch":patch.signed,"operation_id":patch.operation_id,
                "intent":patch.intent,"scope":code_scope},
            "install":{"operation_id":operation_id,
                "intent":self.operation_intent(request)?,"scope":receipt_scope(request)}});
        match self.peek_identity(coglet) {
            Ok(saved) => {
                if let Some(original) = saved.get("policy_admission") {
                    identity["policy_admission"] = original.clone();
                } else {
                    identity.as_object_mut().unwrap().remove("policy_admission");
                }
            }
            Err(e) if e == "not_installed" => {}
            Err(e) => return Err(e),
        }
        let receipt = {
            let mut services = self.inner.services.lock().map_err(|_| "unavailable")?;
            if let Some(service) = services.get(coglet) {
                let mut locked = service.lock().map_err(|_| "unavailable")?;
                gate()?;
                // A cached coordinator must already have its immutable install
                // identity. Never bind new metadata to stale unmanaged bytes.
                if locked.managed_identity().is_none() {
                    return Err("permission_denied".into());
                }
                // Retrying the same install never rewrites the original context.
                if let Some(original) = locked
                    .managed_identity()
                    .and_then(|v| v.get("policy_admission"))
                {
                    identity["policy_admission"] = original.clone();
                } else {
                    identity.as_object_mut().unwrap().remove("policy_admission");
                }
                locked.managed_install_scoped(
                    &identity,
                    operation_id,
                    Some(&receipt_scope(request)),
                )?
            } else {
                let path = self.wal(coglet);
                create_private_dir(path.parent().ok_or("invalid WAL path")?)?;
                let opened = RuntimeService::open_for_install(
                    &path,
                    setup,
                    QUEUE,
                    &identity,
                    operation_id,
                    &receipt_scope(request),
                    gate,
                )?;
                let receipt = opened
                    .managed_install_receipt()
                    .ok_or("unavailable")?
                    .clone();
                services.insert(coglet.to_owned(), Arc::new(Mutex::new(opened)));
                receipt
            }
        };
        validate("hub-mutation-receipt", &receipt)?;
        self.start_adapter(coglet);
        Ok(receipt)
    }

    fn apply_start(
        &self,
        coglet: &str,
        request: &Value,
        setup: &Value,
        proof: &Value,
        gate: Gate<'_>,
    ) -> Result<Value> {
        admit_manifest(
            &setup["manifest"],
            &self.inner.config.catalog,
            &self.inner.config.grants,
        )?;
        self.require_kill_clear()?;
        let service = self.open_service(coglet, setup)?;
        let mut locked = service.lock().map_err(|_| "unavailable".to_owned())?;
        if locked.managed_identity().is_none() {
            return Err("permission_denied".into());
        }
        // Waiting for the service mutex may outlive the authority windows.
        gate()?;
        let intent = self.operation_intent(request)?;
        let id = request["correlation_id"]
            .as_str()
            .ok_or("invalid_argument")?;
        if let Some(receipt) = locked.managed_operation_receipt(id, &intent)? {
            return Ok(receipt);
        }
        locked.managed_verify_code(setup)?;
        self.enable_native(coglet, &mut locked)?;
        // enable_native can be expensive and the kill switch may latch while
        // waiting: re-read both immediately before the effect.
        self.require_kill_clear()?;
        gate()?;
        let pin = self.pin(coglet)?;
        let receipt = locked.managed_start_authorized(&crate::execution::StartRecovery {
            operation_id: id.into(),
            intent,
            scope: receipt_scope(request),
            grant_generation: pin.grant_generation,
            delegation_generation: pin.delegation_generation,
            delegation: proof.clone(),
        })?;
        validate("hub-mutation-receipt", &receipt)?;
        Ok(receipt)
    }

    fn open_service(&self, coglet: &str, setup: &Value) -> Result<Arc<Mutex<RuntimeService>>> {
        let path = self.wal(coglet);
        if let Some(parent) = path.parent() {
            create_private_dir(parent)?;
        }
        let mut services = self
            .inner
            .services
            .lock()
            .map_err(|_| "unavailable".to_owned())?;
        if let Some(existing) = services.get(coglet) {
            return Ok(existing.clone());
        }
        let opened = RuntimeService::open(&path, setup, QUEUE)?;
        let shared = Arc::new(Mutex::new(opened));
        services.insert(coglet.to_owned(), shared.clone());
        Ok(shared)
    }

    fn operation_intent(&self, request: &Value) -> Result<String> {
        Ok(digest(&crate::cbor(&json!({
            "peer":self.inner.config.hub.to_string(),
            "method":request["method"], "target":request["target"],
            "params":request["params"], "context":request["context"]
        }))?))
    }

    fn enable_native(&self, coglet: &str, service: &mut RuntimeService) -> Result<()> {
        let schedule = self
            .pin(coglet)?
            .native_schedule
            .clone()
            .ok_or("native schedule required; no mock fallback")?;
        #[cfg(feature = "native-engine")]
        {
            service.enable_native(serde_json::from_value(schedule).map_err(|e| e.to_string())?)
        }
        #[cfg(not(feature = "native-engine"))]
        {
            let _ = (schedule, service);
            Err("native-engine feature unavailable; no mock fallback".into())
        }
    }

    fn require_kill_clear(&self) -> Result<()> {
        let Some(path) = &self.inner.config.kill_switch else {
            return Err("unavailable".into());
        };
        let raw = std::fs::read(path).map_err(|_| "unavailable".to_owned())?;
        let value: Value = serde_json::from_slice(&raw).map_err(|_| "unavailable".to_owned())?;
        match value {
            Value::Object(map)
                if map.len() == 1 && map.get("latched") == Some(&Value::Bool(false)) =>
            {
                Ok(())
            }
            Value::Object(map)
                if map.len() == 1 && map.get("latched") == Some(&Value::Bool(true)) =>
            {
                Err("permission_denied".into())
            }
            _ => Err("unavailable".into()),
        }
    }

    fn apply_stop(&self, coglet: &str, request: &Value, gate: Gate<'_>) -> Result<Value> {
        // Original private setup (never the newest pushed ref), read only after
        // authorization, under the same blocking authority boundary.
        let setup = self
            .original_setup(coglet)?
            .ok_or_else(|| "permission_denied".to_owned())?;
        let service = self.open_service(coglet, &setup)?;
        let mut locked = service.lock().map_err(|_| "unavailable".to_owned())?;
        let now = gate()?;
        let intent = self.operation_intent(request)?;
        let receipt = locked.managed_operation(
            request["correlation_id"]
                .as_str()
                .ok_or("invalid_argument")?,
            &intent,
            false,
            now,
            &receipt_scope(request),
        )?;
        validate("hub-mutation-receipt", &receipt)?;
        Ok(receipt)
    }

    fn apply_status(&self, coglet: &str, gate: Gate<'_>) -> Result<Value> {
        // Status reads the original private setup/WAL like stop; it never needs
        // the newest pushed (or retained-bundle) bytes.
        let service = match (self.share_service(coglet), self.original_setup(coglet)?) {
            (Some(service), _) => service,
            (None, Some(setup)) => self.open_service(coglet, &setup)?,
            (None, None) => {
                let status = json!({"state":"stopped","live_tree":Value::Null,"generation":Value::Null,"step":0,"pending":0,"error":Value::Null});
                validate("hub-status", &status)?;
                return Ok(status);
            }
        };
        let locked = service.lock().map_err(|_| "unavailable".to_owned())?;
        gate()?;
        if locked.managed_identity().is_none() {
            return Err("permission_denied".into());
        }
        let status = locked.managed_status();
        validate("hub-status", &status)?;
        Ok(status)
    }

    /// Original private setup (never the newest pushed ref). Blocking I/O.
    fn original_setup(&self, coglet: &str) -> Result<Option<Value>> {
        let services = self
            .inner
            .services
            .lock()
            .map_err(|_| "unavailable".to_owned())?;
        if let Some(service) = services.get(coglet).cloned() {
            drop(services);
            return Ok(Some(
                service
                    .lock()
                    .map_err(|_| "unavailable".to_owned())?
                    .managed_setup()
                    .clone(),
            ));
        }
        let path = self.wal(coglet);
        if !path.is_file() {
            return Ok(None);
        }
        let store = DurableStore::open(&path)?;
        let Some(state) = store.state() else {
            return Ok(None);
        };
        let setup = state
            .pointer("/completed_segments/0/initial_setup")
            .or_else(|| state.pointer("/runtime/initial_setup"))
            .cloned()
            .map(Some)
            .ok_or_else(|| "unavailable".into());
        drop(store);
        drop(services);
        setup
    }

    fn start_adapter(&self, coglet: &str) {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
        {
            let Some(adapter) = &self.inner.config.adapter else {
                return;
            };
            if adapter.coglet != coglet {
                return;
            }
            // With a producer profile an ungated adapter would bypass output
            // custody: refuse to start it rather than expose it.
            let gate = self.inner.gates.get(coglet).cloned();
            if self.inner.config.profile.is_some() && gate.is_none() {
                eprintln!("cogletd adapter listener: no output gate for target; not started");
                return;
            }
            if self.inner.adapter_started.swap(true, Ordering::SeqCst) {
                return;
            }
            let Some(service) = self.share_service(coglet) else {
                self.inner.adapter_started.store(false, Ordering::SeqCst);
                return;
            };
            let adapter = adapter.clone();
            let _ = std::thread::Builder::new()
                .name("cogletd-adapter".into())
                .spawn(move || {
                    if let Err(error) = bind_adapter(adapter, service, gate) {
                        eprintln!("cogletd adapter listener: {error}");
                    }
                });
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios")))]
        let _ = coglet;
    }

    async fn handle_lifecycle(&self, context: RequestContext, request: Value) -> Value {
        let shape = if request["method"] == "hub.install" {
            coglet_proto::signing::validate_install_request(&request, (self.inner.clock)())
                .map_err(|e| e.to_string())
        } else {
            validate("hub-request", &request)
        };
        if shape.is_err() {
            return fail(&request, "invalid_argument");
        }
        if let Err(code) = self.pinned_peer(&context) {
            return fail(&request, code);
        }
        let Some(method) = request["method"].as_str() else {
            return fail(&request, "invalid_argument");
        };
        let Some(coglet) = request["target"].as_str().map(str::to_owned) else {
            return fail(&request, "invalid_argument");
        };
        match method {
            "hub.install" | "hub.start" | "hub.stop" | "hub.status" | "hub.receipt"
            | "hub.inbox" | "hub.cancel" | "manage.read" | "manage.write" | "manage.pause"
            | "manage.step" | "hub.actions" => {}
            "hub.git.push" | "hub.git.fetch" | "hub.events" | "hub.health" | "hub.enroll" => {
                return fail(&request, "permission_denied");
            }
            _ => return fail(&request, "invalid_argument"),
        }
        let Ok(pin) = self.pin(&coglet) else {
            return fail(&request, "permission_denied");
        };
        let pin = pin.clone();
        let result = match method {
            "hub.install" => self.install(context, request.clone(), coglet, pin).await,
            "hub.start" => self.start(context, request.clone(), coglet, pin).await,
            "hub.stop" => self.stop(context, request.clone(), coglet, pin).await,
            "hub.status" => self.status(context, request.clone(), coglet, pin).await,
            "hub.receipt" => self.receipt(context, request.clone(), coglet, pin).await,
            "hub.actions" => {
                self.receive_action(context, request.clone(), coglet, pin)
                    .await
            }
            "manage.pause" | "manage.step" => {
                let first = self
                    .manage_control(
                        context.clone(),
                        request.clone(),
                        coglet.clone(),
                        pin.clone(),
                    )
                    .await;
                match first {
                    Ok(result) if result["state"] == "queued" => {
                        match self.drain_receiver(&coglet).await {
                            Ok(()) => {
                                let result = self
                                    .manage_control(context, request.clone(), coglet, pin)
                                    .await;
                                if result.as_ref().is_ok_and(|r| r["state"] == "queued") {
                                    Err("unavailable".into())
                                } else {
                                    result
                                }
                            }
                            Err(error) => Err(error),
                        }
                    }
                    other => other,
                }
            }
            "hub.inbox" | "hub.cancel" | "manage.read" | "manage.write" => {
                // The owned retry driver drains durable queued work. Spawning
                // one strong handler/permit waiter per admission would turn a
                // full queue into an unbounded tail behind a single guest.
                self.manage_control(context, request.clone(), coglet.clone(), pin)
                    .await
            }
            _ => Err("permission_denied".into()),
        };
        match result {
            Ok(result) => reply(&request, result),
            Err(error) => fail(&request, wire(&error)),
        }
    }

    async fn install(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
        pin: TargetPin,
    ) -> Result<Value> {
        // Current wire: `initial` is the staged root code tree hash. Authority is
        // the retained original manage.patch operation, re-derived under the SQL
        // writer; an old signed-ref shape never reaches this point.
        let initial = request["params"]["initial"]
            .as_str()
            .ok_or("invalid_argument")?
            .to_owned();
        let handler = self.clone();
        tokio::task::spawn_blocking(move || {
            let scope = Self::scope(&request);
            let grant = Self::grant("hub.install", &coglet, pin.grant_generation);
            let id = request["correlation_id"]
                .as_str()
                .ok_or("invalid_argument")?
                .to_owned();
            handler.inner.authority.runtime_boundary_install_patch(
                handler.inner.config.hub,
                handler.inner.config.device,
                &coglet,
                &scope,
                &grant,
                pin.delegation_generation,
                &initial,
                &id,
                handler.clock_fn(),
                |proof, recheck, patch| {
                    let gate = || deadline_gate(&context, recheck);
                    gate()?;
                    // Local executable/manifest/provenance policy is re-run before
                    // any private WAL exists; preinstall success is not trusted as
                    // current local policy.
                    handler
                        .verify_patch_code(&coglet, &patch.files)
                        .map_err(|e| e.code().to_owned())?;
                    let setup = setup_from_files(&patch.files, &coglet)?;
                    handler.apply_install(&coglet, &request, &setup, proof, patch, &gate)
                },
            )
        })
        .await
        .map_err(|_| "unavailable".to_owned())?
    }

    async fn start(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
        pin: TargetPin,
    ) -> Result<Value> {
        let recovered = self
            .recover_setup(&coglet)
            .await?
            .ok_or_else(|| "permission_denied".to_owned())?;
        let handler = self.clone();
        tokio::task::spawn_blocking(move || {
            let (_, setup, _) = recovered;
            let scope = Self::scope(&request);
            let grant = Self::grant("hub.start", &coglet, pin.grant_generation);
            handler.inner.authority.runtime_boundary_operation(
                handler.inner.config.hub,
                handler.inner.config.device,
                &coglet,
                &scope,
                &grant,
                pin.delegation_generation,
                None, // live installed archive was revalidated, not the newest staged ref
                request["correlation_id"].as_str(),
                handler.clock_fn(),
                |proof, recheck| {
                    let gate = || deadline_gate(&context, recheck);
                    gate()?;
                    handler.apply_start(&coglet, &request, &setup, proof, &gate)
                },
            )
        })
        .await
        .map_err(|_| "unavailable".to_owned())?
    }

    async fn stop(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
        pin: TargetPin,
    ) -> Result<Value> {
        loop {
            // A queued receipt durably fences new execution while the original
            // detached guest finishes. Never wait with SQL/service custody held.
            let receipt = self
                .stop_once(
                    context.clone(),
                    request.clone(),
                    coglet.clone(),
                    pin.clone(),
                )
                .await?;
            if receipt["state"] != "queued" {
                return Ok(receipt);
            }
            if tokio::time::Instant::now() >= context.deadline {
                return Err("unavailable".into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    async fn stop_once(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
        pin: TargetPin,
    ) -> Result<Value> {
        let handler = self.clone();
        tokio::task::spawn_blocking(move || {
            // Stopping must not require accepting or executing replacement code.
            // Recover the original pinned setup from the private WAL (blocking
            // I/O and a possibly contended service mutex), not the newest ref.
            if tokio::time::Instant::now() >= context.deadline {
                return Err("unavailable".into());
            }
            let scope = Self::scope(&request);
            let grant = Self::grant("hub.stop", &coglet, pin.grant_generation);
            handler.inner.authority.runtime_boundary_operation(
                handler.inner.config.hub,
                handler.inner.config.device,
                &coglet,
                &scope,
                &grant,
                pin.delegation_generation,
                None,
                request["correlation_id"].as_str(),
                handler.clock_fn(),
                |_, recheck| {
                    let gate = || deadline_gate(&context, recheck);
                    gate()?;
                    handler.apply_stop(&coglet, &request, &gate)
                },
            )
        })
        .await
        .map_err(|_| "unavailable".to_owned())?
    }

    async fn status(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
        pin: TargetPin,
    ) -> Result<Value> {
        let handler = self.clone();
        tokio::task::spawn_blocking(move || {
            // Status reports the installed identity from the original private
            // setup; it never depends on the newest pushed/verified bytes.
            if tokio::time::Instant::now() >= context.deadline {
                return Err("unavailable".into());
            }
            let scope = Self::scope(&request);
            let grant = Self::grant("hub.status", &coglet, pin.grant_generation);
            handler.inner.authority.runtime_boundary(
                handler.inner.config.hub,
                handler.inner.config.device,
                &coglet,
                &scope,
                &grant,
                pin.delegation_generation,
                None,
                handler.clock_fn(),
                |_, recheck| {
                    let gate = || deadline_gate(&context, recheck);
                    gate()?;
                    handler.apply_status(&coglet, &gate)
                },
            )
        })
        .await
        .map_err(|_| "unavailable".to_owned())?
    }
}

#[allow(unreachable_code)]
fn bind_adapter(
    adapter: AdapterConfig,
    service: Arc<Mutex<RuntimeService>>,
    gate: Option<Arc<OutputGate>>,
) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
    {
        let binding = crate::SurfaceBinding::from_config(
            &std::fs::read(&adapter.binding).map_err(|e| e.to_string())?,
        )?;
        let mut server =
            crate::socket::SurfaceListener::bind(&adapter.socket, adapter.uid, binding)?
                .with_service(service)?;
        if let Some(gate) = gate {
            server = server.with_output_gate(gate);
        }
        loop {
            if let Err(error) = server.serve_one() {
                eprintln!("adapter connection: {error}");
            }
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios")))]
    {
        let _ = (adapter, service, gate);
        Err("adapter listener requires a Unix socket transport".into())
    }
}

fn deadline_gate(
    context: &RequestContext,
    recheck: &dyn Fn() -> std::result::Result<u64, String>,
) -> Result<u64> {
    if tokio::time::Instant::now() >= context.deadline {
        return Err("unavailable".into());
    }
    recheck()
}

fn create_private_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Setup from an exact /code-relative file map (hex bytes), as retained by a
/// signed filesystem patch. Paths and sizes were checked by the patch gate; the
/// manifest identity is re-checked here.
fn setup_from_files(files: &BTreeMap<String, String>, coglet: &str) -> Result<Value> {
    let manifest: Value = serde_json::from_slice(
        &hex::decode(files.get("manifest.json").ok_or("permission_denied")?)
            .map_err(|_| "invalid_argument".to_owned())?,
    )
    .map_err(|_| "invalid_argument".to_owned())?;
    if manifest["id"] != coglet {
        return Err("permission_denied".into());
    }
    let mut total = 0usize;
    let mut initial_files = serde_json::Map::new();
    for (path, bytes) in files {
        total = total
            .checked_add(bytes.len() / 2)
            .filter(|n| *n <= MAX_CODE_BYTES)
            .ok_or("resource_exhausted")?;
        initial_files.insert(format!("/code/{path}"), json!(bytes));
    }
    if !initial_files.contains_key("/code/bin/step.wasm")
        || !initial_files.contains_key("/code/build/provenance.cbor")
    {
        return Err("permission_denied".into());
    }
    Ok(json!({
        "manifest": manifest,
        "initial_files": initial_files,
        "initial_effect_ids": {"actions":[],"timers":[],"llm_requests":[]},
        "initial_llm_requests": [],
        "initial_inbox_wakes": [],
        "initial_timers": [],
        "initial_actions": []
    }))
}

fn setup_from_contents(contents: &VerifiedContents, coglet: &str) -> Result<Value> {
    let manifest: Value =
        serde_json::from_slice(contents.file("manifest.json").ok_or("permission_denied")?)
            .map_err(|_| "invalid_argument".to_owned())?;
    if manifest["id"] != coglet {
        return Err("permission_denied".into());
    }
    let mut initial_files = serde_json::Map::new();
    let mut total = 0usize;
    for (path, bytes) in contents.files() {
        if path.is_empty()
            || path.starts_with('/')
            || path
                .split('/')
                .any(|c| c.is_empty() || c == "." || c == "..")
        {
            return Err("permission_denied".into());
        }
        total = total
            .checked_add(bytes.len())
            .filter(|n| *n <= MAX_CODE_BYTES)
            .ok_or("resource_exhausted")?;
        initial_files.insert(format!("/code/{path}"), json!(hex::encode(bytes)));
    }
    if initial_files.get("/code/bin/step.wasm").is_none()
        || initial_files.get("/code/build/provenance.cbor").is_none()
    {
        return Err("permission_denied".into());
    }
    Ok(json!({
        "manifest": manifest,
        "initial_files": initial_files,
        "initial_effect_ids": {"actions":[],"timers":[],"llm_requests":[]},
        "initial_llm_requests": [],
        "initial_inbox_wakes": [],
        "initial_timers": [],
        "initial_actions": []
    }))
}

fn reply(request: &Value, result: Value) -> Value {
    json!({"type":"reply","correlation_id":request["correlation_id"],"result":result})
}
fn fail(request: &Value, code: &str) -> Value {
    json!({"type":"error","correlation_id":request["correlation_id"],
        "error":{"code":code,"message":code,"retryable":matches!(code,"unavailable"|"resource_exhausted")}})
}
fn transport(error: impl std::fmt::Display) -> TransportError {
    TransportError(error.to_string())
}
fn store_text(error: StoreError) -> String {
    store_code(&error).into()
}
fn store_code(error: &StoreError) -> &'static str {
    match error {
        StoreError::Conflict => "conflict",
        StoreError::Storage => "unavailable",
        StoreError::Authority(coglet_proto::authority::AuthorityError::PermissionDenied) => {
            "permission_denied"
        }
        StoreError::Authority(coglet_proto::authority::AuthorityError::Unauthenticated) => {
            "unauthenticated"
        }
        StoreError::Authority(coglet_proto::authority::AuthorityError::ResourceExhausted) => {
            "resource_exhausted"
        }
        StoreError::Authority(coglet_proto::authority::AuthorityError::InvalidArgument) => {
            "invalid_argument"
        }
        StoreError::Authority(coglet_proto::authority::AuthorityError::Storage) => "unavailable",
    }
}
fn validation_text(error: ValidationError) -> String {
    match error {
        ValidationError::Resource(_) => "resource_exhausted".into(),
        ValidationError::Unavailable(_) => "unavailable".into(),
        _ => "invalid_argument".into(),
    }
}
fn wire(error: impl std::fmt::Display) -> &'static str {
    match error.to_string().as_str() {
        "permission_denied" => "permission_denied",
        "unauthenticated" => "unauthenticated",
        "invalid_argument" => "invalid_argument",
        "conflict" => "conflict",
        "not_found" => "not_found",
        "resource_exhausted" => "resource_exhausted",
        "unavailable" | "authority storage unavailable" => "unavailable",
        // Internal errors carry a `code: detail` text; only the code is sent.
        other => match other.split_once(": ").map(|(code, _)| code) {
            Some("conflict") => "conflict",
            Some("permission_denied") => "permission_denied",
            Some("resource_exhausted") => "resource_exhausted",
            Some("invalid_argument") => "invalid_argument",
            Some("unauthenticated") => "unauthenticated",
            _ => "unavailable",
        },
    }
}

impl OperationHandler for DeviceHandler {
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
            if request["method"] == "manage.tail_log" {
                self.manage_tail(context, request, stream).await
            } else {
                self.receive_manage_patch(context, request, stream).await
            }
        })
    }

    fn handle<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(self.handle_lifecycle(context, request))
    }

    fn handle_git<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
        mut stream: GitStream<'a>,
    ) -> Pin<Box<dyn Future<Output = std::result::Result<Value, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            if request["method"] == "hub.git.fetch" {
                return self.fetch_snapshot(context, request, stream).await;
            }
            if request["method"] != "hub.git.push" {
                return Ok(fail(&request, "permission_denied"));
            }
            if let Err(code) = self.pinned_peer(&context) {
                return Ok(fail(&request, code));
            }
            let Some(coglet) = request["target"].as_str().map(str::to_owned) else {
                return Ok(fail(&request, "invalid_argument"));
            };
            let Ok(pin) = self.pin(&coglet) else {
                return Ok(fail(&request, "permission_denied"));
            };
            let metadata = match VerifiedRef::verify(
                &request["params"]["update"],
                RefKind::Hub,
                &self.inner.config.hub.to_string(),
                &coglet,
            ) {
                Ok(metadata) => metadata,
                Err(_) => return Ok(fail(&request, "permission_denied")),
            };
            let operation = match PushOperation::new(context.peer, &request) {
                Ok(operation) => operation,
                Err(error) => return Ok(fail(&request, store_code(&error))),
            };
            let handler = self.clone();
            let pre = metadata.clone();
            let op = operation.clone();
            let generation = pin.grant_generation;
            let request_for_pre = request.clone();
            let coglet_for_pre = coglet.clone();
            let precheck = tokio::task::spawn_blocking(move || {
                let scope = DeviceHandler::scope(&request_for_pre);
                let acceptance = Acceptance {
                    hub: handler.inner.config.hub,
                    coglet: coglet_for_pre,
                    kind: RefKind::Hub,
                    mode: Mode::Authoritative,
                    peer: handler.inner.config.hub,
                    scope: &scope,
                    grant_generation: generation,
                    delegation_generation: None,
                };
                handler
                    .inner
                    .store
                    .precheck_push(&pre, &acceptance, &op, handler.clock_fn())
                    .map_err(store_text)
            })
            .await
            .map_err(transport)?;
            if let Err(error) = precheck {
                return Ok(fail(&request, wire(&error)));
            }
            let sink = stream
                .receive_push(&metadata, &self.inner.config.quarantine)
                .await?;
            let envelope = sink
                .check_envelope(
                    &metadata,
                    request["params"]["sha256"].as_str().unwrap_or_default(),
                    Limits::default().objects,
                )
                .await
                .map_err(transport)?;
            let bundle = envelope
                .validate(&Validator::new(&self.inner.validator), Limits::default())
                .await
                .map_err(|e| transport(validation_text(e)))?;
            let handler = self.clone();
            let request_for_accept = request.clone();
            let target = coglet.clone();
            let receipt = tokio::task::spawn_blocking(move || {
                let scope = DeviceHandler::scope(&request_for_accept);
                let acceptance = Acceptance {
                    hub: handler.inner.config.hub,
                    coglet,
                    kind: RefKind::Hub,
                    mode: Mode::Authoritative,
                    peer: handler.inner.config.hub,
                    scope: &scope,
                    grant_generation: generation,
                    delegation_generation: None,
                };
                handler
                    .inner
                    .store
                    .accept_push_guarded(
                        bundle,
                        &acceptance,
                        &operation,
                        handler.clock_fn(),
                        || {
                            if let Some(setup) = handler
                                .original_setup(&acceptance.coglet)
                                .map_err(|_| StoreError::Storage)?
                            {
                                let service = handler
                                    .open_service(&acceptance.coglet, &setup)
                                    .map_err(|_| StoreError::Storage)?;
                                let mut locked = service.lock().map_err(|_| StoreError::Storage)?;
                                if locked.managed_push_conflicts(
                                    request_for_accept["correlation_id"].as_str().unwrap(),
                                    &handler
                                        .operation_intent(&request_for_accept)
                                        .map_err(|_| StoreError::Storage)?,
                                    &receipt_scope(&request_for_accept),
                                ) {
                                    return Err(StoreError::Conflict);
                                }
                                locked
                                    .fence_new_code(
                                        request_for_accept["correlation_id"].as_str().unwrap(),
                                    )
                                    .map_err(|_| StoreError::Storage)?;
                            }
                            Ok(())
                        },
                    )
                    .map_err(store_text)
            })
            .await
            .map_err(transport)?;
            let receipt = match receipt {
                Ok(receipt) => receipt,
                Err(error) => {
                    let handler = self.clone();
                    let coglet = target.clone();
                    // A failed SQL admission may have left a conservative WAL
                    // fence. Clear it only against SQL custody, never blindly.
                    tokio::task::spawn_blocking(move || handler.sync_code_fence(&coglet))
                        .await
                        .map_err(transport)?
                        .map_err(transport)?;
                    return Ok(fail(&request, wire(&error)));
                }
            };
            let driver = self.clone();
            let id = request["correlation_id"]
                .as_str()
                .ok_or_else(|| transport("invalid_argument"))?
                .to_owned();
            // Dropping the requester/waiter does not cancel durable work.
            if let Err(error) =
                tokio::spawn(async move { driver.finish_initial_pushes(&target, Some(&id)).await })
                    .await
                    .map_err(transport)?
            {
                // Admission is durable even when boundary authority is absent.
                eprintln!("cogletd initial-push remains queued: {error}");
            }
            let handler = self.clone();
            let lookup = request.clone();
            let terminal = tokio::task::spawn_blocking(move || {
                let target = lookup["target"].as_str().ok_or("invalid_argument")?;
                // Keep the initial-deploy path's admission response unchanged.
                if handler.original_setup(target)?.is_none() {
                    return Ok::<_, String>(None);
                }
                handler
                    .inner
                    .store
                    .push_receipt_for_scope(
                        handler.inner.config.hub,
                        target,
                        lookup["correlation_id"]
                            .as_str()
                            .ok_or("invalid_argument")?,
                        &Self::scope(&lookup),
                        generation,
                        handler.clock_fn(),
                    )
                    .map_err(store_text)
            })
            .await
            .map_err(transport)?;
            Ok(reply(&request, terminal.ok().flatten().unwrap_or(receipt)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::wire;

    #[test]
    fn wire_maps_detailed_internal_errors_to_their_code() {
        for (text, code) in [
            (
                "permission_denied: existing unmanaged WAL cannot be rebound",
                "permission_denied",
            ),
            (
                "resource_exhausted: lifecycle receipt ledger full",
                "resource_exhausted",
            ),
            ("conflict: operation intent differs", "conflict"),
            ("invalid_argument: detail", "invalid_argument"),
            ("unauthenticated: detail", "unauthenticated"),
            ("unavailable: lifecycle receipt missing", "unavailable"),
            ("permission_denied", "permission_denied"),
            // Unknown text and codes that are not followed by `: ` fail closed
            // to the retryable catch-all, never to a guessed code.
            ("WAL already owned: would block", "unavailable"),
            ("permission_denied_extra: detail", "unavailable"),
            ("conflicting journal publication", "unavailable"),
        ] {
            assert_eq!(wire(text), code, "{text}");
        }
    }
}
