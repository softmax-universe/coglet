//! Execution API and shared coordinator state.
//!
//! State definitions stay here so existing execution adapters and tests retain
//! their private access. Focused child modules implement construction, recovery,
//! delivery, and deterministic runtime transitions without changing this API.

mod runtime_history;
mod runtime_setup;
mod runtime_step;
mod service_delivery;
mod service_open;
mod service_restore;
#[cfg(all(test, feature = "device"))]
#[path = "../transcript_export_chain_tests.rs"]
mod transcript_export_chain_tests;

use crate::guest_read;
use crate::{DurableStore, Router, TrustedExtensionCatalog};
#[cfg(all(test, feature = "device", feature = "native-engine"))]
#[path = "../device_start_tests.rs"]
mod device_start_tests;
#[cfg(all(test, feature = "device", feature = "native-engine"))]
#[path = "../device_stop_retry_tests.rs"]
mod device_stop_retry_tests;
#[path = "../gateway_origin.rs"]
mod gateway_origin;
#[cfg(test)]
#[path = "../gateway_origin_tests.rs"]
mod gateway_origin_tests;
#[path = "../hash_upgrade.rs"]
pub(crate) mod hash_upgrade;
#[cfg(test)]
#[path = "../hash_upgrade_tests.rs"]
mod hash_upgrade_tests;
#[cfg(test)]
#[path = "../wal_admission_tests.rs"]
mod wal_admission_tests;
pub use gateway_origin::GatewayOriginPin;
use hash_upgrade::{database_version, historical_scope, legacy_version};
#[cfg(feature = "native-engine")]
#[path = "../guest_read_return.rs"]
pub(crate) mod guest_read_return;
#[cfg(feature = "native-engine")]
#[path = "../guest_read_service.rs"]
mod guest_read_service;
#[cfg(all(test, feature = "native-engine"))]
#[path = "../guest_read_tests.rs"]
mod guest_read_tests;
#[path = "../supervisor_reads.rs"]
mod supervisor_reads;
use crate::{EffectLedger, Result, Snapshot, StepHost, cbor, digest, profile_value, validate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

#[path = "../work_retirement.rs"]
mod work_retirement;
pub use work_retirement::{WorkRetirementBinding, WorkRetirementReceipt};
#[path = "../work_origin.rs"]
mod work_origin;
use work_origin::WorkOrigin;
#[path = "../work_execution_admission.rs"]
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

#[path = "../clock.rs"]
mod clock;
#[cfg(all(test, feature = "native-engine"))]
#[path = "../work_guest_wasi_tests.rs"]
mod work_guest_wasi_tests;
#[cfg(feature = "device")]
pub(crate) use clock::BrowserClockEpoch;
#[cfg(unix)]
pub(crate) use clock::continuous_micros;
pub use clock::{RuntimeClockObservation, supervisor_clock_sample};

#[cfg(test)]
#[path = "../log_stream_tests.rs"]
mod log_stream_tests;

#[cfg(test)]
#[path = "../log_stream_forgery_tests.rs"]
mod log_stream_forgery_tests;

#[cfg(test)]
#[path = "../boundary_stage_tests.rs"]
mod boundary_stage_tests;
#[cfg(all(unix, feature = "browser-provider-native"))]
#[path = "../browser_child_control.rs"]
mod browser_child_control;
#[cfg(all(unix, feature = "browser-provider-native"))]
#[path = "../browser_original_control.rs"]
pub mod browser_original_control;
#[cfg(feature = "device")]
#[path = "../browser_private.rs"]
mod browser_private;
#[cfg(feature = "device")]
#[path = "../browser_provider.rs"]
mod browser_provider;
#[cfg(all(unix, feature = "browser-provider-native"))]
#[path = "../browser_provider_host.rs"]
pub mod browser_provider_host;
#[cfg(all(unix, feature = "browser-provider-native"))]
#[path = "../browser_provider_ingress.rs"]
pub mod browser_provider_ingress;
#[cfg(all(unix, feature = "browser-provider-native"))]
#[path = "../browser_provider_media.rs"]
pub mod browser_provider_media;
#[cfg(all(unix, feature = "browser-provider-native"))]
#[path = "../browser_provider_native.rs"]
pub mod browser_provider_native;
#[cfg(all(
    test,
    unix,
    feature = "native-engine",
    feature = "browser-provider-native"
))]
#[path = "../browser_provider_signed_fixture.rs"]
mod browser_provider_signed_fixture;
#[cfg(feature = "device")]
#[path = "../browser_report.rs"]
mod browser_report;
#[cfg(feature = "device")]
#[path = "../browser_result.rs"]
mod browser_result;
#[cfg(feature = "device")]
#[path = "../browser_router_session.rs"]
pub(crate) mod browser_router_session;
#[cfg(feature = "device")]
#[path = "../browser_runtime.rs"]
mod browser_runtime;
#[cfg(feature = "native-engine")]
#[path = "../database_replay.rs"]
mod database_replay;
#[cfg(feature = "native-engine")]
#[path = "../database_service.rs"]
pub mod database_service;
#[path = "../dispatch.rs"]
mod dispatch;
#[cfg(test)]
#[path = "../heard_deadline_tests.rs"]
mod heard_deadline_tests;
#[path = "../live_heard.rs"]
mod live_heard;
mod local_slow_route;
#[path = "../managed.rs"]
mod managed;
#[cfg(all(test, feature = "private-ownership-foundation"))]
#[path = "../private_admission_tests.rs"]
mod private_admission_tests;
#[path = "../private_read.rs"]
mod private_read;
#[cfg(all(test, feature = "device"))]
#[path = "../private_store_tests.rs"]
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
#[path = "../detached.rs"]
mod detached;

#[cfg(feature = "native-engine")]
#[path = "../native_authority.rs"]
mod native_authority;
#[cfg(feature = "native-engine")]
#[path = "../native_engine.rs"]
pub mod native_engine;
#[path = "../playback.rs"]
mod playback;
#[cfg(feature = "private-ownership-foundation")]
#[path = "../private_ingress.rs"]
pub(crate) mod private_ingress;
#[cfg(feature = "device")]
#[path = "../receiver.rs"]
pub(crate) mod receiver;
#[path = "../recovery.rs"]
mod recovery;
#[path = "../speech_temporal.rs"]
mod speech_temporal;
#[path = "../surface_events.rs"]
mod surface_events;
#[path = "../trace.rs"]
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
    #[cfg(feature = "private-ownership-foundation")]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    private_ingress_receipts: BTreeMap<String, private_ingress::PrivateIngressReceipt>,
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
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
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

#[cfg(test)]
#[path = "../wal_runtime_growth_tests.rs"]
mod wal_runtime_growth_tests;

/// Serial durable coordinator. Admission and consumption commit host metadata
/// together with files/journal; dispatchers may observe only committed state.
pub struct RuntimeService {
    #[cfg(feature = "device")]
    pub(crate) transcript_export: crate::transcript_export::Slot,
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
    #[cfg(feature = "native-engine")]
    native_stopping: std::sync::Arc<std::sync::atomic::AtomicBool>,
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
