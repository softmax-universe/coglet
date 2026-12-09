//! Authenticated router→device lifecycle. Authority and accepted refs are never
//! inferred from a remote proof. Boot admission precedes daemon readiness.
#[path = "device_adapters.rs"]
mod device_adapters;
#[cfg(all(test, feature = "native-engine"))]
#[path = "device_entry_authority_tests.rs"]
mod entry_authority_tests;
#[cfg(unix)]
#[path = "work_barrier_endpoint.rs"]
mod work_barrier_endpoint;
#[path = "work_retirement_device.rs"]
mod work_retirement_device;
use crate::output_lease::OutputGate;
use crate::policy_local::ProducerProfile;
use crate::{ContractProfile, DurableStore, Result, RuntimeService, digest, validate};
#[cfg(unix)]
pub use work_barrier_endpoint::{
    VerifiedWorkBarrier, WorkBarrierEndpoint, WorkBarrierProfile, WorkBarrierWorker,
};
pub use work_retirement_device::WorkRetirementAdmission;
#[cfg(all(unix, feature = "browser-provider-native"))]
#[path = "browser_provider_device.rs"]
mod browser_provider_device;
#[path = "browser_registration.rs"]
mod browser_registration;
use device_adapters::validate_adapters;
#[path = "code_recovery.rs"]
mod code_recovery;
#[cfg(unix)]
#[path = "gateway_readiness.rs"]
mod gateway_readiness;
#[path = "installed_patch_basis.rs"]
mod installed_patch_basis;
#[path = "manage_patch_receiver.rs"]
mod manage_patch_receiver;
pub use installed_patch_basis::{InstalledManifestAdmission, InstalledPatchBasis};
#[cfg(feature = "private-ownership-foundation")]
#[path = "private_publication.rs"]
mod private_publication;
#[cfg(all(test, feature = "private-ownership-foundation"))]
#[path = "private_publication_tests.rs"]
mod private_publication_tests;
#[cfg(feature = "private-ownership-foundation")]
#[path = "private_transfer.rs"]
mod private_transfer;
#[path = "producer_ops.rs"]
mod producer_ops;
#[cfg(unix)]
pub use gateway_readiness::{GatewayReadiness, ReadinessEndpoint, ReadinessProfile, ServingGuard};
#[cfg(feature = "private-ownership-foundation")]
pub use private_transfer::{PrivateExportPermit, PrivateState, PrivateStatus};
#[cfg(all(test, feature = "private-ownership-foundation"))]
#[path = "private_transfer_tests.rs"]
mod private_transfer_tests;
#[path = "receipt.rs"]
mod receipt;
#[cfg(test)]
#[path = "retired_custody_tests.rs"]
mod retired_custody_tests;
use coglet_proto::{
    authority::{
        Authority, Grant, Scope,
        accepted_refs::{AcceptedRefStore, StoreError},
        patches::{InstallPatch, PatchStore},
    },
    git_metadata::{RefKind, VerifiedRef},
    quarantine::BundleSink,
    transfer::DurableSink,
    transport::{OperationHandler, RequestContext, TransportError},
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
#[cfg(all(test, feature = "private-ownership-foundation"))]
#[path = "private_read_tests.rs"]
mod private_read_tests;

#[cfg(test)]
#[path = "managed_catalog_tests.rs"]
mod managed_catalog_tests;
#[cfg(test)]
#[path = "wal_handler_admission_tests.rs"]
mod wal_handler_admission_tests;

#[path = "receiver_action_authority.rs"]
mod receiver_action_authority;
#[path = "receiver_action_relay.rs"]
mod receiver_action_relay;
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

#[derive(Clone, Debug)]
pub struct TargetPin {
    /// Immutable trusted-local contract selection; never inferred from code or WAL.
    pub contract_profile: crate::ContractProfile,
    /// Reviewed local schema bytes, never capability advertisements.
    pub trusted_extension_catalog: Option<TrustedExtensionCatalogPin>,
    /// Ordered exact local artifacts for this same managed WAL; at most 16.
    pub trusted_extension_catalogs: Option<Vec<TrustedExtensionCatalogPin>>,
    pub gateway_origin: Option<crate::GatewayOriginPin>,
    pub manage: ManageLimits,
    pub grant_generation: u64,
    pub delegation_generation: u64,
    pub native_schedule: Option<Value>,
    /// Trusted-local receipt seam (no hub RPC): after a debug step leaves the
    /// target at a quiescent boundary, its complete trace archive is written
    /// here as `<sha256>.trace.json` (private dir, atomic, content-addressed).
    /// A committed step whose publication crashed or failed is republished from
    /// durable state on restart or the next request (original-ID retry), with no
    /// guest step or provider call.
    /// Absent by default: nothing is exported without operator configuration.
    pub trace_archive: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetPinFields {
    #[serde(default)]
    contract_profile: crate::ContractProfile,
    // The outer Option records field presence, including explicit null.
    #[serde(default, deserialize_with = "catalog_presence")]
    trusted_extension_catalog: Option<Option<TrustedExtensionCatalogPin>>,
    #[serde(default)]
    gateway_origin: Option<crate::GatewayOriginPin>,
    #[serde(default)]
    manage: ManageLimits,
    grant_generation: u64,
    delegation_generation: u64,
    #[serde(default)]
    native_schedule: Option<Value>,
    #[serde(default)]
    trace_archive: Option<PathBuf>,
    // Append after the original eight fields to retain legacy field ordinals.
    #[serde(default, deserialize_with = "catalog_set")]
    trusted_extension_catalogs: Option<Vec<TrustedExtensionCatalogPin>>,
}

// Retain the original positional layout without adding a plural slot. The
// operator's new catalog-set form is available only in closed JSON objects.
#[derive(Deserialize)]
#[serde(remote = "TargetPin")]
struct LegacyTargetPinFields {
    #[serde(default)]
    contract_profile: crate::ContractProfile,
    #[serde(default)]
    trusted_extension_catalog: Option<TrustedExtensionCatalogPin>,
    #[serde(skip)]
    trusted_extension_catalogs: Option<Vec<TrustedExtensionCatalogPin>>,
    #[serde(default)]
    gateway_origin: Option<crate::GatewayOriginPin>,
    #[serde(default)]
    manage: ManageLimits,
    grant_generation: u64,
    delegation_generation: u64,
    #[serde(default)]
    native_schedule: Option<Value>,
    #[serde(default)]
    trace_archive: Option<PathBuf>,
}

/// Closed operator-local record; the hash covers exact UTF-8 bytes.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustedExtensionCatalogPin {
    pub json: String,
    pub sha256: String,
    /// Optional explicit flat composition. Every artifact keeps its own exact
    /// authenticated operation pin. This installs schemas, never any grants.
    #[serde(default)]
    pub additional: Vec<TrustedExtensionCatalogPin>,
}

#[derive(Deserialize)]
#[serde(remote = "TrustedExtensionCatalogPin", deny_unknown_fields)]
struct ExactPinFields {
    json: String,
    sha256: String,
    #[serde(skip)]
    additional: Vec<TrustedExtensionCatalogPin>,
}

struct ExactPin(TrustedExtensionCatalogPin);
impl<'de> Deserialize<'de> for ExactPin {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        catalog_pin(d).map(Self)
    }
}

