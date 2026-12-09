use crate::guest_read;
use crate::{DurableStore, Router, TrustedExtensionCatalog};
#[cfg(all(test, feature = "device", feature = "native-engine"))]
#[path = "device_start_tests.rs"]
mod device_start_tests;
#[cfg(all(test, feature = "device", feature = "native-engine"))]
#[path = "device_stop_retry_tests.rs"]
mod device_stop_retry_tests;
#[path = "gateway_origin.rs"]
mod gateway_origin;
#[cfg(test)]
#[path = "gateway_origin_tests.rs"]
mod gateway_origin_tests;
#[path = "hash_upgrade.rs"]
pub(crate) mod hash_upgrade;
#[cfg(test)]
#[path = "hash_upgrade_tests.rs"]
mod hash_upgrade_tests;
#[cfg(test)]
#[path = "wal_admission_tests.rs"]
mod wal_admission_tests;
pub use gateway_origin::GatewayOriginPin;
use hash_upgrade::{database_version, historical_scope, legacy_version};
#[cfg(feature = "native-engine")]
#[path = "guest_read_return.rs"]
pub(crate) mod guest_read_return;
#[cfg(feature = "native-engine")]
#[path = "guest_read_service.rs"]
mod guest_read_service;
#[cfg(all(test, feature = "native-engine"))]
#[path = "guest_read_tests.rs"]
mod guest_read_tests;
#[path = "supervisor_reads.rs"]
mod supervisor_reads;
use crate::{EffectLedger, Result, Snapshot, StepHost, cbor, digest, profile_value, validate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

#[path = "work_retirement.rs"]
mod work_retirement;
pub use work_retirement::{WorkRetirementBinding, WorkRetirementReceipt};
#[path = "work_origin.rs"]
mod work_origin;
use work_origin::WorkOrigin;
#[path = "work_execution_admission.rs"]
mod work_execution_admission;
#[cfg(feature = "device")]
use work_execution_admission::LiveWorkAdmission;
use work_execution_admission::WorkAdmission;

/// Files, inbox wakes, pending LLM requests, pending actions and next source
/// seq, after boundary staging.
type StagedBoundaryInputs = (
    Snapshot,
    VecDeque<u64>,
    BTreeMap<String, Value>,
    BTreeMap<String, Value>,
    u64,
    guest_read::Ledger,
);

#[path = "clock.rs"]
mod clock;
#[cfg(all(test, feature = "native-engine"))]
#[path = "work_guest_wasi_tests.rs"]
mod work_guest_wasi_tests;
#[cfg(feature = "device")]
pub(crate) use clock::BrowserClockEpoch;
#[cfg(unix)]
pub(crate) use clock::continuous_micros;
pub use clock::{RuntimeClockObservation, supervisor_clock_sample};

#[cfg(test)]
#[path = "log_stream_tests.rs"]
mod log_stream_tests;

#[cfg(test)]
#[path = "log_stream_forgery_tests.rs"]
mod log_stream_forgery_tests;

#[cfg(test)]
#[path = "boundary_stage_tests.rs"]
mod boundary_stage_tests;
#[cfg(all(unix, feature = "browser-provider-native"))]
#[path = "browser_child_control.rs"]
mod browser_child_control;
#[cfg(all(unix, feature = "browser-provider-native"))]
#[path = "browser_original_control.rs"]
pub mod browser_original_control;
#[cfg(feature = "device")]
#[path = "browser_private.rs"]
mod browser_private;
#[cfg(feature = "device")]
#[path = "browser_provider.rs"]
mod browser_provider;
#[cfg(all(unix, feature = "browser-provider-native"))]
#[path = "browser_provider_host.rs"]
pub mod browser_provider_host;
#[cfg(all(unix, feature = "browser-provider-native"))]
#[path = "browser_provider_ingress.rs"]
pub mod browser_provider_ingress;
#[cfg(all(unix, feature = "browser-provider-native"))]
#[path = "browser_provider_media.rs"]
pub mod browser_provider_media;
#[cfg(all(unix, feature = "browser-provider-native"))]
#[path = "browser_provider_native.rs"]
pub mod browser_provider_native;
#[cfg(all(
    test,
    unix,
    feature = "native-engine",
    feature = "browser-provider-native"
))]
#[path = "browser_provider_signed_fixture.rs"]
mod browser_provider_signed_fixture;
#[cfg(feature = "device")]
#[path = "browser_report.rs"]
mod browser_report;
#[cfg(feature = "device")]
#[path = "browser_result.rs"]
mod browser_result;
#[cfg(feature = "device")]
#[path = "browser_router_session.rs"]
pub(crate) mod browser_router_session;
#[cfg(feature = "device")]
#[path = "browser_runtime.rs"]
mod browser_runtime;
#[cfg(feature = "native-engine")]
#[path = "database_replay.rs"]
mod database_replay;
#[cfg(feature = "native-engine")]
#[path = "database_service.rs"]
pub mod database_service;
#[path = "dispatch.rs"]
mod dispatch;
#[cfg(test)]
#[path = "heard_deadline_tests.rs"]
mod heard_deadline_tests;
#[path = "live_heard.rs"]
mod live_heard;
#[path = "managed.rs"]
mod managed;
#[cfg(all(test, feature = "private-ownership-foundation"))]
#[path = "private_admission_tests.rs"]
mod private_admission_tests;
#[path = "private_read.rs"]
mod private_read;
#[cfg(all(test, feature = "device"))]
#[path = "private_store_tests.rs"]
mod private_store_tests;
pub(crate) use managed::CodeRevision;
pub(crate) use managed::ReceiptScope;
#[cfg(feature = "device")]
pub(crate) use managed::StartRecovery;
#[cfg(feature = "private-ownership-foundation")]
pub use managed::{PrivateState, PrivateStatus};
#[cfg(all(test, feature = "private-ownership-foundation"))]
pub(crate) use private_admission_tests::{seed_classified_heard, seed_classified_history};
#[cfg(feature = "private-ownership-foundation")]
pub(crate) use private_read::PrivateStamp;
#[cfg(all(test, feature = "private-ownership-foundation"))]
pub(crate) use private_store_tests::publication_seed::{seed_store_history, store_catalog_pin};
#[cfg(feature = "native-engine")]
#[path = "detached.rs"]
mod detached;

#[cfg(feature = "native-engine")]
#[path = "native_authority.rs"]
mod native_authority;
#[cfg(feature = "native-engine")]
#[path = "native_engine.rs"]
pub mod native_engine;
#[path = "playback.rs"]
mod playback;
#[cfg(feature = "device")]
#[path = "receiver.rs"]
pub(crate) mod receiver;
#[path = "recovery.rs"]
mod recovery;
#[path = "speech_temporal.rs"]
mod speech_temporal;
#[path = "surface_events.rs"]
mod surface_events;
#[path = "trace.rs"]
mod trace;

/// Engine implementations must start a fresh instance for every attempt. This
/// fixture seam also adapts the shared Engine API through opt-in NativeEngine.
pub trait Engine {
    fn metadata(&self) -> Option<Value> {
        None
    }
    /// Refuse an input before guest entry. Must not execute guest code or
    /// mutate host state. Returning Err here leaves the batch safely retryable.
    fn admit(&mut self, _inputs: &Value, _host: &StepHost) -> Result<()> {
        Ok(())
    }
    /// Once entered, Err means unknown outcome/usage, NOT admission refusal.
    /// Known guest failures must return an observed EngineReport instead.
    fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport>;
    /// ABI 0.2 hook, called once after `execute`, before the record is built.
    /// `committed` says whether the step will be a committed decision; an
    /// adapter that owns a database unit must abort it when false. Return
    /// `None` when no database call was made: the ordinary 0.1 record applies.
    fn database_observation(&mut self, _committed: bool) -> Result<Option<DatabaseObservation>> {
        Ok(None)
    }
}

/// Native observations that turn an ordinary attempt into an ABI 0.2
/// `db-step-record`. `calls` is the invocation-ordered native call stream
/// (ordinary calls and `db-host-call`s) and is never converted through JSON.
pub struct DatabaseObservation {
    pub calls: Vec<coglet_types::Value>,
    pub db_before: u64,
    pub db_after: u64,
    pub schema_version: u64,
    pub catalog_hash: String,
}

/// Persist entry intent before invoking an engine. A crash or unreportable
/// engine error retains this fence; only the complete atomic attempt commit
/// clears it. No automatic replay or invented zero-usage failure is safe.
struct DurableAttempt<'a, E> {
    engine: &'a mut E,
    store: &'a mut DurableStore,
    before: &'a ServiceState,
    work_origin: Option<WorkOrigin>,
    entered: Option<Value>,
    authorized: Option<&'a dyn Fn() -> Result<()>>,
}
impl<E: Engine> Engine for DurableAttempt<'_, E> {
    fn metadata(&self) -> Option<Value> {
        self.engine.metadata()
    }
    fn admit(&mut self, inputs: &Value, host: &StepHost) -> Result<()> {
        self.engine.admit(inputs, host)
    }
    fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
        if let Some(check) = self.authorized {
            check()?;
        }
        let mut intent = self.before.clone();
        if let Some(managed) = &mut intent.managed {
            managed.policy_begin()?;
        }
        intent.runtime.unresolved_attempt = Some(inputs.clone());
        intent.work_attempt_origin = self.work_origin.clone();
        intent.fenced_staged_prefix = Some(
            intent
                .staged_boundary
                .as_ref()
                .map_or(0, |s| s.changes.len()),
        );
        self.store.commit(
            &serde_json::to_value(intent).map_err(|e| e.to_string())?,
            None,
        )?;
        self.entered = Some(inputs.clone());
        let mut report = self.engine.execute(inputs, host)?;
        log_capacity_gate(self.store, host, &mut report);
        Ok(report)
    }
    fn database_observation(&mut self, committed: bool) -> Result<Option<DatabaseObservation>> {
        self.engine.database_observation(committed)
    }
}

pub struct EngineReport {
    pub usage: Value,
    pub failure: Option<Value>,
}

/// Fail closed BEFORE commit when the retained log stream cannot accept this
/// attempt's appends: the attempt becomes an ordinary recorded abort (output
/// equals input, no log entries visible) instead of an ambiguous WAL failure.
pub(crate) fn log_capacity_gate(
    store: &DurableStore,
    host: &mut StepHost,
    report: &mut EngineReport,
) {
    let files_hex: usize = host.files.files().values().map(String::len).sum();
    if report.failure.is_none()
        && store
            .log_headroom_check(&host.log_stream, files_hex)
            .is_err()
    {
        host.log_stream.clear();
        report.failure = Some(json!({"kind":"host_bytes","error":{
            "code":"resource_exhausted","message":"log stream capacity exhausted",
            "retryable":false}}));
    }
}

#[cfg(not(feature = "private-ownership-foundation"))]
#[derive(Clone, Serialize, Deserialize)]
enum UnavailablePrivateBinding {}

