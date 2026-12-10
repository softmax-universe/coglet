//! Authenticated router→device lifecycle. Authority and accepted refs are never
//! inferred from a remote proof. Boot admission precedes daemon readiness.
#[path = "../device_adapters.rs"]
mod device_adapters;
#[cfg(all(test, feature = "native-engine"))]
#[path = "../device_entry_authority_tests.rs"]
mod entry_authority_tests;
#[cfg(unix)]
#[path = "../work_barrier_endpoint.rs"]
mod work_barrier_endpoint;
#[path = "../work_retirement_device.rs"]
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
#[path = "../browser_provider_device.rs"]
mod browser_provider_device;
#[path = "../browser_registration.rs"]
mod browser_registration;
use device_adapters::validate_adapters;
#[path = "../code_recovery.rs"]
mod code_recovery;
#[cfg(unix)]
#[path = "../gateway_readiness.rs"]
mod gateway_readiness;
#[path = "../installed_patch_basis.rs"]
mod installed_patch_basis;
#[path = "../manage_patch_receiver.rs"]
mod manage_patch_receiver;
pub use installed_patch_basis::{InstalledManifestAdmission, InstalledPatchBasis};
#[cfg(feature = "private-ownership-foundation")]
#[path = "../private_publication.rs"]
mod private_publication;
#[cfg(all(test, feature = "private-ownership-foundation"))]
#[path = "../private_publication_tests.rs"]
mod private_publication_tests;
#[cfg(feature = "private-ownership-foundation")]
#[path = "../private_transfer.rs"]
mod private_transfer;
#[path = "../producer_ops.rs"]
mod producer_ops;
#[cfg(unix)]
pub use gateway_readiness::{GatewayReadiness, ReadinessEndpoint, ReadinessProfile, ServingGuard};
#[cfg(feature = "private-ownership-foundation")]
pub use private_transfer::{PrivateExportPermit, PrivateState, PrivateStatus};
#[cfg(all(test, feature = "private-ownership-foundation"))]
#[path = "../private_transfer_tests.rs"]
mod private_transfer_tests;
#[path = "../receipt.rs"]
mod receipt;
#[cfg(test)]
#[path = "../retired_custody_tests.rs"]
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
#[path = "../manage_control.rs"]
mod manage_control;
#[path = "../manage_tail.rs"]
mod manage_tail;
#[cfg(test)]
#[path = "../manage_tail_tests.rs"]
mod manage_tail_tests;
pub use manage_control::ManageLimits;
#[cfg(test)]
#[path = "../manage_control_tests.rs"]
mod manage_control_tests;
#[cfg(all(test, feature = "private-ownership-foundation"))]
#[path = "../private_read_tests.rs"]
mod private_read_tests;

#[cfg(test)]
#[path = "../managed_catalog_tests.rs"]
mod managed_catalog_tests;
#[cfg(test)]
#[path = "../wal_handler_admission_tests.rs"]
mod wal_handler_admission_tests;

#[path = "../receiver_action_authority.rs"]
mod receiver_action_authority;
#[path = "../receiver_action_relay.rs"]
mod receiver_action_relay;
#[path = "../receiver_actions.rs"]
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

#[cfg(feature = "native-engine")]
#[path = "../receiver_database.rs"]
mod receiver_database;
#[cfg(feature = "native-engine")]
pub use receiver_database::ReceiverDatabase;

struct Inner {
    transcript_export: crate::transcript_export::Slot,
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

#[path = "../transcript_export_device.rs"]
mod transcript_export_device;
pub use transcript_export_device::TranscriptExportGuard;
mod adapters;
mod config;
mod construction;
mod lifecycle;
mod presence;
mod recovery;
mod service;
mod support;

pub use config::{AdapterConfig, DeviceConfig, TargetPin, TrustedExtensionCatalogPin};
use support::*;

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