fn catalog_pin<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<TrustedExtensionCatalogPin, D::Error> {
    struct Object;
    impl<'de> serde::de::Visitor<'de> for Object {
        type Value = TrustedExtensionCatalogPin;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a catalog pin object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            ExactPinFields::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    d.deserialize_map(Object)
}

impl TargetPin {
    fn extension_catalog(&self) -> Result<crate::TrustedExtensionCatalog> {
        if let Some(pins) = &self.trusted_extension_catalogs {
            if self.trusted_extension_catalog.is_some()
                || pins.is_empty()
                || pins.len() > 16
                || pins.iter().any(|p| !p.additional.is_empty())
            {
                return Err("invalid managed trusted extension catalog set".into());
            }
            return crate::TrustedExtensionCatalog::compose(
                pins.iter()
                    .map(|pin| {
                        crate::TrustedExtensionCatalog::from_pinned_bytes_with_profile(
                            pin.json.as_bytes(),
                            &pin.sha256,
                            self.contract_profile,
                        )
                    })
                    .collect::<Result<Vec<_>>>()?,
            );
        }
        match &self.trusted_extension_catalog {
            Some(pin) => {
                if pin.additional.len() > 7
                    || pin.additional.iter().any(|p| !p.additional.is_empty())
                {
                    return Err(
                        "invalid_argument: catalog composition must be flat and bounded".into(),
                    );
                }
                let catalogs = std::iter::once(pin)
                    .chain(pin.additional.iter())
                    .map(|p| {
                        crate::TrustedExtensionCatalog::from_pinned_bytes_with_profile(
                            p.json.as_bytes(),
                            &p.sha256,
                            self.contract_profile,
                        )
                    })
                    .collect::<Result<Vec<_>>>()?;
                crate::TrustedExtensionCatalog::compose(catalogs)
            }
            None => Ok(crate::TrustedExtensionCatalog::without_artifact(
                self.contract_profile,
            )),
        }
    }
}

impl TargetPin {
    // compose canonicalizes unit order; managed source custody also binds the
    // operator's ordered pins. Exact bytes are authenticated by each digest.
    fn catalog_set_identity(&self) -> Value {
        self.trusted_extension_catalogs
            .as_ref()
            .map_or(Value::Null, |pins| {
                json!({"profile":self.contract_profile,
                "pins":pins.iter().map(|pin| &pin.sha256).collect::<Vec<_>>()})
            })
    }
}

impl<'de> Deserialize<'de> for TargetPin {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Object;
        impl<'de> serde::de::Visitor<'de> for Object {
            type Value = TargetPin;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a target pin object")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                seq: A,
            ) -> std::result::Result<TargetPin, A::Error> {
                LegacyTargetPinFields::deserialize(serde::de::value::SeqAccessDeserializer::new(
                    seq,
                ))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> std::result::Result<TargetPin, A::Error> {
                // No Value intermediary: the derived decoder retains duplicate
                // field detection and legacy string/byte/ordinal identifiers.
                let fields = TargetPinFields::deserialize(
                    serde::de::value::MapAccessDeserializer::new(map),
                )?;
                if fields.trusted_extension_catalog.is_some()
                    && fields.trusted_extension_catalogs.is_some()
                {
                    return Err(serde::de::Error::custom(
                        "singular and plural catalogs are mutually exclusive",
                    ));
                }
                Ok(TargetPin {
                    contract_profile: fields.contract_profile,
                    trusted_extension_catalog: fields.trusted_extension_catalog.flatten(),
                    trusted_extension_catalogs: fields.trusted_extension_catalogs,
                    gateway_origin: fields.gateway_origin,
                    manage: fields.manage,
                    grant_generation: fields.grant_generation,
                    delegation_generation: fields.delegation_generation,
                    native_schedule: fields.native_schedule,
                    trace_archive: fields.trace_archive,
                })
            }
        }
        d.deserialize_struct(
            "TargetPin",
            &[
                "contract_profile",
                "trusted_extension_catalog",
                "gateway_origin",
                "manage",
                "grant_generation",
                "delegation_generation",
                "native_schedule",
                "trace_archive",
            ],
            Object,
        )
    }
}

fn catalog_presence<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Option<TrustedExtensionCatalogPin>>, D::Error> {
    Option::deserialize(d).map(Some)
}

fn catalog_set<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Vec<TrustedExtensionCatalogPin>>, D::Error> {
    let pins = Vec::<ExactPin>::deserialize(deserializer)?;
    if pins.is_empty() || pins.len() > 16 {
        return Err(serde::de::Error::custom(
            "catalog set must contain 1..=16 pins",
        ));
    }
    Ok(Some(pins.into_iter().map(|p| p.0).collect()))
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
    /// Explicit owner-bound trusted-local policy, only honored by
    /// `DeviceHandler::new_with_adapters` with a nonempty adapter list.
    #[serde(default)]
    pub grants: Option<Value>,
}

#[cfg(feature = "native-engine")]
#[path = "receiver_database.rs"]
mod receiver_database;
#[cfg(feature = "native-engine")]
pub use receiver_database::ReceiverDatabase;