#[derive(Clone, Serialize, Deserialize)]
struct ServiceState {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    work_admissions: BTreeMap<String, WorkAdmission>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    work_origins: BTreeMap<String, WorkOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    work_attempt_origin: Option<WorkOrigin>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    work_retirements: BTreeMap<String, WorkRetirementBinding>,
    #[serde(default)]
    browser_custody: crate::browser_work::BrowserCustody,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gateway_origin: Option<GatewayOriginPin>,
    #[cfg(feature = "device")]
    #[serde(default)]
    receiver: receiver::ReceiverState,
    #[serde(default)]
    managed: Option<managed::ManagedState>,
    #[serde(default)]
    catalog_pin: Option<String>,
    #[serde(default)]
    contract_profile: crate::ContractProfile,
    #[serde(default)]
    supervisor_reads: BTreeMap<String, supervisor_reads::SupervisorReadRecord>,
    runtime: Runtime,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    guest_read_attempts: guest_read::Attempts,
    /// Private reply candidates. These have no journal, file or queue effects.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    guest_read_preparations: BTreeMap<String, Value>,
    router: Router,
    #[serde(default)]
    completed_segments: Vec<trace::CompletedSegment>,
    #[serde(default)]
    clock_anchor: Option<clock::ClockAnchor>,
    #[serde(default)]
    dispatch_order: Vec<String>,
    #[serde(default)]
    dispatches: BTreeMap<String, dispatch::Dispatch>,
    #[serde(default)]
    surface_epochs: BTreeMap<String, u64>,
    #[serde(default)]
    staged_boundary: Option<StagedBoundary>,
    /// Local classification of unentered runtime.heard changes by audit ID.
    /// Missing legacy classification is never guest-entry authority.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    staged_heard_provenance: BTreeMap<String, surface_events::PrivateProvenance>,
    /// Retained classification of artifacts that can hold private observations
    /// (ADR-0038 receiver reads). Absent/legacy never classifies as public.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    private_file_provenance: BTreeMap<String, private_read::FileProvenance>,
    /// Per-step classification of the private content a step record retains.
    /// No entry for a record with private content (legacy) is never public.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    private_step_provenance: BTreeMap<u64, private_read::FileProvenance>,
    /// Exact staged prefix included in the fenced input, not a value-based guess.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fenced_staged_prefix: Option<usize>,
    #[serde(default)]
    surface_sequences: BTreeMap<String, (u64, u64)>,
    #[serde(default)]
    private_events: BTreeMap<u64, surface_events::EventLease>,
    #[serde(default)]
    speech_temporal: speech_temporal::SpeechTemporal,
    #[serde(default)]
    heard_pending: BTreeMap<String, live_heard::HeardObservation>,
    /// ADR-0038 durable per-source private export binding for this target.
    /// Lives only in this existing WAL frame; absent means no private export.
    #[cfg(feature = "private-ownership-foundation")]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    private_bindings: BTreeMap<String, managed::PrivateBinding>,
    // A build lacking the ownership implementation must refuse a WAL that
    // already contains private bindings, never silently ignore its tombstones.
    #[cfg(not(feature = "private-ownership-foundation"))]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    private_bindings: BTreeMap<String, UnavailablePrivateBinding>,
}

#[cfg(all(test, not(feature = "private-ownership-foundation")))]
#[test]
fn private_binding_downgrade_refuses_nonempty_durable_field() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let setup = &cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"];
    let dir = tempfile::tempdir().unwrap();
    let service = RuntimeService::open(&dir.path().join("state.wal"), setup, 128).unwrap();
    let mut state = serde_json::to_value(&service.state).unwrap();
    // Old states remain readable in the same build.
    assert!(serde_json::from_value::<ServiceState>(state.clone()).is_ok());
    state["private_bindings"] = json!({"surface:retained-source": {
        "epoch": 2, "role": {"role":"revoked"}
    }});
    assert!(
        serde_json::from_value::<ServiceState>(state).is_err(),
        "a feature-disabled build must never drop retained ownership tombstones"
    );
}

#[derive(Clone, Serialize, Deserialize)]
struct StagedBoundary {
    changes: Vec<Value>,
    runtime: Runtime,
}

/// Serial durable coordinator. Admission and consumption commit host metadata
/// together with files/journal; dispatchers may observe only committed state.
pub struct RuntimeService {
    pub(crate) surface_commit_gate: std::sync::Arc<std::sync::Mutex<()>>,
    #[cfg(any(feature = "native-engine", feature = "device"))]
    recovery_finished: std::sync::Arc<std::sync::Condvar>,
    pending_surface_purges: std::collections::BTreeSet<(String, u64)>,
    // Explicit process-local selection; historical admission rows are not permits.
    active_work_request: Option<String>,
    #[cfg(feature = "native-engine")]
    calibrated_native_prepare: bool,
    #[cfg(feature = "device")]
    live_work_admissions: BTreeMap<String, LiveWorkAdmission>,
    #[cfg(feature = "native-engine")]
    pub(crate) entry_authority: Option<std::sync::Arc<dyn crate::RuntimeEntryAuthority>>,
    #[cfg(feature = "device")]
    pub(crate) receiver_action_driver:
        Option<std::sync::Arc<dyn crate::receiver_action_driver::ReceiverActionDriver>>,
    #[cfg(unix)]
    pub(crate) surface_attachments: BTreeMap<String, (std::sync::Weak<()>, bool)>,
    gateway_origin: Option<GatewayOriginPin>,
    /// New identity for each exclusively owned producer open, never restored.
    policy_instance: Option<String>,
    /// Shared by all native observation bindings, never restored from a WAL.
    pub(crate) clock_watch: std::sync::Mutex<crate::clock_watch::WatchState>,
    #[cfg(feature = "native-engine")]
    detached_execution: bool,
    /// Live connection authority only; deliberately absent from ServiceState/WAL.
    #[cfg(feature = "native-engine")]
    execution_sources: BTreeMap<String, crate::surface::ExecutionSourceLease>,
    #[cfg(feature = "native-engine")]
    guest_read_live: BTreeMap<String, std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// One-shot callbacks only. Never part of cloned/serialized ServiceState.
    #[cfg(feature = "native-engine")]
    guest_read_returns: BTreeMap<String, guest_read_return::Registration>,
    #[cfg(feature = "device")]
    manage_executing: bool,
    #[cfg(feature = "device")]
    receiver_record_cache: std::sync::Mutex<Option<receiver::RecordReadCache>>,
    #[cfg(test)]
    test_clock_sample: Option<clock::TestClockSample>,
    #[cfg(all(test, feature = "native-engine"))]
    pub(crate) test_native_prepared: Option<Box<dyn FnOnce() + Send>>,
    pub(crate) catalog: std::sync::Arc<crate::TrustedExtensionCatalog>,
    state: ServiceState,
    store: DurableStore,
    #[cfg(feature = "native-engine")]
    configured: Runtime,
    #[cfg(feature = "native-engine")]
    native: Option<(native_engine::NativeSchedule, native_engine::NativeEngine)>,
    #[cfg(feature = "native-engine")]
    app_guest_fault: native_engine::AppGuestFault,
}
impl RuntimeService {
    #[cfg(feature = "native-engine")]
    pub(crate) fn entry_target(&self) -> Result<&str> {
        self.state.runtime.manifest["id"]
            .as_str()
            .ok_or_else(|| "manifest id".into())
    }

    #[cfg(feature = "native-engine")]
    pub(crate) fn can_bind_entry_authority(&self) -> bool {
        self.entry_authority.is_none() && self.native.is_none() && !self.detached_execution
    }
    #[cfg(all(test, feature = "native-engine", unix))]
    pub(crate) fn test_before_next_commit(&mut self, hook: impl FnOnce() + Send + 'static) {
        let mut hook = Some(hook);
        self.store.before_commit = Some(Box::new(move || {
            if let Some(hook) = hook.take() {
                hook();
            }
        }));
    }

    #[cfg(test)]
    pub(crate) fn test_set_clock_sample(&mut self, sample: clock::TestClockSample) {
        self.test_clock_sample = Some(sample);
    }

    pub(crate) fn phase_sink(&self) -> Option<crate::phase_evidence::Sink> {
        self.store.phase_sink()
    }

    /// Next logical `/logs` stream byte offset (committed highwater). Offsets
    /// are per coglet, durable, and never reassigned across restart.
    pub fn log_highwater(&self) -> u64 {
        self.store.log_highwater()
    }
    /// Every `/logs` path represented anywhere in the retained stream. A tail
    /// grant must cover all of these or refuse the whole tail.
    pub fn log_paths(&self) -> std::collections::BTreeSet<String> {
        self.store.log_paths().clone()
    }
    /// Committed stream bytes `[from_offset, min(from_offset+max_len, highwater))`.
    /// `from_offset` above highwater is `invalid_argument`; equal returns empty.
    /// The offset arithmetic is overflow-checked; no uncommitted byte is visible.
    pub fn read_log(&self, from_offset: u64, max_len: usize) -> Result<Vec<u8>> {
        if self.state.browser_custody.contained {
            return Err("permission_denied".into());
        }
        from_offset
            .checked_add(max_len as u64)
            .ok_or("invalid_argument: log offset overflow")?;
        Ok(self.store.log_read(from_offset, max_len)?.to_vec())
    }
    pub(crate) fn enable_phase_sink(&mut self) {
        self.store.enable_phase_sink();
    }
    /// Trusted local provisioning identity, already fenced against the WAL on open.
    pub fn contract_profile(&self) -> crate::ContractProfile {
        self.state.contract_profile
    }

    #[cfg(unix)]
    pub(crate) fn check_native_mcp_service(
        &self,
        binding: &crate::SurfaceBinding,
        authority: &crate::native_mcp::NativeMcpAuthority,
    ) -> Result<()> {
        if self.state.managed.is_some() {
            return Err("native MCP requires an app-owned surface service".into());
        }
        if self.state.runtime.manifest["id"] != binding.native_mcp_owner()? {
            return Err("native MCP binding does not own this runtime".into());
        }
        if self.contract_profile() != crate::ContractProfile::Surface02 {
            return Err("native MCP requires surface-0.2".into());
        }
        authority.check_catalog(&self.catalog)
    }

    /// Validate a saved WAL state against the configured pins and the exact
    /// journal. Shared by `open` and by database recovery reload, so a state
    /// published by a collaborator is checked as strictly as a restart.
    fn restore(
        store: &DurableStore,
        configured: &Runtime,
        saved: &Value,
        catalog: &TrustedExtensionCatalog,
        configured_reads: &BTreeMap<String, supervisor_reads::SupervisorReadRecord>,
    ) -> Result<ServiceState> {
        let historical = legacy_version(&saved["runtime"]["manifest"]["version"]);
        historical_scope(historical, || {
            hash_upgrade::recovering_manage_scope(|| {
                Self::restore_inner(store, configured, saved, catalog, configured_reads)
            })
        })
    }

    fn restore_inner(
        store: &DurableStore,
        configured: &Runtime,
        saved: &Value,
        catalog: &TrustedExtensionCatalog,
        configured_reads: &BTreeMap<String, supervisor_reads::SupervisorReadRecord>,
    ) -> Result<ServiceState> {
        let mut state: ServiceState =
            serde_json::from_value(saved.clone()).map_err(|e| e.to_string())?;
        Self::validate_work_origins(&state, store.records())?;
        Self::validate_work_admissions(&state, Some(store.records()))?;
        if state.work_retirements.len() > 256 {
            return Err("Work retirement custody full".into());
        }
        for (request, binding) in &state.work_retirements {
            binding.validate(&state, catalog)?;
            if binding.request_id()? != request {
                return Err("original Work barrier key mismatch".into());
            }
        }
        if state.browser_custody.contained && !cfg!(feature = "private-ownership-foundation") {
            return Err("browser private containment unavailable in this build".into());
        }
        if state.catalog_pin.as_deref() != catalog.pin() {
            return Err("recovery extension catalog pin differs from configuration".into());
        }
        if state.contract_profile != catalog.contract_profile() {
            return Err("recovery contract profile differs from configuration".into());
        }
        if state.runtime.contract_profile != state.contract_profile
            || state.router.contract_profile() != state.contract_profile
        {
            return Err(
                "recovery runtime/router contract profiles differ from configuration".into(),
            );
        }
        if state.supervisor_reads.len() != configured_reads.len()
            || state.supervisor_reads.iter().any(|(id, r)| {
                configured_reads
                    .get(id)
                    .is_none_or(|c| c.request != r.request)
            })
        {
            return Err("recovery supervisor read plan differs from configuration".into());
        }
        state.router.validate_recovered()?;
        #[cfg(feature = "device")]
        state.receiver.validate()?;
        // Only the manifest version may differ from the configured root. All
        // other root bytes, code pins and pending-state inputs remain exact.
        let mut root = configured.initial_setup.clone();
        let stored_root = state
            .completed_segments
            .first()
            .map(|s| &s.initial_setup)
            .unwrap_or(&state.runtime.initial_setup);
        if legacy_version(&stored_root["manifest"]["version"]) {
            if hash_upgrade::current_version(&stored_root["manifest"]["version"])?
                != root["manifest"]["version"]
            {
                return Err("recovery ABI version mapping differs".into());
            }
            root["manifest"]["version"] = stored_root["manifest"]["version"].clone();
        }
        let offset = Self::validate_segments(&state, &root, store.records())?;
        state.runtime.records = store.records()[offset..].to_vec().into();
        let code_files = |runtime: &Runtime| {
            runtime
                .files
                .files()
                .iter()
                .filter(|(path, _)| path.starts_with("/code/"))
                .map(|(p, b)| (p.clone(), b.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        let live_configured = Runtime::from_fixture(&state.runtime.initial_setup)?;
        if state.runtime.manifest != live_configured.manifest
            || code_files(&state.runtime) != code_files(&live_configured)
        {
            return Err("recovery code/manifest pins differ from configuration".into());
        }
        state
            .runtime
            .validate_recovered(&store.records()[offset..])?;
        Self::validate_dispatches(&state, catalog)?;
        state
            .speech_temporal
            .validate(&state.surface_epochs, &state.runtime.manifest["id"])?;
        if let Some(staged) = &state.staged_boundary {
            let mut derived = state.runtime.clone();
            derived.apply_boundary_changes(&staged.changes)?;
            // Router sequences may already have been reserved after apply.
            derived.next_source_seq = staged.runtime.next_source_seq;
            // Attempt intent belongs to the coordinator, not the applied
            // boundary snapshot. It cannot change any boundary bytes.
            derived.unresolved_attempt = staged.runtime.unresolved_attempt.clone();
            if serde_json::to_value(&derived).map_err(|e| e.to_string())?
                != serde_json::to_value(&staged.runtime).map_err(|e| e.to_string())?
            {
                return Err("recovered staged boundary state mismatch".into());
            }
        }
        // This is a new mutable staging projection, not a historical journal
        // rewrite. Preserve request/scope/intent and original WAL frames; only
        // future records emit canonical method spelling for acknowledged bytes.
        if let Some(staged) = &mut state.staged_boundary {
            for change in &mut staged.changes {
                if change["method"] == "debug.write" {
                    change["method"] = json!("manage.write");
                }
            }
        }
        let effective = state
            .staged_boundary
            .as_ref()
            .map_or(&state.runtime, |s| &s.runtime);
        guest_read::validate_attempt_transfer(
            state
                .completed_segments
                .last()
                .map(|segment| &segment.final_read_attempts)
                .unwrap_or(&guest_read::Attempts::new()),
            &state.guest_read_attempts,
            &effective.reads,
        )?;
        for (id, payload) in &state.guest_read_preparations {
            guest_read::validate_reply(payload)?;
            if payload["id"] != *id
                || payload["ok"] != true
                || !state.guest_read_attempts.contains_key(id)
            {
                return Err("invalid private guest read preparation".into());
            }
        }
        Self::validate_source_reservations(&state, configured, store.records())?;
        Self::validate_queued_wakes(&state)?;
        Self::validate_private_events(&state)?;
        Self::attempted_ordinals(&state)?;
        if let Some(managed) = &state.managed {
            managed.policy_validate(&state, store.records())?;
        }
        Self::check_work_inputs(
            &state,
            &state.router.events().cloned().collect::<Vec<_>>(),
            &json!({"boundary":[]}),
        )?;
        Ok(state)
    }

    /// ADR-0014 trusted in-process harness only. Recovery requires explicit
    /// fixture authority again; no daemon, C ABI or artifact enables it.
    pub fn open_echo_fixture(path: &Path, setup: &Value, queue_capacity: usize) -> Result<Self> {
        let catalog = crate::TrustedExtensionCatalog::echo_fixture();
        Self::open_with_catalog(path, setup, queue_capacity, catalog)
    }

    pub fn open(path: &Path, setup: &Value, queue_capacity: usize) -> Result<Self> {
        Self::open_with_catalog(
            path,
            setup,
            queue_capacity,
            crate::TrustedExtensionCatalog::without_artifact(crate::ContractProfile::from_setup(
                setup,
            )?),
        )
    }
    pub fn open_with_catalog(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
    ) -> Result<Self> {
        Self::open_configured(path, setup, queue_capacity, catalog, None, None, &|| Ok(0))
    }

    /// Open under an immutable trusted-local origin policy before any WAL effects.
    pub fn open_with_gateway_origin(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        policy: Option<GatewayOriginPin>,
    ) -> Result<Self> {
        let catalog = crate::TrustedExtensionCatalog::without_artifact(
            crate::ContractProfile::from_setup(setup)?,
        );
        Self::open_with_catalog_and_gateway_origin(path, setup, queue_capacity, catalog, policy)
    }

    /// One coordinator/catalog shared with managed adapters and recovery.
    pub(crate) fn open_with_catalog_and_gateway_origin(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
        policy: Option<GatewayOriginPin>,
    ) -> Result<Self> {
        Self::open_configured(path, setup, queue_capacity, catalog, None, policy, &|| {
            Ok(0)
        })
    }

    /// DeviceHandler transfers the still-locked original WAL, never a pathname
    /// preflight followed by a second open. Same policy checks as every constructor.
    #[cfg(feature = "device")]
    #[allow(clippy::too_many_arguments)] // Existing constructor policy plus owned store.
    pub(crate) fn from_pending_store(
        path: &Path,
        store: DurableStore,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
        policy: Option<GatewayOriginPin>,
        install: Option<(&Value, &str, &ReceiptScope)>,
        gate: &dyn Fn() -> Result<u64>,
    ) -> Result<Self> {
        Self::open_configured_store(
            path,
            setup,
            queue_capacity,
            catalog,
            install.map(|(identity, id, scope)| (identity, id, Some(scope))),
            policy,
            gate,
            Some(store),
            false,
        )
    }

    #[cfg(feature = "device")]
    pub(crate) fn from_work_retirement_store(
        path: &Path,
        store: DurableStore,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
        policy: Option<GatewayOriginPin>,
    ) -> Result<Self> {
        Self::open_configured_store(
            path,
            setup,
            queue_capacity,
            catalog,
            None,
            policy,
            &|| Ok(0),
            Some(store),
            true,
        )
    }

    /// Construct and pin the stopped identity in the very first state frame.
    /// Failure/expiry before that frame leaves only an empty WAL, never an
    /// unmanaged service whose code could be rebound to a later install.
    #[cfg(all(test, feature = "device"))]
    pub(crate) fn open_for_install(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        install: (&Value, &str, &ReceiptScope),
        gateway_origin: Option<GatewayOriginPin>,
        gate: &dyn Fn() -> Result<u64>,
    ) -> Result<Self> {
        let catalog = crate::TrustedExtensionCatalog::without_artifact(
            crate::ContractProfile::from_setup(setup)?,
        );
        Self::open_for_install_with_catalog(
            path,
            setup,
            queue_capacity,
            catalog,
            install,
            gateway_origin,
            gate,
        )
    }

    #[cfg(feature = "device")]
    pub(crate) fn open_for_install_with_catalog(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
        install: (&Value, &str, &ReceiptScope),
        gateway_origin: Option<GatewayOriginPin>,
        gate: &dyn Fn() -> Result<u64>,
    ) -> Result<Self> {
        Self::open_configured(
            path,
            setup,
            queue_capacity,
            catalog,
            Some((install.0, install.1, Some(install.2))),
            gateway_origin,
            gate,
        )
    }

    fn open_configured(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
        install: Option<(&Value, &str, Option<&ReceiptScope>)>,
        gateway_origin: Option<GatewayOriginPin>,
        gate: &dyn Fn() -> Result<u64>,
    ) -> Result<Self> {
        Self::open_configured_store(
            path,
            setup,
            queue_capacity,
            catalog,
            install,
            gateway_origin,
            gate,
            None,
            false,
        )
    }
    /// Existing-only read-only recovery for completed historical inspection.
    /// No creation, tail repair, migration, guest execution or normalization write.
    pub fn open_completed(path: &Path, setup: &Value, queue_capacity: usize) -> Result<Self> {
        let catalog = crate::TrustedExtensionCatalog::without_artifact(
            crate::ContractProfile::from_setup(setup)?,
        );
        let store = DurableStore::open_completed(path)?;
        Self::open_configured_store(
            path,
            setup,
            queue_capacity,
            catalog,
            None,
            None,
            &|| Ok(0),
            Some(store),
            false,
        )
    }
    #[allow(clippy::too_many_arguments)] // Retains the existing constructor policy and a pre-opened read-only WAL.
    fn open_configured_store(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
        install: Option<(&Value, &str, Option<&ReceiptScope>)>,
        gateway_origin: Option<GatewayOriginPin>,
        gate: &dyn Fn() -> Result<u64>,
        existing: Option<DurableStore>,
        preserve_original: bool,
    ) -> Result<Self> {
        let catalog = std::sync::Arc::new(catalog);
        if crate::ContractProfile::from_setup(setup)? != catalog.contract_profile() {
            return Err("setup and catalog contract profiles differ".into());
        }
        if guest_read::selected(&setup["manifest"]) && !cfg!(feature = "native-engine") {
            return Err("guest-read-1.2 requires native-engine support".into());
        }
        let configured = Runtime::from_fixture(setup)?;
        if guest_read::selected(&configured.manifest)
            && (!configured.reads.is_empty()
                || crate::boundary::inbox_with_profile(
                    &configured.files,
                    configured.contract_profile,
                )?
                .iter()
                .any(|message| message["event"]["kind"] == guest_read::REPLY))
        {
            return Err("initial guest read custody must come from the runtime WAL".into());
        }
        let configured_reads = Self::configured_reads(setup, &catalog)?;
        let store = match existing {
            Some(store) => store,
            None if install.is_none() && gateway_origin.is_none() && catalog.pin().is_none() => {
                DurableStore::open_unpinned_pending(path)?
            }
            None => DurableStore::open_pending(path, true)?,
        };
        if let Some(initial) = store.initial_state() {
            // Expected origin/catalog must have been established in the first
            // committed frame, not adopted from a later bootstrap/normalization.
            let original: ServiceState = historical_scope(
                legacy_version(&initial["runtime"]["manifest"]["version"]),
                || serde_json::from_value(initial.clone()).map_err(|e| e.to_string()),
            )?;
            if original.gateway_origin != gateway_origin
                || original.catalog_pin.as_deref() != catalog.pin()
                || original.contract_profile != catalog.contract_profile()
            {
                return Err(
                    "original WAL origin/catalog/profile pins differ from configuration".into(),
                );
            }
            Self::validate_gateway_origin(&original, &[], gateway_origin.as_ref())?;
            let mut expected_root = configured.initial_setup.clone();
            let original_root = original
                .completed_segments
                .first()
                .map(|segment| &segment.initial_setup)
                .unwrap_or(&original.runtime.initial_setup);
            if legacy_version(&original_root["manifest"]["version"]) {
                if hash_upgrade::current_version(&original_root["manifest"]["version"])?
                    != expected_root["manifest"]["version"]
                {
                    return Err("original WAL ABI version mapping differs".into());
                }
                expected_root["manifest"]["version"] = original_root["manifest"]["version"].clone();
            }
            if *original_root != expected_root {
                return Err("original WAL setup differs from configuration".into());
            }
            if (gateway_origin.is_some() || catalog.pin().is_some())
                && original.managed.is_none()
                && store
                    .state()
                    .is_some_and(|saved| saved["managed"].is_object())
            {
                return Err("original pinned WAL lacks managed bootstrap binding".into());
            }
            if let Some(managed) = &original.managed {
                managed.validate()?;
                let latest: ServiceState = historical_scope(
                    legacy_version(
                        &store.state().ok_or("missing WAL state")?["runtime"]["manifest"]["version"],
                    ),
                    || {
                        serde_json::from_value(store.state().unwrap().clone())
                            .map_err(|e| e.to_string())
                    },
                )?;
                managed.validate_original_binding(
                    latest
                        .managed
                        .as_ref()
                        .ok_or("original managed WAL lost install binding")?,
                )?;
            }
        }
        let fresh = store.state().is_none();
        let mut state: ServiceState = if let Some(saved) = store.state() {
            let saved_state: ServiceState = historical_scope(
                legacy_version(&saved["runtime"]["manifest"]["version"]),
                || serde_json::from_value(saved.clone()).map_err(|e| e.to_string()),
            )?;
            if let Some(managed) = &saved_state.managed {
                managed.validate()?;
                if install.is_some_and(|(identity, _, _)| managed.identity() != identity) {
                    return Err("conflict: managed install identity differs".into());
                }
            } else if install.is_some() {
                return Err("permission_denied: existing unmanaged WAL cannot be rebound".into());
            }
            Self::restore(&store, &configured, saved, &catalog, &configured_reads)?
        } else {
            let mut state = ServiceState {
                work_admissions: BTreeMap::new(),
                work_origins: BTreeMap::new(),
                work_attempt_origin: None,
                work_retirements: BTreeMap::new(),
                browser_custody: Default::default(),
                gateway_origin: None,
                #[cfg(feature = "device")]
                receiver: receiver::ReceiverState::default(),
                managed: None,
                catalog_pin: catalog.pin().map(str::to_owned),
                contract_profile: catalog.contract_profile(),
                supervisor_reads: configured_reads,
                guest_read_attempts: BTreeMap::new(),
                guest_read_preparations: BTreeMap::new(),
                runtime: configured.clone(),
                router: Router::with_contract_profile(queue_capacity, catalog.contract_profile())?,
                completed_segments: Vec::new(),
                clock_anchor: None,
                dispatch_order: Vec::new(),
                dispatches: BTreeMap::new(),
                surface_epochs: BTreeMap::new(),
                staged_boundary: None,
                staged_heard_provenance: BTreeMap::new(),
                private_file_provenance: BTreeMap::new(),
                private_step_provenance: BTreeMap::new(),
                fenced_staged_prefix: None,
                surface_sequences: BTreeMap::new(),
                private_events: BTreeMap::new(),
                speech_temporal: speech_temporal::SpeechTemporal::default(),
                heard_pending: BTreeMap::new(),
                private_bindings: BTreeMap::new(),
            };
            let messages =
                crate::boundary::inbox_with_profile(&state.runtime.files, state.contract_profile)?;
            for index in &state.runtime.inbox_wakes {
                let message = &messages[*index as usize];
                let seq = state.runtime.next_source_seq;
                state.runtime.next_source_seq =
                    seq.checked_add(1).ok_or("source sequence exhausted")?;
                state.router.enqueue(json!({"source":state.runtime.manifest["id"],"kind":"runtime.inbox",
                    "seq":seq,"logical_time":state.runtime.time,"payload":{"index":index,"id":message["id"]},
                    "correlation_id":message["event"]["correlation_id"]}))?;
            }
            state
        };
        Self::validate_gateway_origin(&state, store.records(), gateway_origin.as_ref())?;
        let policy_adopted = state.gateway_origin != gateway_origin;
        state.gateway_origin = gateway_origin.clone();
        // Reconstruct from immutable initial intent order and committed call
        // order, never BTreeMap key order. Upgrade pre-order WALs atomically.
        let mut order = Vec::new();
        for action in setup["initial_actions"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(
                store
                    .records()
                    .iter()
                    .flat_map(|r| r["actions"].as_array().into_iter().flatten()),
            )
        {
            let id = action["id"]
                .as_str()
                .ok_or("missing ordered action id")?
                .to_owned();
            if order.contains(&id) {
                return Err("duplicate ordered action id".into());
            }
            order.push(id);
        }
        if state
            .runtime
            .pending_actions
            .keys()
            .any(|id| !order.contains(id))
            || state.dispatches.keys().any(|id| !order.contains(id))
            || (!state.dispatch_order.is_empty() && state.dispatch_order != order)
        {
            return Err("durable dispatch call order mismatch".into());
        }
        let mut normalized = policy_adopted && !fresh;
        if state.dispatch_order != order {
            state.dispatch_order = order;
            normalized = true;
        }
        // Restart has no live authenticated leases. Keep source highwaters but
        // never deliver queued old-owner observations into a fresh connection.
        if !state.private_events.is_empty() || !state.heard_pending.is_empty() {
            state.heard_pending.clear();
            let revoked = std::mem::take(&mut state.private_events);
            let attempted =
                historical_scope(legacy_version(&state.runtime.manifest["version"]), || {
                    Self::attempted_ordinals(&state)
                })?;
            state.router.retain_ordinals(|ordinal| {
                !revoked.contains_key(&ordinal) || attempted.contains(&ordinal)
            });
            normalized = true;
        }
        // Browser receiver receipts survive restart for metadata reconciliation,
        // never as entry/publication leases. Even an in-process caller retaining
        // the old SurfaceSession must not use it with this new runtime instance.
        for work in state.browser_custody.work.values_mut() {
            if !work.fenced {
                work.fenced = true;
                normalized = true;
            }
        }
        // Origin restart fences work even BEFORE request preparation/report
        // admission. Otherwise a pending request could acquire fresh adapter
        // epochs, or a retained old session could admit its first report.
        if !fresh {
            normalized |= Self::fence_browser_restart_attempt(&mut state);
        }
        let retired_origins: Vec<_> = state
            .runtime
            .pending_actions
            .iter()
            .filter(|(_, a)| a["capability"] == "intent.request" && a["args"]["kind"] == "do")
            .map(|(id, _)| id.clone())
            .chain(
                state
                    .dispatches
                    .iter()
                    .filter(|(_, d)| {
                        d.browser_origin.is_some()
                            || (d.intent["capability"] == "intent.request"
                                && d.intent["args"]["kind"] == "do")
                    })
                    .map(|(id, _)| id.clone()),
            )
            .collect();
        for id in retired_origins.into_iter().filter(|_| !fresh) {
            if let Some(d) = state.dispatches.get_mut(&id)
                && !d.stopped
            {
                d.stopped = true;
                normalized = true;
            }
            normalized |= state.browser_custody.retired_reports.insert(id);
        }
        // Report admission is not continuing permission to publish the original
        // provider result. A successor runtime may query the tombstone, but must
        // never dispatch even an already-journaled speech.work_result for it.
        for request in state.browser_custody.reports.keys() {
            normalized |= state
                .browser_custody
                .retired_reports
                .insert(request.clone());
        }
        let mut service = Self {
            surface_commit_gate: Default::default(),
            #[cfg(any(feature = "native-engine", feature = "device"))]
            recovery_finished: Default::default(),
            pending_surface_purges: Default::default(),
            #[cfg(feature = "device")]
            live_work_admissions: BTreeMap::new(),
            active_work_request: None,
            #[cfg(feature = "native-engine")]
            calibrated_native_prepare: false,
            #[cfg(feature = "device")]
            receiver_action_driver: None,
            gateway_origin,
            #[cfg(unix)]
            surface_attachments: BTreeMap::new(),
            clock_watch: Default::default(),
            policy_instance: {
                use std::io::Read;
                let mut bytes = [0u8; 32];
                std::fs::File::open("/dev/urandom")
                    .and_then(|mut f| f.read_exact(&mut bytes))
                    .ok()
                    .map(|()| hex::encode(bytes))
            },
            #[cfg(feature = "native-engine")]
            detached_execution: false,
            #[cfg(feature = "native-engine")]
            execution_sources: BTreeMap::new(),
            #[cfg(feature = "native-engine")]
            guest_read_live: BTreeMap::new(),
            #[cfg(feature = "native-engine")]
            guest_read_returns: BTreeMap::new(),
            #[cfg(all(test, feature = "native-engine"))]
            test_native_prepared: None,
            #[cfg(feature = "device")]
            manage_executing: false,
            #[cfg(feature = "device")]
            receiver_record_cache: std::sync::Mutex::new(None),
            #[cfg(test)]
            test_clock_sample: None,
            state,
            store,
            catalog,
            #[cfg(feature = "native-engine")]
            configured,
            #[cfg(feature = "native-engine")]
            native: None,
            #[cfg(feature = "native-engine")]
            entry_authority: None,
            #[cfg(feature = "native-engine")]
            app_guest_fault: native_engine::AppGuestFault::default(),
        };
        let upgrading = legacy_version(&service.state.runtime.manifest["version"])
            && service.state.runtime.unresolved_attempt.is_none();
        if preserve_original {
            if fresh || normalized || upgrading {
                return Err(
                    "original Work WAL requires ordinary recovery; retirement refused".into(),
                );
            }
            return Ok(service);
        }
        if !fresh && let Some((identity, operation_id, scope)) = install {
            // This is lookup-only for an existing managed service. Identity,
            // caller scope and cross-method ID conflicts must refuse BEFORE
            // tail repair, not only before the eventual receipt return.
            gate()?;
            service.managed_install_scoped(identity, operation_id, scope)?;
        }
        // All admission/restore checks precede repair, under this SAME file's
        // flock. The read-only completed constructor has no repair to finish.
        service.store.finish_recovery()?;
        if fresh && let Some((identity, operation_id, scope)) = install {
            // Even legacy hash migration must not precede the complete managed
            // bootstrap. The first durable frame owns the original install.
            gate()?;
            historical_scope(
                legacy_version(&service.state.runtime.manifest["version"]),
                || service.managed_install_scoped(identity, operation_id, scope),
            )?;
        }
        service.upgrade_hash_if_ready()?;
        if normalized && !upgrading {
            service.store.commit(
                &serde_json::to_value(&service.state).map_err(|e| e.to_string())?,
                None,
            )?;
        }
        // Existing-install admission is final before repair. A caller's reply
        // deadline must not retroactively turn admitted recovery into refusal.
        if install.is_none() && fresh {
            service.store.commit(
                &serde_json::to_value(&service.state).map_err(|e| e.to_string())?,
                None,
            )?;
        }
        #[cfg(feature = "native-engine")]
        if !fresh {
            service.terminalize_reopened_guest_reads()?;
        }
        #[cfg(feature = "device")]
        if !fresh {
            service.fence_reopened_receiver_actions()?;
        }
        Ok(service)
    }

    /// Number of durably failed guest attempts. Supervisor status, not a wire message.
    pub fn failed_attempts(&self) -> usize {
        self.store
            .records()
            .iter()
            .filter(|r| r["status"] == "aborted")
            .count()
    }

    /// The authenticated surface/router must have authorized external events
    /// before calling this internal coordinator seam.
    pub fn enqueue(&mut self, event: Value) -> Result<u64> {
        Self::check_work_event(&self.state, &event)?;
        if event["kind"].as_str().is_some_and(|kind| {
            kind.starts_with("runtime.")
                || kind == "action.outcome"
                || kind == "llm.reply"
                || crate::catalog::private_store_kind(kind)
                || self.catalog.single_owner(kind)
        }) {
            return Err("reserved runtime/inbox event cannot enter external event router".into());
        }
        let mut next = self.state.clone();
        let ordinal = next.router.enqueue(event)?;
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            None,
        )?;
        self.state = next;
        Ok(ordinal)
    }

    /// Gate shared by every live delivery path (ordinary and database).
    fn require_deliverable(&self) -> Result<()> {
        #[cfg(feature = "native-engine")]
        if self.detached_execution {
            return Err("runtime execution already reserved".into());
        }
        self.require_deliverable_inner()
    }
    fn require_deliverable_inner(&self) -> Result<()> {
        if self.code_pending() {
            return Err("installed code application pending".into());
        }
        #[cfg(feature = "device")]
        let stepping = self.receiver_step_active();
        #[cfg(not(feature = "device"))]
        let stepping = false;
        if stepping {
            if !self.managed_paused() {
                return Err("conflict".into());
            }
        } else {
            self.require_managed_running()?;
            if self.managed_paused() {
                return Err("runtime is paused".into());
            }
            #[cfg(feature = "device")]
            if self.receiver_pending_len() != 0 {
                return Err("manage boundary pending".into());
            }
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err(
                "unresolved engine attempt; authoritative outcome recovery required".into(),
            );
        }
        if !self.store.is_healthy() {
            return Err("runtime requires recovery before guest delivery".into());
        }
        Ok(())
    }

    /// Everything before guest entry: timers, router batch and the exact step
    /// inputs. Touches no durable state except due-timer wakes.
    fn begin_attempt(
        &mut self,
        context: &Value,
    ) -> Result<Option<(Value, Vec<Value>, ServiceState)>> {
        self.begin_attempt_batch(context, false)
    }

    fn begin_attempt_batch(
        &mut self,
        context: &Value,
        single_wake: bool,
    ) -> Result<Option<(Value, Vec<Value>, ServiceState)>> {
        self.refuse_unjoined_work()?;
        #[cfg(feature = "native-engine")]
        if self.entry_authority.is_some() {
            return Err("current entry authority required".into());
        }
        self.begin_attempt_batch_current(context, single_wake, &|| Ok(()))
    }

    fn begin_attempt_batch_current(
        &mut self,
        context: &Value,
        single_wake: bool,
        recheck: &dyn Fn() -> Result<()>,
    ) -> Result<Option<(Value, Vec<Value>, ServiceState)>> {
        self.guard_gateway_trace(&context["trace_id"])?;
        if context["boundary"].as_array().is_some_and(|changes| {
            changes
                .iter()
                .any(|change| change["method"] == guest_read::REPLY)
        }) {
            return Err("guest read replies require native custody".into());
        }
        self.expire_private_events(
            context["logical_time"]
                .as_u64()
                .ok_or("missing logical_time")?,
        )?;
        if !self.state.heard_pending.is_empty() {
            return Ok(None);
        }
        if !single_wake {
            self.queue_due_timers_inner(
                context["logical_time"]
                    .as_u64()
                    .ok_or("missing logical_time")?,
                recheck,
            )?;
        }
        let max_events = context["budgets"]["max_events"]
            .as_u64()
            .ok_or("missing max_events")?;
        let max_events = usize::try_from(max_events).map_err(|_| "max_events overflow")?;
        let events = self.state.router.batch(if single_wake {
            max_events.min(1)
        } else {
            max_events
        })?;
        if events.is_empty() {
            return Ok(None);
        }
        self.require_work_execution_supported()?;
        let mut next = self.state.clone();
        let mut inputs = context.clone();
        next.work_attempt_origin = if context["grants"]
            .as_array()
            .is_some_and(|g| g.iter().any(|g| g == "intent.request"))
        {
            self.work_origin()?
        } else {
            None
        };
        #[cfg(feature = "private-ownership-foundation")]
        self.private_step_note(&mut next, &events, context);
        if let Some(staged) = next.staged_boundary.take() {
            next.staged_heard_provenance.clear();
            let mut changes = staged.changes;
            changes.extend(
                inputs["boundary"]
                    .as_array()
                    .ok_or("missing boundary")?
                    .iter()
                    .cloned(),
            );
            inputs["boundary"] = json!(changes);
        }
        Self::check_work_inputs(&self.state, &events, &inputs)?;
        inputs["coglet"] = next.runtime.manifest["id"].clone();
        inputs["step"] = json!(next.runtime.step);
        inputs["previous"] = next.runtime.previous.clone();
        inputs["events"] = json!(events);
        self.check_calibrated_work_inputs(&inputs)?;
        Ok(Some((inputs, events, next)))
    }

    /// Host-side consequences of a recorded step, shared by all commit paths.
    fn consume_attempt(
        next: &mut ServiceState,
        events: &[Value],
        result: &Value,
        _before: &Snapshot,
    ) -> Result<()> {
        Self::retain_work_origins(next, &result["journal"])?;
        // Candidate predates the durable begin frame. Publish both boundaries
        // atomically with the actual outcome, not with successful engine entry.
        if let Some(managed) = &mut next.managed {
            managed.policy_begin()?;
            managed.policy_result(&result["journal"])?;
        }
        for action in result["journal"]["actions"]
            .as_array()
            .ok_or("missing committed actions")?
        {
            next.dispatch_order
                .push(action["id"].as_str().ok_or("missing action id")?.to_owned());
        }
        next.router.consume(events.len())?;
        #[cfg(feature = "device")]
        for action in result["journal"]["actions"]
            .as_array()
            .ok_or("missing committed actions")?
        {
            Self::reject_receiver_guest_collision(next, action)?;
        }
        next.private_events
            .retain(|_, lease| !events.iter().any(|event| event == &lease.event));
        #[cfg(feature = "device")]
        Self::receiver_finish_step(next, result, _before)?;
        Ok(())
    }

    pub fn run_next(&mut self, context: &Value, engine: &mut impl Engine) -> Result<Option<Value>> {
        if guest_read::selected(&self.state.runtime.manifest) {
            return Err("ABI 1.2 requires native execution custody".into());
        }
        if self.code_pending() {
            return Ok(None);
        }
        self.require_deliverable()?;
        let Some((inputs, events, mut next)) = self.begin_attempt(context)? else {
            return Ok(None);
        };
        let mut attempt = DurableAttempt {
            engine,
            store: &mut self.store,
            before: &self.state,
            work_origin: next.work_attempt_origin.clone(),
            entered: None,
            authorized: None,
        };
        let result = next.runtime.step(&inputs, &mut attempt);
        let entered = attempt.entered;
        if let Some(inputs) = entered {
            // Preserve durable begin counters even on post-entry/write failure.
            if let Some(saved) = self.store.state() {
                self.state = serde_json::from_value(saved.clone()).map_err(|e| e.to_string())?;
            }
            // Also retain the fence on post-engine validation/commit failures.
            self.state.runtime.unresolved_attempt = Some(inputs);
            self.state.fenced_staged_prefix = Some(
                self.state
                    .staged_boundary
                    .as_ref()
                    .map_or(0, |s| s.changes.len()),
            );
        }
        let result = result?;
        Self::consume_attempt(&mut next, &events, &result, &self.state.runtime.files)?;
        let logs = Self::take_step_logs(&mut next.runtime)?;
        self.store.commit_with_logs(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            Some(&result["journal"]),
            &logs,
        )?;
        self.state = next;
        Ok(Some(result))
    }

    /// The committed step's ordered appends, taken out of the runtime so they
    /// are handed to exactly one commit as explicit custody.
    pub(crate) fn take_step_logs(runtime: &mut Runtime) -> Result<crate::log_stream::Delta> {
        crate::log_stream::Delta::from_appends(&std::mem::take(&mut runtime.step_logs))
    }

    /// Atomically retain timer wake and shared source sequence before execution.
    /// A full router defers firing without discarding or reordering admitted input.
    pub fn queue_due_timers(&mut self, now: u64) -> Result<()> {
        #[cfg(feature = "native-engine")]
        if self.entry_authority.is_some() {
            return Err("use queue_due_timers_current without service custody".into());
        }
        self.queue_due_timers_inner(now, &|| Ok(()))
    }

    pub(crate) fn queue_due_timers_inner(
        &mut self,
        now: u64,
        recheck: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        #[cfg(feature = "device")]
        let stepping = self.receiver_step_active();
        #[cfg(not(feature = "device"))]
        let stepping = false;
        if !stepping {
            self.require_managed_running()?;
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("timers deferred until attempt reconciliation".into());
        }
        if now < self.state.runtime.time {
            return Err("runtime clock rollback".into());
        }
        let mut next = self.state.clone();
        let mut due: Vec<_> = next
            .runtime
            .pending_timers
            .values()
            .filter(|timer| timer["at"].as_u64().unwrap() <= now)
            .cloned()
            .collect();
        due.sort_by_key(|timer| {
            (
                timer["at"].as_u64().unwrap(),
                timer["id"].as_str().unwrap().to_owned(),
            )
        });
        let mut changed = false;
        for timer in due {
            if next.router.events().any(|event| {
                event["kind"] == "runtime.timer" && event["payload"]["id"] == timer["id"]
            }) {
                continue;
            }
            if next.router.is_full() {
                break;
            }
            let seq = next.runtime.next_source_seq;
            next.runtime.next_source_seq =
                seq.checked_add(1).ok_or("runtime source seq exhausted")?;
            next.router
                .enqueue(json!({"source":next.runtime.manifest["id"],
                "kind":"runtime.timer","seq":seq,"logical_time":now,
                "payload":{"id":timer["id"],"at":timer["at"]},"correlation_id":timer["id"]}))?;
            changed = true;
        }
        if changed {
            next.runtime.time = now;
            if let Some(staged) = &mut next.staged_boundary {
                staged.runtime.time = now;
                staged.runtime.next_source_seq = next.runtime.next_source_seq;
            }
            recheck()?;
            self.store.commit(
                &serde_json::to_value(&next).map_err(|e| e.to_string())?,
                None,
            )?;
            self.state = next;
        }
        Ok(())
    }

    /// Persist a trailing boundary and any new inbox wakes in one transaction.
    /// Seals this trace segment: promotion/new recording must carry host state.
    pub fn seal_boundary(
        &mut self,
        trace_id: &Value,
        logical_time: u64,
        changes: &[Value],
    ) -> Result<Value> {
        if guest_read::selected(&self.state.runtime.manifest) {
            return Err("guest read archive is private".into());
        }
        self.seal_boundary_inner(trace_id, logical_time, changes)
    }

    /// Seal the current ABI 1.2 segment after checking private-data release
    /// authority for its coglet and trace. Staged replies retain native custody.
    pub fn seal_guest_read_boundary(
        &mut self,
        trace_id: &Value,
        logical_time: u64,
        changes: &[Value],
        authorize: &dyn Fn(&Value, &Value) -> Result<()>,
    ) -> Result<Value> {
        if !guest_read::selected(&self.state.runtime.manifest) {
            return Err("guest read profile required".into());
        }
        validate("correlation-id", trace_id)?;
        authorize(&self.state.runtime.manifest["id"], trace_id)?;
        self.seal_boundary_inner(trace_id, logical_time, changes)
    }

    fn seal_boundary_inner(
        &mut self,
        trace_id: &Value,
        logical_time: u64,
        changes: &[Value],
    ) -> Result<Value> {
        self.refuse_unjoined_work()?;
        self.guard_gateway_trace(trace_id)?;
        if changes
            .iter()
            .any(|change| change["method"] == guest_read::REPLY)
        {
            return Err("guest read replies require native custody".into());
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("unresolved attempt prevents sealing".into());
        }
        let old_count = crate::boundary::inbox_with_profile(
            &self.state.runtime.files,
            self.state.contract_profile,
        )?
        .len();
        let mut next = self.state.clone();
        // Both terminal receipts and ordinary authenticated hub.inbox appends
        // reserve their wake while staging. Sealing must queue only appends
        // supplied by this call, not duplicate already durable queued wakes.
        let staged_count = next
            .staged_boundary
            .as_ref()
            .map(|s| {
                s.changes
                    .iter()
                    .filter(|c| {
                        matches!(
                            c["method"].as_str(),
                            Some("runtime.receipt" | "hub.inbox" | guest_read::REPLY)
                        )
                    })
                    .count()
            })
            .unwrap_or(0);
        let mut all_changes = next
            .staged_boundary
            .take()
            .map(|s| s.changes)
            .unwrap_or_default();
        all_changes.extend_from_slice(changes);
        let record = next
            .runtime
            .seal_boundary_inner(trace_id, logical_time, &all_changes)?;
        let messages =
            crate::boundary::inbox_with_profile(&next.runtime.files, next.contract_profile)?;
        for message in &messages[old_count + staged_count..] {
            let seq = next.runtime.next_source_seq;
            next.runtime.next_source_seq =
                seq.checked_add(1).ok_or("runtime source seq exhausted")?;
            next.router.enqueue(json!({"source":next.runtime.manifest["id"],"kind":"runtime.inbox",
                "seq":seq,"logical_time":logical_time,"payload":{"index":message["index"],"id":message["id"]},
                "correlation_id":message["event"]["correlation_id"]}))?;
        }
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            Some(&record),
        )?;
        self.state = next;
        Ok(record)
    }

    /// Sticky containment refuses all history exports, even on device-less
    /// reopen or after a code cut. Another archive API grants no disclosure.
    pub(crate) fn require_uncontained_browser_export(&self) -> Result<()> {
        if self.state.browser_custody.contained {
            return Err("permission_denied".into());
        }
        Ok(())
    }
    pub fn queued(&self) -> usize {
        self.state.router.len()
    }
    /// Generic journal access excludes contained browser and private ABI 1.2 histories.
    /// `guest_read_records` separately authorizes ABI 1.2, never browser export.
    pub fn records(&self) -> &[Value] {
        if self.state.browser_custody.contained
            || guest_read::selected(&self.state.runtime.manifest)
            || self
                .state
                .completed_segments
                .iter()
                .any(|segment| guest_read::selected(&segment.initial_setup["manifest"]))
        {
            return &[];
        }
        self.store.records()
    }

    /// Read the durable ABI 1.2 journal for one authorized trace.
    pub fn guest_read_records(
        &self,
        trace_id: &Value,
        authorize: &dyn Fn(&Value, &Value) -> Result<()>,
    ) -> Result<&[Value]> {
        self.require_uncontained_browser_export()?;
        validate("correlation-id", trace_id)?;
        let mut offset = 0;
        for segment in &self.state.completed_segments {
            if &segment.trace_id == trace_id
                && guest_read::selected(&segment.initial_setup["manifest"])
            {
                authorize(&segment.initial_setup["manifest"]["id"], trace_id)?;
                return Ok(&self.store.records()[offset..segment.end]);
            }
            offset = segment.end;
        }
        let runtime = &self.state.runtime;
        if !guest_read::selected(&runtime.manifest) || runtime.trace_id.as_ref() != Some(trace_id) {
            return Err("unknown guest read segment".into());
        }
        authorize(&runtime.manifest["id"], trace_id)?;
        Ok(&self.store.records()[offset..])
    }
}

/// Data-only conformance engine; usage is scripted, NOT real Wasm measurement.
pub struct MockEngine {
    script: Value,
}
impl MockEngine {
    pub fn new(script: Value) -> Self {
        Self { script }
    }
}
impl Engine for MockEngine {
    fn execute(&mut self, _inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
        for call in self.script["calls"].as_array().ok_or("missing calls")? {
            let raw = if let Some(raw) = call["argument_hex"].as_str() {
                hex::decode(raw).map_err(|e| e.to_string())?
            } else {
                cbor(&call["argument"])?
            };
            let result = host.import(call["op"].as_str().ok_or("missing op")?, &raw)?;
            if call["result"] != result {
                return Err(format!(
                    "script host result mismatch: got {result}, expected {}",
                    call["result"]
                ));
            }
        }
        for (path, bytes) in self.script["writes"].as_object().ok_or("missing writes")? {
            host.guest_write(
                path,
                &hex::decode(bytes.as_str().ok_or("invalid write bytes")?)
                    .map_err(|e| e.to_string())?,
            )?;
        }
        validate("usage", &self.script["usage"])?;
        let failure = match self.script["termination"].as_str() {
            Some("committed") => None,
            Some("aborted") => {
                validate("failure", &self.script["failure"])?;
                Some(self.script["failure"].clone())
            }
            _ => return Err("invalid mock termination".into()),
        };
        Ok(EngineReport {
            usage: self.script["usage"].clone(),
            failure,
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Runtime {
    initial_setup: Value,
    #[serde(default)]
    contract_profile: crate::ContractProfile,
    // Archive observation only; never authority to admit a live database.
    #[serde(default)]
    db_revision: Option<u64>,
    #[serde(default)]
    unresolved_attempt: Option<Value>,
    #[serde(default)]
    retained_blobs: serde_json::Map<String, Value>,
    files: Snapshot,
    manifest: Value,
    step: u64,
    time: u64,
    previous: Value,
    // The WAL owns journal history. Repeating it inside every state frame would
    // make durable storage quadratic and eventually exceed transaction bounds.
    // Metadata/preflight clones share these immutable bytes. Only append needs
    // copy-on-write isolation; neither serialization nor the public slice changes.
    #[serde(skip)]
    records: std::sync::Arc<Vec<Value>>,
    ledger: EffectLedger,
    #[serde(default, skip_serializing_if = "guest_read::Ledger::is_empty")]
    reads: guest_read::Ledger,
    inbox_wakes: VecDeque<u64>,
    pending_llm: BTreeMap<String, Value>,
    pending_timers: BTreeMap<String, Value>,
    pending_actions: BTreeMap<String, Value>,
    next_source_seq: u64,
    sealed: bool,
    trace_id: Option<Value>,
    /// Ordered `/logs` appends of the most recent committed step; handed to the
    /// WAL with that step's record. Never serialized into state frames.
    #[serde(skip)]
    pub(crate) step_logs: Vec<crate::LogAppend>,
}
impl Runtime {
    pub fn from_fixture(setup: &Value) -> Result<Self> {
        // Select the manifest ABI independently of the Surface wire profile.
        // The private historical reader alone can reconstruct legacy pins.
        let contract_profile = crate::ContractProfile::from_setup(setup)?;
        if guest_read::selected(&setup["manifest"]) {
            guest_read::manifest(contract_profile, &setup["manifest"])?;
            if setup.get("initial_db_revision").is_some() {
                return Err("combined database and guest read profiles are unsupported".into());
            }
        } else if contract_profile == crate::ContractProfile::Surface01 {
            if database_version(&setup["manifest"]["version"]) {
                validate("database::db-manifest", &setup["manifest"])?;
            } else {
                validate("manifest", &setup["manifest"])?;
            }
        } else {
            contract_profile.validate_manifest(&setup["manifest"])?;
        }
        let files = Snapshot::new(
            serde_json::from_value(setup["initial_files"].clone()).map_err(|e| e.to_string())?,
        )?;
        files.validate_work_executor(&setup["manifest"]["id"])?;
        let code = hex::decode(
            files
                .files()
                .get("/code/bin/step.wasm")
                .ok_or("missing step.wasm")?,
        )
        .map_err(|e| e.to_string())?;
        let provenance = hex::decode(
            files
                .files()
                .get("/code/build/provenance.cbor")
                .ok_or("missing build provenance")?,
        )
        .map_err(|e| e.to_string())?;
        let provenance = crate::profile_codec::decode_build_record(&provenance)?;
        if provenance["rewritten_sha256"] != digest(&code) {
            return Err("provenance code mismatch".into());
        }
        validate("effect-ledger", &setup["initial_effect_ids"])?;
        for kind in ["actions", "timers", "llm_requests"] {
            let ids = setup["initial_effect_ids"][kind].as_array().unwrap();
            if ids
                .windows(2)
                .any(|pair| pair[0].as_str().unwrap() >= pair[1].as_str().unwrap())
            {
                return Err("effect ledger must be sorted and duplicate-free".into());
            }
        }
        let ledger: EffectLedger = serde_json::from_value(setup["initial_effect_ids"].clone())
            .map_err(|e| e.to_string())?;
        let mut pending_llm = BTreeMap::new();
        for request in setup["initial_llm_requests"]
            .as_array()
            .ok_or("missing initial_llm_requests")?
        {
            contract_profile.validate("llm-request", request)?;
            let id = request["id"].as_str().unwrap();
            if !ledger["llm_requests"].contains(id)
                || pending_llm.insert(id.into(), request.clone()).is_some()
            {
                return Err("invalid initial LLM request ledger".into());
            }
        }
        let inbox = crate::boundary::inbox_with_profile(&files, contract_profile)?;
        let inbox_wakes: VecDeque<u64> =
            serde_json::from_value(setup["initial_inbox_wakes"].clone())
                .map_err(|e| e.to_string())?;
        let mut previous_index = None;
        for index in &inbox_wakes {
            if *index >= inbox.len() as u64
                || previous_index.is_some_and(|previous| previous >= *index)
            {
                return Err("invalid initial inbox wakes".into());
            }
            previous_index = Some(*index);
        }
        let mut pending_timers = BTreeMap::new();
        for timer in setup["initial_timers"]
            .as_array()
            .ok_or("missing initial_timers")?
        {
            validate("timer-request", timer)?;
            let id = timer["id"].as_str().unwrap();
            if !ledger["timers"].contains(id)
                || pending_timers.insert(id.into(), timer.clone()).is_some()
            {
                return Err("invalid initial timer ledger".into());
            }
        }
        let mut pending_actions = BTreeMap::new();
        // abi.step fixture setup predates trace headers and omits this field.
        // Trace import must require it explicitly before using this setup seam.
        let empty_actions = json!([]);
        for action in setup
            .get("initial_actions")
            .unwrap_or(&empty_actions)
            .as_array()
            .ok_or("invalid initial_actions")?
        {
            contract_profile.validate("action", action)?;
            let id = action["id"].as_str().unwrap();
            if action["coglet"] != setup["manifest"]["id"]
                || !ledger["actions"].contains(id)
                || pending_actions.insert(id.into(), action.clone()).is_some()
                || inbox.iter().any(|message| {
                    matches!(
                        message["event"]["kind"].as_str(),
                        Some("action.outcome" | "runtime.action_rejected")
                    ) && message["event"]["payload"]["id"] == id
                })
            {
                return Err("invalid initial pending action ledger".into());
            }
        }
        let db_revision = setup
            .get("initial_db_revision")
            .map(|value| value.as_u64().ok_or("invalid initial database revision"))
            .transpose()?;
        let reads: guest_read::Ledger = if let Some(state) = setup.get("initial_reads") {
            if !guest_read::selected(&setup["manifest"]) {
                return Err("guest read ledger requires ABI 1.2".into());
            }
            serde_json::from_value(state.clone()).map_err(|_| "invalid initial read ledger")?
        } else {
            Default::default()
        };
        let owner = &setup["manifest"]["id"];
        reads.validate(owner)?;
        for message in inbox
            .iter()
            .filter(|message| message["event"]["kind"] == guest_read::REPLY)
        {
            let event = &message["event"];
            let id = event["payload"]["id"]
                .as_str()
                .ok_or("missing initial read ID")?;
            if !guest_read::selected(&setup["manifest"])
                || event["source"] != *owner
                || message["id"] != guest_read::inbox_identity(owner, id)?
                || !reads.ids.contains(id)
                || reads.pending.contains_key(id)
            {
                return Err("invalid initial guest read terminal or tombstone".into());
            }
        }
        let mut runtime = Self {
            contract_profile,
            db_revision,
            initial_setup: json!({"manifest":setup["manifest"],"initial_files":setup["initial_files"],
                "initial_effect_ids":setup["initial_effect_ids"],"initial_actions":setup.get("initial_actions").unwrap_or(&empty_actions),
                "initial_inbox_wakes":setup["initial_inbox_wakes"],"initial_timers":setup["initial_timers"],
                "initial_llm_requests":setup["initial_llm_requests"]}),
            retained_blobs: serde_json::Map::new(),
            files,
            manifest: setup["manifest"].clone(),
            step: 0,
            time: 0,
            previous: Value::Null,
            records: Default::default(),
            ledger,
            reads,
            inbox_wakes,
            pending_llm,
            pending_timers,
            pending_actions,
            unresolved_attempt: None,
            next_source_seq: 0,
            sealed: false,
            trace_id: None,
            step_logs: Vec::new(),
        };
        if !runtime.reads.is_empty() {
            runtime.initial_setup["initial_reads"] = json!(runtime.reads);
        }
        if let Some(revision) = db_revision {
            runtime.initial_setup["initial_db_revision"] = json!(revision);
        }
        // Keep normalized setup bytes unchanged for legacy/default callers.
        if contract_profile != crate::ContractProfile::Surface01 {
            runtime.initial_setup["contract_profile"] =
                serde_json::to_value(contract_profile).map_err(|e| e.to_string())?;
        }
        Ok(runtime)
    }

    /// Compute an attempted step. No dispatch occurs here. Integration with the
    /// durable store must commit returned state + record before external effects.
    pub fn step(&mut self, inputs: &Value, engine: &mut impl Engine) -> Result<Value> {
        self.step_logs.clear();
        if legacy_version(&self.manifest["version"]) && !hash_upgrade::historical() {
            return Err("historical runtime requires hash upgrade before guest execution".into());
        }
        if self.unresolved_attempt.is_some() {
            return Err(
                "unresolved engine attempt; authoritative outcome recovery required".into(),
            );
        }
        let mut pinned_inputs = inputs.clone();
        if let Some(metadata) = engine.metadata() {
            pinned_inputs["engine"] = metadata;
        }
        let inputs = &pinned_inputs;
        if self.sealed {
            return Err("trace is sealed; start a new segment".into());
        }
        validate("correlation-id", &inputs["trace_id"])?;
        if self
            .trace_id
            .as_ref()
            .is_some_and(|id| id != &inputs["trace_id"])
        {
            return Err("trace identity changed".into());
        }
        if inputs["coglet"] != self.manifest["id"]
            || inputs["step"] != self.step
            || inputs["previous"] != self.previous
        {
            return Err("step identity/chain mismatch".into());
        }
        let time = inputs["logical_time"]
            .as_u64()
            .ok_or("missing logical_time")?;
        if time < self.time {
            return Err("runtime clock rollback".into());
        }
        validate("budgets", &inputs["budgets"])?;
        let budgets = &inputs["budgets"];
        for key in [
            "compute",
            "memory_pages",
            "wall_time_us",
            "max_events",
            "host_bytes",
        ] {
            if budgets[key].as_u64() > self.manifest["budgets"][key].as_u64() {
                return Err("effective budget exceeds manifest".into());
            }
        }
        if budgets["compute_mode"] != self.manifest["budgets"]["compute_mode"] {
            return Err("compute mode changed".into());
        }
        let events = inputs["events"].as_array().ok_or("missing events")?;
        if events.is_empty() || events.len() as u64 > budgets["max_events"].as_u64().unwrap() {
            return Err("invalid event batch size".into());
        }
        for event in events {
            if event["kind"] == guest_read::REPLY {
                return Err("guest read replies require an inbox wake".into());
            }
            self.contract_profile.validate("event", event)?;
        }
        let before_hash = self.files.tree_hash()?;
        let (
            input,
            mut inbox_wakes,
            mut pending_llm,
            mut pending_actions,
            mut next_source_seq,
            reads,
        ) = self.stage_boundary(inputs["boundary"].as_array().ok_or("missing boundary")?)?;
        let inbox_wake_count = inbox_wakes.len();
        let inbox = crate::boundary::inbox_with_profile(&input, self.contract_profile)?;
        let mut pending_timers = self.pending_timers.clone();
        for event in events {
            if event["source"] == inputs["coglet"] {
                next_source_seq = next_source_seq.max(
                    event["seq"]
                        .as_u64()
                        .unwrap()
                        .checked_add(1)
                        .ok_or("runtime source seq exhausted")?,
                );
            }
            if event["kind"] == "runtime.timer" {
                let id = event["payload"]["id"].as_str().ok_or("missing timer ID")?;
                let timer = pending_timers
                    .remove(id)
                    .ok_or("timer wake has no committed pending request")?;
                if event["source"] != inputs["coglet"]
                    || event["correlation_id"] != timer["id"]
                    || event["payload"] != json!({"id":timer["id"],"at":timer["at"]})
                    || timer["at"].as_u64().unwrap() > time
                    || event["logical_time"].as_u64().unwrap() > time
                {
                    return Err("timer wake mismatch or not due".into());
                }
            }
            if event["kind"] == "runtime.inbox" {
                let index = event["payload"]["index"]
                    .as_u64()
                    .ok_or("invalid inbox wake index")?;
                if inbox_wakes.pop_front() != Some(index) {
                    return Err("inbox wake absent or out of order".into());
                }
                let message = &inbox[index as usize];
                if event["source"] != inputs["coglet"]
                    || event["payload"] != json!({"index":index,"id":message["id"]})
                    || event["correlation_id"] != message["event"]["correlation_id"]
                {
                    return Err("inbox wake mismatch".into());
                }
            }
        }
        let mut host = StepHost::new(
            input.clone(),
            self.ledger.clone(),
            inputs,
            self.contract_profile,
        );
        let read_profile = guest_read::selected(&self.manifest);
        if read_profile {
            let context =
                guest_read::Context::parse(&inputs["read_context"], &inputs["coglet"], time)?;
            // Like live admission, replay must account for every materialized
            // wake because the guest can read the entire inbox file.
            if context.sources.is_empty() && inbox_wake_count != 1 {
                return Err(
                    "empty guest read authority requires exactly one pending inbox wake".into(),
                );
            }
            if context.code_hash
                != digest(&crate::filesystem::decode_hex(
                    self.files
                        .files()
                        .get("/code/bin/step.wasm")
                        .ok_or("missing step code")?,
                )?)
                || context.manifest_hash != digest(&cbor(&self.manifest)?)
            {
                return Err("guest read context differs from execution pins".into());
            }
            host.read_context = Some(context);
            host.reads = reads.clone();
        } else if inputs.get("read_context").is_some() {
            return Err("guest read context outside ABI 1.2".into());
        }
        engine.admit(inputs, &host)?;
        self.unresolved_attempt = Some(inputs.clone());
        let mut report = engine.execute(inputs, &mut host)?;
        validate("usage", &report.usage)?;
        if report.failure.is_none() {
            for (field, kind) in [
                ("compute", "compute"),
                ("memory_pages", "memory"),
                ("wall_time_us", "wall"),
                ("host_bytes", "host_bytes"),
            ] {
                if report.usage[field].as_u64().unwrap() > budgets[field].as_u64().unwrap() {
                    report.failure = Some(json!({"kind":kind,"error":{
                        "code":if kind == "wall" { "deadline_exceeded" } else { "resource_exhausted" },
                        "message":format!("step {field} budget exhausted"),"retryable":false}}));
                    break;
                }
            }
        }
        let committed = report.failure.is_none();
        let output = if committed {
            host.files.clone()
        } else {
            input.clone()
        };
        // A recorded ABI 0.2 record re-enters here only to be re-derived from
        // its ordinary host calls (offline/durable reconstruction).
        let recorded_database = database_version(&inputs["version"]);
        let observation = if recorded_database {
            None
        } else {
            engine.database_observation(committed)?
        };
        let raw_code_hash = || {
            Ok::<_, String>(digest(&crate::filesystem::decode_hex(
                self.files
                    .files()
                    .get("/code/bin/step.wasm")
                    .ok_or("missing /code/bin/step.wasm")?,
            )?))
        };
        #[cfg(feature = "native-engine")]
        let code_hash = if legacy_version(&self.manifest["version"]) {
            // Historical snapshots may contain now-forbidden .git components;
            // no current filesystem mount is needed for offline reconstruction.
            raw_code_hash()?
        } else {
            self.files
                .decoded_fs()?
                .blob_hash("/code/bin/step.wasm")
                .map_err(|e| e.to_string())?
                .to_owned()
        };
        #[cfg(not(feature = "native-engine"))]
        let code_hash = raw_code_hash()?;
        let mut record = json!({
            "version":if observation.is_some() { "1.1" } else { if legacy_version(&self.manifest["version"]) { "0.1" } else { "1.0" } },
            "trace_id":inputs["trace_id"], "coglet":inputs["coglet"],
            "step":self.step,"logical_time":time,"seed":inputs["seed"],"previous":self.previous,
            "code_hash":code_hash,
            "manifest_hash":digest(&cbor(&self.manifest)?),"before_hash":before_hash,
            "input_hash":input.tree_hash()?,"output_hash":output.tree_hash()?,
            "engine":inputs["engine"],"budgets":budgets,"grants":inputs["grants"],
            "events":events,"boundary":inputs["boundary"],"calls":if observation.is_some() { vec![] } else { host.calls.clone() },"actions":if committed { host.actions.clone() } else { vec![] },
            "timers":if committed { host.timers.clone() } else { vec![] },
            "llm_requests":if committed { host.llm_requests.clone() } else { vec![] },
            "logs":if committed { host.logs.clone() } else { vec![] },
            "input_files":input.files(),"output_files":output.files(),"usage":report.usage,
            "status":if report.failure.is_some() { "aborted" } else { "committed" }
        });
        if read_profile {
            if observation.is_some() || recorded_database {
                return Err("combined database and guest read profiles are unsupported".into());
            }
            record["version"] = json!(guest_read::VERSION);
            record["read_context"] = inputs["read_context"].clone();
        }
        if let Some(failure) = report.failure {
            record["failure"] = failure;
        }
        let mut raw_record = None;
        if let Some(observation) = observation {
            // Native 0.2 record: calls stay native values; the JSON record is
            // only the projection derived from the final exact bytes.
            for (key, value) in [
                ("db_before", observation.db_before),
                ("db_after", observation.db_after),
                ("db_schema_version", observation.schema_version),
            ] {
                record[key] = json!(value);
            }
            record["db_catalog_hash"] = json!(observation.catalog_hash);
            let mut native = profile_value(&record, 0)?;
            let coglet_types::Value::Map(entries) = &mut native else {
                return Err("database record is not a map".into());
            };
            let calls = entries
                .iter_mut()
                .find(|(k, _)| matches!(k, coglet_types::Value::Text(t) if t == "calls"))
                .ok_or("missing calls")?;
            calls.1 = coglet_types::Value::Array(observation.calls);
            let hash = digest(&coglet_types::encode_profile(&coglet_types::Value::Map(
                entries.clone(),
            ))?);
            entries.push((
                coglet_types::Value::Text("record_hash".into()),
                coglet_types::Value::Text(hash),
            ));
            let raw = if self.contract_profile == crate::ContractProfile::Surface01 {
                hash_upgrade::encode_database(&native)?
            } else {
                crate::profile_codec::encode(
                    self.contract_profile.rule("database::db-step-record"),
                    &native,
                )?
            };
            record = crate::journal::database_projection_with_profile(&raw, self.contract_profile)?;
            raw_record = Some(raw);
        } else if recorded_database {
            // Host-owned state was re-derived from the recorded ordinary calls.
            // Everything derivable must agree with the (already hash-checked)
            // projection before it is adopted as this runtime's record.
            let recorded = inputs;
            let mut derived = record.clone();
            derived["version"] = inputs["version"].clone();
            for key in [
                "version",
                "trace_id",
                "coglet",
                "step",
                "logical_time",
                "seed",
                "previous",
                "code_hash",
                "manifest_hash",
                "before_hash",
                "input_hash",
                "output_hash",
                "engine",
                "budgets",
                "grants",
                "events",
                "boundary",
                "actions",
                "timers",
                "llm_requests",
                "logs",
                "input_files",
                "output_files",
                "usage",
                "status",
            ] {
                if recorded.get(key) != derived.get(key) {
                    return Err(format!(
                        "recorded database step differs from host state: {key}"
                    ));
                }
            }
            if recorded.get("failure") != derived.get("failure") {
                return Err("recorded database failure differs".into());
            }
            record = recorded.clone();
        } else {
            record["record_hash"] = Value::String(crate::cbor_digest(&record)?);
            guest_read::record(self.contract_profile, "step-record", &record)?;
        }
        let mut result = json!({"state_hash":record["output_hash"],"record_hash":record["record_hash"],"journal":record});
        if let Some(raw) = raw_record {
            result["record_raw"] = json!(hex::encode(raw));
        }
        self.previous = record["record_hash"].clone();
        self.trace_id = Some(inputs["trace_id"].clone());
        self.files = output;
        self.inbox_wakes = inbox_wakes;
        self.reads = if committed { host.reads } else { reads };
        if committed {
            self.step_logs = std::mem::take(&mut host.log_stream);
            self.ledger = host.ledger;
            for request in host.llm_requests {
                pending_llm.insert(request["id"].as_str().unwrap().into(), request);
            }
            for timer in host.timers {
                pending_timers.insert(timer["id"].as_str().unwrap().into(), timer);
            }
            for action in host.actions {
                // Calibrated Work completion retires only its original scheduled
                // timeout. The journal and effect-ID ledger retain the evidence.
                if action["capability"] == "intent.complete"
                    && let Some(id) = action["args"]["request"].as_str()
                    && let Some(raw) = self
                        .files
                        .files()
                        .get(coglet_types::work_clock::PROJECTION_PATH)
                    && let Some(rows) = coglet_types::work_clock::RequestClocks::decode(
                        &hex::decode(raw).map_err(|e| e.to_string())?,
                    )
                    && let Some(row) = rows.requests.get(id)
                    && row.body["kind"] == "ask"
                    && [
                        "request", "owner", "executor", "turn", "call", "epoch", "deadline",
                    ]
                    .iter()
                    .all(|k| row.body[k] == action["args"][k])
                    && action["correlation_id"] == row.correlation
                    && pending_timers
                        .get(id)
                        .is_some_and(|t| t["at"] == action["deadline"])
                {
                    pending_timers.remove(id);
                }
                pending_actions.insert(action["id"].as_str().unwrap().into(), action);
            }
        }
        self.pending_actions = pending_actions;
        self.pending_timers = pending_timers;
        self.next_source_seq = next_source_seq;
        self.pending_llm = pending_llm;
        self.time = time;
        if database_version(&record["version"]) {
            self.db_revision = Some(record["db_after"].as_u64().ok_or("missing DB revision")?);
        }
        self.step = self.step.checked_add(1).ok_or("step counter exhausted")?;
        std::sync::Arc::make_mut(&mut self.records).push(record);
        self.unresolved_attempt = None;
        Ok(result)
    }

    fn validate_recovered(&self, records: &[Value]) -> Result<()> {
        self.files.validate_work_executor(&self.manifest["id"])?;
        for (hash, bytes) in &self.retained_blobs {
            let raw = hex::decode(bytes.as_str().ok_or("invalid retained blob")?)
                .map_err(|e| e.to_string())?;
            if &digest(&raw) != hash {
                return Err("retained blob digest mismatch".into());
            }
        }
        let derived = Self::reconstruct(&self.initial_setup, records)?;
        if self.contract_profile != derived.contract_profile
            || self.files != derived.files
            || self
                .db_revision
                .is_some_and(|revision| Some(revision) != derived.db_revision)
            || self.manifest != derived.manifest
            || self.ledger != derived.ledger
            || self.reads != derived.reads
            || self.inbox_wakes != derived.inbox_wakes
            || self.pending_actions != derived.pending_actions
            || self.pending_llm != derived.pending_llm
            || self.pending_timers != derived.pending_timers
            || self.next_source_seq < derived.next_source_seq
        {
            return Err("recovered host state differs from journal reconstruction".into());
        }
        // Revalidate semantic host-state constraints; a valid WAL checksum does
        // not establish that decoded pending work or pins are self-consistent.
        let mut recovered = json!({"manifest":self.manifest,"contract_profile":self.contract_profile,"initial_files":self.files.files(),
            "initial_effect_ids":self.ledger,"initial_inbox_wakes":self.inbox_wakes,
            "initial_timers":self.pending_timers.values().collect::<Vec<_>>(),
            "initial_actions":self.pending_actions.values().collect::<Vec<_>>(),
            "initial_llm_requests":self.pending_llm.values().collect::<Vec<_>>() });
        if guest_read::selected(&self.manifest) {
            recovered["initial_reads"] = json!(self.reads);
        }
        Self::from_fixture(&recovered)?;
        let mut previous = Value::Null;
        let mut count = 0u64;
        let mut output_hash = None;
        let mut time = 0;
        let mut sealed = false;
        for record in records {
            if self.trace_id.as_ref() != Some(&record["trace_id"]) {
                return Err("recovered trace identity mismatch".into());
            }
            if sealed
                || record["coglet"] != self.manifest["id"]
                || record["previous"] != previous
                || record["logical_time"].as_u64().unwrap() < time
                || output_hash
                    .as_ref()
                    .is_some_and(|hash| hash != &record["before_hash"])
            {
                return Err("recovered journal chain mismatch".into());
            }
            time = record["logical_time"].as_u64().unwrap();
            output_hash = Some(record["output_hash"].clone());
            if record.get("step").is_some() {
                if record["step"] != count {
                    return Err("recovered step counter mismatch".into());
                }
                count = count.checked_add(1).ok_or("step counter exhausted")?;
                previous = record["record_hash"].clone();
            } else {
                sealed = true;
            }
        }
        if self.step != count
            || self.previous != previous
            || self.time < time
            || self.sealed != sealed
            || output_hash.is_some_and(|hash| hash != self.files.tree_hash().unwrap_or_default())
        {
            return Err("recovered runtime/journal head mismatch".into());
        }
        Ok(())
    }

    /// Boundary-staged step inputs. An empty boundary applies nothing, so it
    /// copies only the state a step consumes instead of cloning the whole
    /// runtime (manifest, previous record, ledger, timers) first.
    fn stage_boundary(&self, changes: &[Value]) -> Result<StagedBoundaryInputs> {
        if changes.is_empty() {
            return Ok((
                self.files.clone(),
                self.inbox_wakes.clone(),
                self.pending_llm.clone(),
                self.pending_actions.clone(),
                self.next_source_seq,
                self.reads.clone(),
            ));
        }
        let mut staged = self.clone();
        staged.apply_boundary_changes(changes)?;
        Ok((
            staged.files,
            staged.inbox_wakes,
            staged.pending_llm,
            staged.pending_actions,
            staged.next_source_seq,
            staged.reads,
        ))
    }

    // Apply only to a private candidate; callers publish it after validation and
    // persistence. This seam assumes authenticated hub/surface admission.
    fn apply_boundary_changes(&mut self, changes: &[Value]) -> Result<()> {
        for change in changes {
            let old_count =
                crate::boundary::inbox_with_profile(&self.files, self.contract_profile)?.len();
            self.files = crate::boundary::apply_with_profile(
                &self.files,
                change,
                &self.manifest["id"],
                self.contract_profile,
            )?;
            let messages = crate::boundary::inbox_with_profile(&self.files, self.contract_profile)?;
            for message in &messages[old_count..] {
                let event = &message["event"];
                if event["source"] == self.manifest["id"] {
                    self.next_source_seq = self.next_source_seq.max(
                        event["seq"]
                            .as_u64()
                            .unwrap()
                            .checked_add(1)
                            .ok_or("runtime source seq exhausted")?,
                    );
                }
                if matches!(
                    event["kind"].as_str(),
                    Some("runtime.action_rejected" | "action.outcome")
                ) {
                    let id = event["payload"]["id"].as_str().unwrap();
                    let action = self
                        .pending_actions
                        .remove(id)
                        .ok_or("terminal message has no pending action")?;
                    if event["correlation_id"] != action["correlation_id"]
                        || event["payload"]["correlation_id"] != action["correlation_id"]
                        || (event["kind"] == "runtime.action_rejected"
                            && event["source"] != self.manifest["id"])
                        || (event["kind"] == "action.outcome"
                            && event["source"] != self.manifest["id"]
                            && !event["source"].as_str().unwrap().starts_with("surface:"))
                    {
                        return Err("terminal message correlation/source mismatch".into());
                    }
                }
                if event["kind"] == guest_read::REPLY {
                    if !guest_read::selected(&self.manifest) {
                        return Err("read reply outside ABI 1.2".into());
                    }
                    let id = event["payload"]["id"].as_str().ok_or("missing read ID")?;
                    let read = self
                        .reads
                        .pending
                        .remove(id)
                        .ok_or("read reply has no pending request")?;
                    let request = read.request()?;
                    if event["source"] != self.manifest["id"]
                        || event["correlation_id"] != request.correlation_id
                        || change["audit_id"] != message["id"]
                        || message["id"] != guest_read::inbox_identity(&self.manifest["id"], id)?
                        || (event["payload"]["ok"] == true
                            && event["logical_time"].as_u64().is_none_or(|time| {
                                time >= request.deadline.min(read.source.expires)
                            }))
                    {
                        return Err("read reply binding mismatch".into());
                    }
                }
                if event["kind"] == "llm.reply" {
                    let id = event["payload"]["request_id"].as_str().unwrap();
                    let request = self
                        .pending_llm
                        .remove(id)
                        .ok_or("LLM reply has no committed pending request")?;
                    if request["correlation_id"] != event["correlation_id"] {
                        return Err("LLM reply correlation mismatch".into());
                    }
                }
            }
            self.inbox_wakes
                .extend((old_count as u64)..(messages.len() as u64));
        }
        Ok(())
    }

    /// Seal an archive segment with durable mutations but NO guest attempt. The
    /// coordinator must commit this returned state and record before ack/export.
    pub fn seal_boundary(
        &mut self,
        trace_id: &Value,
        logical_time: u64,
        changes: &[Value],
    ) -> Result<Value> {
        if guest_read::selected(&self.manifest) {
            return Err("guest read archive is private".into());
        }
        self.seal_boundary_inner(trace_id, logical_time, changes)
    }

    fn seal_boundary_inner(
        &mut self,
        trace_id: &Value,
        logical_time: u64,
        changes: &[Value],
    ) -> Result<Value> {
        validate("correlation-id", trace_id)?;
        if self.unresolved_attempt.is_some() {
            return Err("unresolved attempt prevents sealing".into());
        }
        if self.trace_id.as_ref().is_some_and(|id| id != trace_id) {
            return Err("trace identity changed".into());
        }
        if self.sealed || changes.is_empty() || logical_time < self.time {
            return Err("sealed/empty/nonmonotonic trailing boundary".into());
        }
        let mut next = self.clone();
        next.apply_boundary_changes(changes)?;
        let database = database_version(&self.manifest["version"]);
        let mut record = json!({"version":self.manifest["version"],"trace_id":trace_id,"coglet":self.manifest["id"],
            "previous":self.previous,"logical_time":logical_time,"boundary":changes,
            "before_hash":self.files.tree_hash()?,"output_hash":next.files.tree_hash()?,"output_files":next.files.files()});
        record["record_hash"] = json!(digest(&cbor(&record)?));
        guest_read::record(
            self.contract_profile,
            if database {
                "database::db-boundary-record"
            } else {
                "boundary-record"
            },
            &record,
        )?;
        next.sealed = true;
        next.trace_id = Some(trace_id.clone());
        next.time = logical_time;
        std::sync::Arc::make_mut(&mut next.records).push(record.clone());
        *self = next;
        Ok(record)
    }

    /// Generic journal access excludes private ABI 1.2 histories.
    pub fn records(&self) -> &[Value] {
        if guest_read::selected(&self.manifest) {
            return &[];
        }
        &self.records[..]
    }

    /// Re-execute a journal with a pinned engine/program. Only recorded step
    /// inputs are passed to the engine, NEVER output files or recorded returns.
    /// This has no dispatch or live-provider/surface callback path.
    pub fn replay(&mut self, records: &[Value], engine: &mut impl Engine) -> Result<Vec<String>> {
        self.clone().replay_in_place(records, engine)
    }

    fn replay_in_place(
        &mut self,
        records: &[Value],
        engine: &mut impl Engine,
    ) -> Result<Vec<String>> {
        let mut hashes = Vec::new();
        for record in records {
            let is_step = record.get("step").is_some();
            guest_read::record(
                self.contract_profile,
                if is_step {
                    "step-record"
                } else {
                    "boundary-record"
                },
                record,
            )?;
            let mut unhashed = record.clone();
            unhashed.as_object_mut().unwrap().remove("record_hash");
            if record["record_hash"] != digest(&cbor(&unhashed)?) {
                return Err("replay record checksum mismatch".into());
            }
            if is_step && record["status"] == "committed" {
                for field in ["compute", "memory_pages", "host_bytes", "wall_time_us"] {
                    if record["usage"][field].as_u64() > record["budgets"][field].as_u64() {
                        return Err("replay committed record exceeds observed budget".into());
                    }
                }
            }
            if !is_step {
                let actual = self.seal_boundary_inner(
                    &record["trace_id"],
                    record["logical_time"].as_u64().unwrap(),
                    record["boundary"].as_array().unwrap(),
                )?;
                if actual != *record {
                    return Err("replay boundary mismatch".into());
                }
                hashes.push(actual["output_hash"].as_str().unwrap().into());
                continue;
            }
            let mut inputs = serde_json::Map::new();
            for key in [
                "trace_id",
                "coglet",
                "step",
                "logical_time",
                "seed",
                "previous",
                "engine",
                "budgets",
                "grants",
                "events",
                "boundary",
            ] {
                inputs.insert(key.into(), record[key].clone());
            }
            if let Some(context) = record.get("read_context") {
                inputs.insert("read_context".into(), context.clone());
            }
            let result = self.step(&Value::Object(inputs), engine)?;
            // Wall duration is a host observation, not deterministic guest
            // state. Both executions independently enforced their wall limits.
            // Compare every other field, including deterministic usage counters,
            // effects, failure and snapshots; validate the ORIGINAL checksum
            // above and retain its identity for the next recorded chain link.
            let mut actual = result["journal"].clone();
            let mut expected = record.clone();
            for value in [&mut actual, &mut expected] {
                value.as_object_mut().unwrap().remove("record_hash");
                value["usage"]
                    .as_object_mut()
                    .unwrap()
                    .remove("wall_time_us");
            }
            if actual != expected {
                return Err(format!("replay mismatch at step {}", record["step"]));
            }
            self.previous = record["record_hash"].clone();
            hashes.push(result["state_hash"].as_str().unwrap().into());
        }
        Ok(hashes)
    }
}