struct Inner {
    offline_recovery: bool,
    config: DeviceConfig,
    authority: Authority,
    store: AcceptedRefStore,
    patches: PatchStore,
    validator: PathBuf,
    clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    services: Mutex<BTreeMap<String, Arc<Mutex<RuntimeService>>>>,
    entry_authorities: BTreeMap<String, Arc<dyn crate::RuntimeEntryAuthority>>,
    #[cfg(feature = "native-engine")]
    databases: BTreeMap<String, ReceiverDatabase>,
    /// Explicit finite same-host browser selection. Metadata, not a grant.
    /// No default, serialized config, remote mutation or replacement operation.
    browser_clock_origins: Mutex<BTreeMap<String, browser_registration::BrowserClockOrigin>>,
    /// Optional exact browser composition. Defer its consumer listener until
    /// authorized shared-epoch start; legacy constructors remain unchanged.
    browser_clock_binding: Option<crate::browser_work::BrowserBinding>,
    // Reserved before recovery: this speech source has no hidden socket pump.
    browser_original_owner: Option<String>,
    receiver_drains: BTreeMap<String, Arc<tokio::sync::Mutex<()>>>,
    patch_recovery: BTreeMap<String, Arc<tokio::sync::Notify>>,
    adapters: BTreeMap<String, (AdapterConfig, crate::SurfaceBinding)>,
    adapter_started: Mutex<BTreeSet<String>>,
    /// Per-target output gates; empty without a producer profile. Every gate is
    /// created CLOSED here, before any adapter listener exists.
    gates: BTreeMap<String, Arc<OutputGate>>,
    /// ADR-0038 per-target short publication fences (process-local; the WAL
    /// binding is the authority, this only orders in-flight publications).
    #[cfg(feature = "private-ownership-foundation")]
    private_fences: BTreeMap<String, Arc<tokio::sync::RwLock<()>>>,
    /// Active private transport publications per target (cancel + drain).
    #[cfg(feature = "private-ownership-foundation")]
    private_publications: private_publication::Registries,
    /// Reads awaiting their transport publication hook (bounded, expiring).
    #[cfg(feature = "private-ownership-foundation")]
    private_pending_reads: Mutex<BTreeMap<String, private_publication::PendingRead>>,
    #[cfg(feature = "private-ownership-foundation")]
    receiver_publication_authority:
        std::sync::OnceLock<Arc<dyn crate::ReceiverPublicationAuthority>>,
    /// Minted fresh per process; never persisted. Leases bind to it.
    daemon_instance: String,
    /// Targets whose emergency obligation THIS process retained.
    retained_here: Mutex<BTreeSet<String>>,
    producer_started: AtomicBool,
    /// Epoch of the currently serving authenticated hub connection, if any.
    /// Never persisted; see `gateway_readiness`.
    #[cfg(unix)]
    serving: Mutex<Option<gateway_readiness::ServingSession>>,
    /// ADR-0045 runtime-local presence tracker learned from the configured hub.
    presence: Mutex<crate::presence::PresenceTracker>,
    /// Per target: the debug step whose trace receipt this process has
    /// verified/published. Serializes receipt publication; never persisted (a
    /// restart re-verifies from the durable committed boundary).
    #[cfg(feature = "native-engine")]
    trace_published: Mutex<BTreeMap<String, (Value, u64)>>,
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

/// Session handler for filesystem patches, log tails and lifecycle controls.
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
        Self::new_with_adapters(config, authority, validator, clock, Vec::new())
    }

    /// Trusted-local recovery admission with identical pins, but no background
    /// receiver/patch recovery. The caller must not serve or start this handler.
    pub fn new_for_work_recovery(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Result<Self> {
        Self::new_with_adapters_inner(
            config,
            authority,
            validator,
            clock,
            Vec::new(),
            None,
            None,
            true,
        )
    }

    /// Finite trusted-local composition. Validate the entire set and its
    /// installed policy before recovery tasks or listeners can expose work.
    pub fn new_with_adapters(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
    ) -> Result<Self> {
        Self::new_with_adapters_inner(
            config, authority, validator, clock, adapters, None, None, false,
        )
    }

    /// Trusted startup composition. Providers exist before any recovery task can
    /// open a receiver; they never provision grants or reopen a second WAL.
    /// The composition owns these targets' surface pumps; no hidden adapter is started.
    #[cfg(feature = "native-engine")]
    pub fn new_with_entry_authorities(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
        providers: BTreeMap<String, Arc<dyn crate::RuntimeEntryAuthority>>,
    ) -> Result<Self> {
        let adapters = validate_adapters(&config, adapters)?;
        Self::new_with_validated_adapters(
            config, authority, validator, clock, adapters, None, None, false, providers,
        )
    }

    fn bind_installed_entry(&self, coglet: &str, service: &mut RuntimeService) -> Result<()> {
        if let Some(provider) = self.inner.entry_authorities.get(coglet) {
            #[cfg(feature = "native-engine")]
            service.bind_entry_authority(provider.clone())?;
            #[cfg(not(feature = "native-engine"))]
            {
                let _ = (provider, service);
                return Err("native entry unavailable".into());
            }
        }
        Ok(())
    }

    /// Explicit finite browser composition, not activation/enrollment. The exact
    /// consumer's listener must not establish an independent epoch at install,
    /// before its selected origin can be authenticated. Its actual browser
    /// stream belongs to the explicit installed host attachment, not a hidden
    /// background socket pump. No target auto-starts.
    pub fn new_with_browser_work_adapters(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
        binding: crate::browser_work::BrowserBinding,
    ) -> Result<Self> {
        if !binding.valid()
            || !config.targets.contains_key(&binding.browser_executor)
            || !adapters
                .iter()
                .any(|a| a.coglet == binding.browser_executor)
        {
            return Err("invalid_argument: exact browser consumer adapter required".into());
        }
        Self::new_with_adapters_inner(
            config,
            authority,
            validator,
            clock,
            adapters,
            Some(binding),
            None,
            false,
        )
    }

    /// Child-owned original speech composition. Reserves the exact origin BEFORE
    /// recovery can launch any listener. Uses the normal path/binding/UID/grant
    /// validation; unlike the test-only embedded constructor it skips no checks.
    /// Supplies no start, enrollment, private execution or disclosure authority.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_browser_original_adapters(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
        binding: crate::browser_work::BrowserBinding,
        origin: String,
    ) -> Result<Self> {
        if !binding.valid()
            || origin == binding.browser_executor
            || !config.targets.contains_key(&origin)
            || !config.targets.contains_key(&binding.browser_executor)
            || !adapters.iter().any(|a| a.coglet == origin)
            || !adapters
                .iter()
                .any(|a| a.coglet == binding.browser_executor)
        {
            return Err("invalid_argument: exact original browser pair required".into());
        }
        Self::new_with_adapters_inner(
            config,
            authority,
            validator,
            clock,
            adapters,
            Some(binding),
            Some(origin),
            false,
        )
    }

    #[allow(clippy::too_many_arguments)] // one constructor validates normal and offline pins identically
    fn new_with_adapters_inner(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
        browser_clock_binding: Option<crate::browser_work::BrowserBinding>,
        browser_original_owner: Option<String>,
        offline_recovery: bool,
    ) -> Result<Self> {
        let adapters = validate_adapters(&config, adapters)?;
        Self::new_with_validated_adapters(
            config,
            authority,
            validator,
            clock,
            adapters,
            browser_clock_binding,
            browser_original_owner,
            offline_recovery,
            BTreeMap::new(),
        )
    }

    // In-process peer fixtures never bind adapter sockets. Keep their per-target
    // native grants without qualifying filesystem path/listener admission.
    #[cfg(all(
        any(test, feature = "browser-installed-router-tests"),
        unix,
        feature = "native-engine",
        feature = "browser-provider-native"
    ))]
    #[doc(hidden)]
    pub fn embedded_browser_peer_fixture(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
        browser_clock_binding: Option<crate::browser_work::BrowserBinding>,
    ) -> Result<Self> {
        let mut bindings = BTreeMap::new();
        for a in adapters {
            let binding = crate::SurfaceBinding::from_config(
                &std::fs::read(&a.binding).map_err(|_| "fixture binding")?,
            )?;
            if !config.targets.contains_key(&a.coglet)
                || a.grants.as_ref().is_none_or(|g| g["coglet"] != a.coglet)
                || binding
                    != crate::SurfaceBinding::new(binding.surface().into(), vec![a.coglet.clone()])?
                || bindings.insert(a.coglet.clone(), (a, binding)).is_some()
            {
                return Err("invalid embedded fixture binding/grant".into());
            }
        }
        let handler = Self::new_with_validated_adapters(
            config,
            authority,
            validator,
            clock,
            bindings,
            browser_clock_binding,
            None,
            false,
            BTreeMap::new(),
        )?;
        // Reserve the fixture-owned adapters before signed install can launch a
        // socket pump. The embedded SurfaceSessions below are their sole owners.
        handler
            .inner
            .adapter_started
            .lock()
            .map_err(|_| "fixture lock")?
            .extend(
                handler
                    .inner
                    .adapters
                    .keys()
                    .filter(|target| {
                        // The selected installed browser path already suppresses its
                        // hidden pump and must still burn its real stream claim once.
                        handler
                            .inner
                            .browser_clock_binding
                            .as_ref()
                            .is_none_or(|binding| binding.browser_executor != **target)
                    })
                    .cloned(),
            );
        Ok(handler)
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_validated_adapters(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: BTreeMap<String, (AdapterConfig, crate::SurfaceBinding)>,
        browser_clock_binding: Option<crate::browser_work::BrowserBinding>,
        browser_original_owner: Option<String>,
        offline_recovery: bool,
        entry_authorities: BTreeMap<String, Arc<dyn crate::RuntimeEntryAuthority>>,
    ) -> Result<Self> {
        if entry_authorities
            .keys()
            .any(|id| !config.targets.contains_key(id))
            || (!cfg!(feature = "native-engine") && !entry_authorities.is_empty())
        {
            return Err("invalid installed entry authority selection".into());
        }
        if let Some(binding) = &browser_clock_binding
            && adapters
                .get(&binding.browser_executor)
                .is_none_or(|(_, b)| b.surface() != binding.browser_adapter)
        {
            return Err("permission_denied: browser adapter startup identity mismatch".into());
        }
        if config.hub == config.device {
            return Err("hub and device pins must differ".into());
        }
        if !config.catalog.is_array() || !config.grants.is_object() {
            return Err("catalog must be an array and grants an object".into());
        }
        for target in config.targets.values() {
            if target
                .gateway_origin
                .as_ref()
                .is_some_and(|origin| origin.contract_profile != target.contract_profile)
            {
                return Err("gateway origin target contract profile mismatch".into());
            }
            target.extension_catalog()?;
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
        let presence = crate::presence::PresenceTracker::new(
            format!("hub:{}", config.hub),
            config.targets.keys().cloned(),
        );
        let handler = Self {
            inner: Arc::new(Inner {
                offline_recovery,
                #[cfg(feature = "private-ownership-foundation")]
                private_fences: private_transfer::new_fences(&config.targets),
                #[cfg(feature = "private-ownership-foundation")]
                private_publications: private_publication::new_registries(&config.targets),
                #[cfg(feature = "private-ownership-foundation")]
                private_pending_reads: Mutex::new(BTreeMap::new()),
                #[cfg(feature = "private-ownership-foundation")]
                receiver_publication_authority: std::sync::OnceLock::new(),
                config,
                adapters,
                receiver_drains,
                patch_recovery,
                authority,
                store,
                patches,
                validator: validator.as_ref().to_owned(),
                clock,
                services: Mutex::new(BTreeMap::new()),
                entry_authorities,
                #[cfg(feature = "native-engine")]
                databases: BTreeMap::new(),
                browser_clock_origins: Mutex::new(BTreeMap::new()),
                browser_clock_binding,
                browser_original_owner,
                adapter_started: Mutex::new(BTreeSet::new()),
                gates,
                daemon_instance,
                retained_here: Mutex::new(BTreeSet::new()),
                producer_started: AtomicBool::new(false),
                #[cfg(unix)]
                serving: Mutex::new(None),
                presence: Mutex::new(presence),
                #[cfg(feature = "native-engine")]
                trace_published: Mutex::new(BTreeMap::new()),
            }),
        };
        // Must precede every recovery task and endpoint/guest admission. No old
        // queued transfer is executed using a new manage delegation.
        for target in handler.inner.config.targets.keys() {
            handler
                .inner
                .store
                .require_settled(handler.inner.config.hub, target)
                .map_err(|_| "unresolved or corrupt retired operation custody".to_owned())?;
        }
        // Validate local origin/schedule policy before recovery tasks can admit
        // work. A configured policy is not evidence of installed-target readiness.
        for target in handler.inner.config.targets.keys() {
            handler.gateway_policy(target)?;
        }
        // Nonmutating admission of EVERY original policy precedes any recovery
        // driver. A bad later target cannot leave an earlier target executing.
        if !handler.inner.adapters.is_empty() {
            for target in handler.inner.config.targets.keys() {
                let path = handler.wal(target);
                if path.try_exists().map_err(|e| e.to_string())? {
                    let store = DurableStore::open_pending(&path, false)?;
                    let state = store.state().ok_or("incomplete original WAL")?;
                    handler.verify_install_identity(target, &state["managed"]["identity"])?;
                }
            }
        }
        if !offline_recovery {
            handler.resume_manage_patches()?;
            handler.resume_receiver()?;
        }
        Ok(handler)
    }

    fn effective_grants(&self, target: &str) -> Result<&Value> {
        let grants = self
            .inner
            .adapters
            .get(target)
            .and_then(|(adapter, _)| adapter.grants.as_ref())
            .unwrap_or(&self.inner.config.grants);
        if grants["coglet"] != target {
            return Err("permission_denied".into());
        }
        Ok(grants)
    }

    pub fn config(&self) -> &DeviceConfig {
        &self.inner.config
    }

    pub fn presence_snapshot(&self) -> Option<crate::presence::PresenceSnapshot> {
        self.inner
            .presence
            .lock()
            .ok()
            .and_then(|p| p.snapshot().cloned())
    }

    pub fn should_forward_to_router(&self, sender: &str, target: &str) -> bool {
        self.inner
            .presence
            .lock()
            .map_or(true, |p| p.should_forward_to_router(sender, target))
    }

    pub fn received_check_ins(&self) -> Vec<crate::presence::DeliveredCheckIn> {
        self.inner
            .presence
            .lock()
            .map(|p| p.check_ins().to_vec())
            .unwrap_or_default()
    }

    pub fn received_presence_requests(&self) -> Vec<crate::presence::ForwardedPresenceRequest> {
        self.inner
            .presence
            .lock()
            .map(|p| p.forwarded_requests().to_vec())
            .unwrap_or_default()
    }

    pub fn build_presence_request(
        &self,
        hosted_coglet: &str,
        urgency: &str,
        reason: &str,
        correlation_id: &str,
        timeout_ms: u64,
        ticket: Option<&str>,
    ) -> Result<Value> {
        self.inner
            .presence
            .lock()
            .map_err(|_| "unavailable".to_owned())?
            .build_stamped_request(
                hosted_coglet,
                urgency,
                reason,
                correlation_id,
                timeout_ms,
                ticket,
            )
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
                let status = locked.managed_status();
                let running = status["state"] == "running";
                let faulted = status["state"] == "faulted";
                drop(locked);
                Ok(Some((service, running, faulted)))
            })
            .await
            .map_err(|_| "recovery task failed")??;
            let Some((service, running, faulted)) = opened else {
                continue;
            };
            // A previous refusal remains fenced on every subsequent restart.
            // Adapter construction samples/retains time; it is not recovery
            // authority and must not replace a lost epoch for a faulted WAL.
            if faulted {
                continue;
            }
            if running {
                let verified = self.recover_setup(coglet).await;
                let handler = self.clone();
                let target = coglet.clone();
                let admitted = tokio::task::spawn_blocking(move || -> Result<bool> {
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
                        handler.admit_target_manifest(&target, &setup)?;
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
                                // Restart may only reuse a retained epoch. Never
                                // infer time for an already-running legacy WAL,
                                // even if no adapter dispatch was prepared.
                                if handler.inner.config.profile.is_some() {
                                    locked.policy_clock_mapping()?;
                                }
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
                        return Ok(false);
                    }
                    Ok(true)
                })
                .await
                .map_err(|_| "recovery task failed")??;
                if !admitted {
                    // In particular, an adapter listener must not manufacture
                    // a new epoch after running recovery refused continuity.
                    continue;
                }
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
        setup_from_contents(
            bundle.contents(),
            coglet,
            self.pin(coglet)?.contract_profile,
        )
    }

    #[cfg(test)]
    fn peek_identity(&self, coglet: &str) -> Result<Value> {
        // Recovery installs the sole service while retaining the original WAL
        // lock. Identity inspection must not do a separate repair/open cycle.
        if self.original_setup(coglet)?.is_none() {
            return Err("not_installed".into());
        }
        self.share_service(coglet)
            .ok_or("unavailable")?
            .lock()
            .map_err(|_| "unavailable".to_owned())?
            .managed_identity()
            .cloned()
            .ok_or_else(|| "permission_denied".into())
    }

    fn verify_install_identity(&self, target: &str, identity: &Value) -> Result<()> {
        if identity["config"]["trusted_extension_catalogs"]
            != self.pin(target)?.catalog_set_identity()
        {
            return Err("installed target catalog set mismatch".into());
        }
        if !self.inner.adapters.is_empty()
            && identity["config"]["grants"] != *self.effective_grants(target)?
        {
            return Err("installed target grants mismatch".into());
        }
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
        let target = coglet.to_owned();
        let recovered = tokio::task::spawn_blocking(move || -> Result<_> {
            let Some(root) = handler.original_setup(&target)? else {
                return Ok(None);
            };
            let service = handler.open_service(&target, &root)?;
            let locked = service.lock().map_err(|_| "unavailable")?;
            Ok(Some((
                locked.managed_code_history()?,
                locked
                    .managed_code_ref()
                    .cloned()
                    .ok_or("missing code reference")?,
            )))
        })
        .await
        .map_err(|_| "unavailable")??;
        let Some((history, active)) = recovered else {
            return Ok(None);
        };
        let setup = self.authenticate_code_history(coglet, &history).await?;
        let identity = history["identity"].clone();
        let service = self.share_service(coglet).ok_or("unavailable")?;
        let checked = setup.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let locked = service.lock().map_err(|_| "unavailable")?;
            if locked.managed_code_history()? != history {
                return Err("installed code changed during recovery validation".into());
            }
            locked.managed_verify_code(&checked)
        })
        .await
        .map_err(|_| "unavailable")??;
        Ok(Some((identity, setup, active)))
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
        self.admit_target_manifest(coglet, setup)?;
        let catalog = pin.extension_catalog()?;
        if setup["manifest"]["id"] != coglet || self.effective_grants(coglet)?["coglet"] != coglet {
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
                "grants": self.effective_grants(coglet)?,
                "wasm_sha256": digest(&wasm)
            }
        });
        if pin.trusted_extension_catalogs.is_some() {
            identity["config"]["trusted_extension_catalogs"] = pin.catalog_set_identity();
        }
        let mut code_scope = json!({"actor":patch.actor,"method":"manage.patch"});
        if let Some(ticket) = &patch.ticket {
            code_scope["ticket"] = json!(ticket);
        }
        identity["policy_admission"] = json!({"router":router,
            "code":{"signed_ref":null,"patch":patch.signed,"operation_id":patch.operation_id,
                "intent":patch.intent,"scope":code_scope},
            "install":{"operation_id":operation_id,
                "intent":self.operation_intent(request)?,"scope":receipt_scope(request)}});
        let receipt = {
            let mut services = self.inner.services.lock().map_err(|_| "unavailable")?;
            if let Some(service) = services.get(coglet) {
                let mut locked = service.lock().map_err(|_| "unavailable")?;
                self.check_gateway_policy(coglet, &locked)?;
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
                let scope = receipt_scope(request);
                let mut opened = if path.is_file() {
                    // Inspect and preserve the original install context without
                    // publishing/repairing a cold service before retry admission.
                    let store = DurableStore::open_pending(&path, false)?;
                    let state = store.state().ok_or("incomplete original WAL")?;
                    self.verify_install_identity(coglet, &state["managed"]["identity"])?;
                    self.check_setup_profile(coglet, state)?;
                    if let Some(original) = state["managed"]["identity"].get("policy_admission") {
                        identity["policy_admission"] = original.clone();
                    } else {
                        identity.as_object_mut().unwrap().remove("policy_admission");
                    }
                    RuntimeService::from_pending_store(
                        &path,
                        store,
                        setup,
                        QUEUE,
                        catalog,
                        self.gateway_policy(coglet)?,
                        Some((&identity, operation_id, &scope)),
                        gate,
                    )?
                } else {
                    RuntimeService::open_for_install_with_catalog(
                        &path,
                        setup,
                        QUEUE,
                        catalog,
                        (&identity, operation_id, &scope),
                        self.gateway_policy(coglet)?,
                        gate,
                    )?
                };
                self.bind_installed_entry(coglet, &mut opened)?;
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

    #[cfg(all(test, feature = "native-engine"))]
    pub(crate) fn test_apply_start(
        &self,
        target: &str,
        request: &Value,
        setup: &Value,
        service: Arc<Mutex<RuntimeService>>,
    ) -> Result<Value> {
        self.inner
            .services
            .lock()
            .unwrap()
            .insert(target.into(), service);
        self.apply_start(target, request, setup, &json!({}), &|| Ok(100))
    }

    fn apply_start(
        &self,
        coglet: &str,
        request: &Value,
        setup: &Value,
        proof: &Value,
        gate: Gate<'_>,
    ) -> Result<Value> {
        if setup["manifest"]["version"] == "1.1" {
            return Err("permission_denied".into());
        }
        self.admit_target_manifest(coglet, setup)?;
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
        // Resolve retained operation identity before native initialization can
        // refuse a concurrent detached guest with a transient busy error.
        if let Some(receipt) = locked.managed_start_receipt(id, &intent, &receipt_scope(request))? {
            return Ok(receipt);
        }
        locked.managed_verify_code(setup)?;
        self.enable_native(coglet, &mut locked)?;
        // Engine initialization can outlive both windows. Clock retention is a
        // durable administrative write too, not an authority-free observation.
        self.require_kill_clear()?;
        gate()?;
        let browser_epoch = self
            .inner
            .browser_clock_origins
            .lock()
            .map_err(|_| "unavailable")?
            .get(coglet)
            .map(|p| p.epoch.clone());
        if let Some(epoch) = browser_epoch {
            locked.start_in_browser_clock_epoch(&epoch)?;
        } else if self.inner.config.profile.is_some() {
            // Authorized fresh start, before running state/receipt or output
            // eligibility: retain the native epoch even for an idle coglet.
            // Health observation itself must remain lookup-only. Existing
            // mappings are reused; prepared legacy dispatches still refuse.
            locked.supervised_start_now()?;
        }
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
        // Fresh authorized recovery may be the first permitted listener launch
        // in this daemon. Never construct it while holding the service mutex.
        drop(locked);
        self.start_adapter(coglet);
        Ok(receipt)
    }

    fn check_setup_profile(&self, coglet: &str, setup: &Value) -> Result<()> {
        if ContractProfile::from_setup(setup)? != self.pin(coglet)?.contract_profile {
            return Err("installed target contract profile mismatch".into());
        }
        Ok(())
    }

    fn admit_target_manifest(&self, coglet: &str, setup: &Value) -> Result<()> {
        self.check_setup_profile(coglet, setup)?;
        self.admit_configured_manifest(coglet, &setup["manifest"])
            .map_err(|error| match error {
                crate::admission::ManifestAdmissionError::PermissionDenied(_) => {
                    "permission_denied".into()
                }
                crate::admission::ManifestAdmissionError::Invalid(reason) => reason,
            })
    }

    fn admit_configured_manifest(
        &self,
        coglet: &str,
        manifest: &Value,
    ) -> std::result::Result<(), crate::admission::ManifestAdmissionError> {
        let grants = self.effective_grants(coglet)?;
        let profile = self.pin(coglet)?.contract_profile;
        #[cfg(feature = "native-engine")]
        if let Some(database) = self.inner.databases.get(coglet) {
            database.validate(manifest, grants, profile)?;
            return crate::admission::admit_manifest_permissions(
                manifest,
                &self.inner.config.catalog,
                grants,
                profile,
            );
        }
        crate::admission::admit_manifest_typed(
            manifest,
            &self.inner.config.catalog,
            grants,
            profile,
        )
    }

    fn open_service(&self, coglet: &str, setup: &Value) -> Result<Arc<Mutex<RuntimeService>>> {
        self.check_setup_profile(coglet, setup)?;
        let catalog = self.pin(coglet)?.extension_catalog()?;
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
            let locked = existing.lock().map_err(|_| "unavailable")?;
            self.check_gateway_policy(coglet, &locked)?;
            return Ok(existing.clone());
        }
        let mut opened = RuntimeService::open_with_catalog_and_gateway_origin(
            &path,
            setup,
            QUEUE,
            catalog,
            self.gateway_policy(coglet)?,
        )?;
        self.bind_installed_entry(coglet, &mut opened)?;
        let shared = Arc::new(Mutex::new(opened));
        services.insert(coglet.to_owned(), shared.clone());
        Ok(shared)
    }

    fn gateway_policy(&self, coglet: &str) -> Result<Option<crate::GatewayOriginPin>> {
        let target = self.pin(coglet)?;
        if let Some(pin) = &target.gateway_origin {
            if pin.contract_profile != target.contract_profile {
                return Err("gateway origin target contract profile mismatch".into());
            }
            if !cfg!(feature = "native-engine") {
                return Err("gateway origin requires native-engine support".into());
            }
            let schedule = target
                .native_schedule
                .as_ref()
                .ok_or("gateway origin requires native schedule")?;
            #[cfg(feature = "native-engine")]
            let _: crate::NativeSchedule = serde_json::from_value(schedule.clone())
                .map_err(|e| format!("gateway origin invalid native schedule: {e}"))?;
            if pin.coglet != coglet || schedule["trace_id"] != pin.trace_id {
                return Err("gateway origin configured target/schedule mismatch".into());
            }
        }
        Ok(target.gateway_origin.clone())
    }

    fn check_gateway_policy(&self, coglet: &str, service: &RuntimeService) -> Result<()> {
        if service.contract_profile() != self.pin(coglet)?.contract_profile {
            return Err("cached target contract profile mismatch".into());
        }
        if self.gateway_policy(coglet)?.as_ref() != service.gateway_origin() {
            return Err("gateway origin cached policy mismatch".into());
        }
        Ok(())
    }

    fn operation_intent(&self, request: &Value) -> Result<String> {
        Ok(digest(&crate::cbor(&json!({
            "peer":self.inner.config.hub.to_string(),
            "method":request["method"], "target":request["target"],
            "params":request["params"], "context":request["context"]
        }))?))
    }

    fn enable_native(&self, coglet: &str, service: &mut RuntimeService) -> Result<()> {
        #[cfg(feature = "native-engine")]
        if self.inner.databases.contains_key(coglet) {
            return Err("database targets require DatabaseStep execution".into());
        }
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

    fn apply_status(
        &self,
        coglet: &str,
        context: &RequestContext,
        request: &Value,
        gate: Gate<'_>,
    ) -> Result<Value> {
        #[cfg(not(feature = "private-ownership-foundation"))]
        let _ = (context, request);
        // Status reads the original private setup/WAL like stop; it never needs
        // the newest pushed (or retained-bundle) bytes.
        let service = match (self.share_service(coglet), self.original_setup(coglet)?) {
            (Some(service), _) => service,
            (None, Some(setup)) => self.open_service(coglet, &setup)?,
            (None, None) => {
                let status = json!({"state":"stopped","live_tree":Value::Null,"generation":Value::Null,"step":0,"pending":0,"error":Value::Null});
                validate("hub-status", &status)?;
                #[cfg(feature = "private-ownership-foundation")]
                self.capture_private_read(
                    context,
                    request,
                    &Self::scope(request).actor,
                    Self::scope(request).ticket.as_deref(),
                    &status,
                    (private_publication::PrivateSelector::Status, Vec::new()),
                )?;
                return Ok(status);
            }
        };
        let locked = service.lock().map_err(|_| "unavailable".to_owned())?;
        gate()?;
        if locked.managed_identity().is_none() {
            return Err("permission_denied".into());
        }
        let status = locked.managed_status();
        #[cfg(feature = "private-ownership-foundation")]
        {
            let scope = Self::scope(request);
            let stamps = locked.private_status_gate(&scope.actor)?;
            self.capture_private_read(
                context,
                request,
                &scope.actor,
                scope.ticket.as_deref(),
                &status,
                (private_publication::PrivateSelector::Status, stamps),
            )?;
        }
        validate("hub-status", &status)?;
        Ok(status)
    }

    /// Original private setup (never the newest pushed ref). Blocking I/O.
    fn original_setup(&self, coglet: &str) -> Result<Option<Value>> {
        let mut services = self
            .inner
            .services
            .lock()
            .map_err(|_| "unavailable".to_owned())?;
        if let Some(service) = services.get(coglet).cloned() {
            drop(services);
            let locked = service.lock().map_err(|_| "unavailable".to_owned())?;
            self.check_gateway_policy(coglet, &locked)?;
            let setup = locked.managed_setup().clone();
            self.check_setup_profile(coglet, &setup)?;
            return Ok(Some(setup));
        }
        let path = self.wal(coglet);
        if !path.is_file() {
            return Ok(None);
        }
        let store = DurableStore::open_pending(&path, false)?;
        let state = store.state().ok_or("incomplete original WAL")?;
        if !state["managed"].is_object() {
            return Err("permission_denied: WAL is unmanaged".into());
        }
        // Router/target authentication is part of pending admission, not a
        // later recover_running check after repair and cache publication.
        self.verify_install_identity(coglet, &state["managed"]["identity"])?;
        self.check_setup_profile(coglet, state)?;
        let setup = state
            .pointer("/completed_segments/0/initial_setup")
            .or_else(|| state.pointer("/runtime/initial_setup"))
            .cloned()
            .ok_or("unavailable")?;
        self.check_setup_profile(coglet, &setup)?;
        let mut opened = RuntimeService::from_pending_store(
            &path,
            store,
            &setup,
            QUEUE,
            self.pin(coglet)?.extension_catalog()?,
            self.gateway_policy(coglet)?,
            None,
            &|| Ok(0),
        )?;
        self.bind_installed_entry(coglet, &mut opened)?;
        services.insert(coglet.to_owned(), Arc::new(Mutex::new(opened)));
        Ok(Some(setup))
    }

    fn start_adapter(&self, coglet: &str) {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
        {
            let selected = self.inner.adapters.get(coglet);
            let Some(adapter) =
                selected
                    .map(|(adapter, _)| adapter)
                    .or(self.inner.config.adapter.as_ref())
            else {
                return;
            };
            if adapter.coglet != coglet {
                return;
            }
            // The finite installed browser owner must retain the ACTUAL session
            // for the Store's per-effect and receiver-ack joins. Never launch a
            // second hidden browser pump/independent session for this opt-in.
            if self
                .inner
                .browser_clock_binding
                .as_ref()
                .is_some_and(|b| b.browser_executor == coglet)
                || self.inner.browser_original_owner.as_deref() == Some(coglet)
                || self.inner.entry_authorities.contains_key(coglet)
            {
                return;
            }
            // With a producer profile an ungated adapter would bypass output
            // custody: refuse to start it rather than expose it.
            let gate = self.inner.gates.get(coglet).cloned();
            if self.inner.config.profile.is_some() && gate.is_none() {
                eprintln!("cogletd adapter listener: no output gate for target; not started");
                return;
            }
            let Ok(mut started) = self.inner.adapter_started.lock() else {
                return;
            };
            if !started.insert(coglet.to_owned()) {
                return;
            }
            let Some(service) = self.share_service(coglet) else {
                started.remove(coglet);
                return;
            };
            // Explicit browser streams return above. Their signed managed state
            // and exact common epoch are checked by attach_browser_work_stream.
            // Every launch path (including identical install receipt replay)
            // obeys the durable recovery fence. Listener construction can
            // retain a missing clock, but cannot authorize fault recovery.
            if service
                .lock()
                .map(|locked| locked.managed_status()["state"] == "faulted")
                .unwrap_or(true)
            {
                started.remove(coglet);
                return;
            }
            let binding = selected.map(|(_, binding)| binding.clone());
            let adapter = adapter.clone();
            let _ = std::thread::Builder::new()
                .name("cogletd-adapter".into())
                .spawn(move || {
                    if let Err(error) = bind_adapter(adapter, binding, service, gate) {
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
        if matches!(
            method,
            "presence.changed" | "presence.check_in" | "presence.request"
        ) {
            let sender_hub = format!("hub:{}", context.peer);
            let outcome = match self.inner.presence.lock() {
                Ok(mut tracker) => match method {
                    "presence.changed" => tracker.apply_changed(&sender_hub, &request),
                    "presence.check_in" => tracker.apply_check_in(&sender_hub, &request),
                    "presence.request" => tracker.apply_forwarded_request(&sender_hub, &request),
                    _ => unreachable!(),
                },
                Err(_) => Err("unavailable".into()),
            };
            return match outcome {
                Ok(result) => reply(&request, result),
                Err(error) => fail(&request, wire(error)),
            };
        }
        if matches!(method, "presence.get" | "presence.set") {
            return fail(&request, "permission_denied");
        }
        let Some(coglet) = request["target"].as_str().map(str::to_owned) else {
            return fail(&request, "invalid_argument");
        };
        match method {
            "hub.install" | "hub.start" | "hub.stop" | "hub.status" | "hub.receipt"
            | "hub.inbox" | "hub.cancel" | "manage.read" | "manage.write" | "manage.pause"
            | "manage.step" | "hub.actions" => {}
            "hub.events" | "hub.health" | "hub.enroll" => {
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
                    let setup = setup_from_files(&patch.files, &coglet, pin.contract_profile)?;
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
        // Each retry opens a fresh SQL authority boundary. Neither its proof nor
        // coordinator custody may survive the await between attempts.
        stop_until_terminal(context.deadline, || {
            self.stop_once(
                context.clone(),
                request.clone(),
                coglet.clone(),
                pin.clone(),
            )
        })
        .await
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
                    handler.apply_status(&coglet, &context, &request, &gate)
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
    binding: Option<crate::SurfaceBinding>,
    service: Arc<Mutex<RuntimeService>>,
    gate: Option<Arc<OutputGate>>,
) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
    {
        let binding = match binding {
            Some(binding) => binding,
            None => crate::SurfaceBinding::from_config(
                &std::fs::read(&adapter.binding).map_err(|e| e.to_string())?,
            )?,
        };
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
        let _ = (adapter, binding, service, gate);
        Err("adapter listener requires a Unix socket transport".into())
    }
}

/// A queued stop waits for its original guest; a writer-away refusal has not
/// appended anything yet. Both may retry under the ORIGINAL request deadline,
/// outside SQL/coordinator custody. No other storage/authority failure retries.
pub(super) async fn stop_until_terminal<F, Fut>(
    deadline: tokio::time::Instant,
    mut attempt: F,
) -> Result<Value>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Value>>,
{
    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err("unavailable".into());
        }
        match attempt().await {
            Ok(receipt) if receipt["state"] != "queued" => return Ok(receipt),
            Ok(_) => {}
            Err(error) if error == "WAL commit in progress" => {}
            Err(error) => return Err(error),
        }
        tokio::time::sleep_until(
            deadline.min(tokio::time::Instant::now() + std::time::Duration::from_millis(10)),
        )
        .await;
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

/// Stamp only locally constructed setups; never relabel retained WAL state.
fn stamp_setup_profile(mut setup: Value, profile: ContractProfile) -> Value {
    if profile == ContractProfile::Surface02 {
        setup["contract_profile"] = json!(profile);
    }
    setup
}

/// Setup from exact signed /code-relative bytes using the trusted target profile.
fn setup_from_files(
    files: &BTreeMap<String, String>,
    coglet: &str,
    profile: ContractProfile,
) -> Result<Value> {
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
    Ok(stamp_setup_profile(
        json!({
            "manifest": manifest,
            "initial_files": initial_files,
            "initial_effect_ids": {"actions":[],"timers":[],"llm_requests":[]},
            "initial_llm_requests": [],
            "initial_inbox_wakes": [],
            "initial_timers": [],
            "initial_actions": []
        }),
        profile,
    ))
}

fn setup_from_contents(
    contents: &VerifiedContents,
    coglet: &str,
    profile: ContractProfile,
) -> Result<Value> {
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
    Ok(stamp_setup_profile(
        json!({
            "manifest": manifest,
            "initial_files": initial_files,
            "initial_effect_ids": {"actions":[],"timers":[],"llm_requests":[]},
            "initial_llm_requests": [],
            "initial_inbox_wakes": [],
            "initial_timers": [],
            "initial_actions": []
        }),
        profile,
    ))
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

    #[cfg(feature = "private-ownership-foundation")]
    fn publication(
        &self,
        context: &RequestContext,
        request: &Value,
        reply: &Value,
    ) -> Option<Arc<dyn coglet_proto::transport::ReplyPublication>> {
        self.private_read_publication(context, request, reply)
    }
}

#[cfg(test)]
mod tests {
    use super::wire;

    #[test]
    fn target_pin_refuses_removed_publication_configuration() {
        let current = serde_json::json!({"grant_generation":1,"delegation_generation":2});
        assert!(serde_json::from_value::<super::TargetPin>(current.clone()).is_ok());
        let mut retired = current;
        retired["fetch_snapshots"] = serde_json::json!({});
        let error = serde_json::from_value::<super::TargetPin>(retired).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unknown field `fetch_snapshots`"),
            "{error}"
        );
    }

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
