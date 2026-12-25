//! Product-neutral runtime. Guest code never receives native surface handles.
// Without `device`, most of the service layer has no caller; lint it in the `device` build.
#![cfg_attr(
    not(feature = "device"),
    allow(dead_code, unused_imports, unused_variables, unreachable_code)
)]
#[cfg(all(feature = "integration-test-support", not(debug_assertions)))]
compile_error!("integration-test-support is fixture-only and forbidden in release builds");
mod admission;
pub use admission::{admit_manifest, admit_manifest_with_profile, admit_module};
mod boundary;
pub mod browser_work;
pub mod intercept;
pub mod intercept_chain;

use coglet_extension_catalog::catalog;
pub mod cogent_namespace;
pub use execution::cogent_messages::{CogentMessages, MessageClock, MessageServices, MessageStore};
mod contract_profile;
pub use coglet_extension_catalog::{ContractProfile, TrustedExtensionCatalog, cbor};
use coglet_extension_catalog::{cbor_digest, cbor_size, profile_value};
pub use contract_profile::ContractProfileExt;
#[cfg(feature = "device")]
mod device;
#[cfg(all(feature = "device", unix))]
pub mod router_service;
#[cfg(all(feature = "device", feature = "native-engine"))]
pub use device::ReceiverDatabase;
#[cfg(feature = "device")]
pub use device::{
    AdapterConfig, DeviceConfig, DeviceHandler, DynamicTargetPolicy, InstalledManifestAdmission,
    InstalledPatchBasis, MAX_CODE_BYTES, ManageLimits, TargetPin, TrustedExtensionCatalogPin,
    WorkRetirementAdmission,
};
#[cfg(all(feature = "device", unix))]
pub use device::{
    GatewayReadiness, ReadinessEndpoint, ReadinessProfile, ServingGuard, VerifiedWorkBarrier,
    WorkBarrierEndpoint, WorkBarrierProfile, WorkBarrierWorker,
};
#[cfg(feature = "private-ownership-foundation")]
pub use device::{PrivateExportPermit, PrivateState, PrivateStatus};
#[cfg(feature = "private-ownership-foundation")]
pub use execution::PrivateIngressState;
#[cfg(feature = "private-ownership-foundation")]
pub use execution::private_ingress::{PrivateIngressContext, PrivateIngressReceipt};
#[cfg(feature = "private-ownership-foundation")]
mod receiver_publication;
#[cfg(feature = "device")]
pub use policy_local::{PrincipalBinding, ProducerProfile, StopPlan};
#[cfg(feature = "private-ownership-foundation")]
pub use receiver_publication::{
    PublicationSource, ReceiverPublicationApply, ReceiverPublicationAuthority,
    ReceiverPublicationRequest,
};
#[cfg(feature = "native-engine")]
pub mod database;
#[cfg(all(test, feature = "native-engine"))]
#[path = "../tests/support/database_fixture.rs"]
mod database_fixture;
mod entry_authority;
mod execution;
pub use entry_authority::{RuntimeEntryApply, RuntimeEntryAuthority};
use execution::hash_upgrade;
pub mod ffi;
mod filesystem;
mod guest_read;
mod heard;
mod host;
pub mod invoke_budget;
mod journal;
mod log_stream;
mod state_store;
#[cfg(feature = "trace-store")]
pub mod trace;
pub use log_stream::{LogAppend, MAX_ENTRY_BYTES};
pub mod mail_routing;
pub mod many_bodies;
#[cfg(unix)]
pub mod mcp_connector;
#[cfg(unix)]
mod native_mcp;
mod output_lease;
mod phase_evidence;
#[cfg(feature = "device")]
mod policy_local;
pub mod presence;
#[cfg(feature = "device")]
mod receiver_action_driver;
// Embedded builds omit Proto's transport dependencies but share its closed vocabulary.
use coglet_types::retired_method;
mod router;
pub mod session_taint;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
pub mod socket;
mod surface;
pub mod task_scope;
#[cfg(feature = "device")]
mod transcript_export;
#[cfg(feature = "device")]
pub use device::TranscriptExportGuard;
#[cfg(feature = "device")]
pub use transcript_export::TranscriptExportPin;
#[cfg(feature = "wasmtime-engine")]
pub mod wasmtime_engine;
#[cfg(all(unix, feature = "browser-provider-native"))]
pub use execution::browser_original_control::{
    NativeBrowserChildControl, NativeBrowserControlHandle, NativeBrowserOriginalControlPeer,
    NativeBrowserTerminalReceipt,
};
#[cfg(all(unix, feature = "browser-provider-native"))]
pub use execution::browser_provider_host::{
    InstalledBrowserProvider, InstalledBrowserPublication, NativeBrowserSpeechWork,
};
#[cfg(all(unix, feature = "browser-provider-native"))]
pub use execution::browser_provider_ingress::{
    NativeBrowserCallReceipt, NativeBrowserRequestProof,
};
#[cfg(all(unix, feature = "browser-provider-native"))]
pub use execution::browser_provider_media::NativeBrowserMediaCommand;
#[cfg(all(unix, feature = "browser-provider-native"))]
pub use execution::browser_provider_native::{
    NativeBrowserOriginalCall, NativeBrowserProviderConnection, NativeBrowserProviderWriter,
};
#[cfg(feature = "native-engine")]
pub use execution::guest_read_return::{
    GuestCameraReadOrigin, GuestCameraReadReturnBoundary, GuestReadOrigin, GuestReadReturnBoundary,
    GuestReadReturnCancellation, GuestReadReturnConsumer, GuestReadReturnRelease,
};
#[cfg(feature = "native-engine")]
pub use execution::native_engine::{NativeEngine, NativeSchedule};

pub use execution::SessionTaintPolicy;
#[cfg(feature = "portable-engine")]
pub use execution::portable_engine::PortableEngine;
pub use execution::{BrowserProviderRoute, BrowserTerminal, BrowserTerminalReason};
pub use execution::{
    CheckpointChange, Engine, EngineReport, GatewayOriginPin, HostedDispatch, MockEngine, Runtime,
    RuntimeService,
};
pub use execution::{ClockMode, RuntimeClockObservation, StateSnapshot, supervisor_clock_sample};
pub use execution::{WorkRetirementBinding, WorkRetirementReceipt};
/// Encoded trusted-local Work recovery file/frame ceiling. Full original signed
/// install history embeds code bytes; this is not the ordinary Work wire limit.
pub const MAX_WORK_RECOVERY_BYTES: usize = 32 * 1024 * 1024;
mod clock_watch;
pub use clock_watch::{RuntimeClockSource, RuntimeWorkObservation};
#[cfg(feature = "device")]
mod work_execution_clock;
pub use filesystem::{Snapshot, digest, valid_path};
pub use host::{EffectLedger, StepHost};
pub use journal::DurableStore;
pub use output_lease::{LeaseState, OutputGate};
pub use presence::{DeliveredCheckIn, ForwardedPresenceRequest, PresenceSnapshot, PresenceTracker};
pub use router::Router;
pub use state_store::StateStore;
pub use surface::{SURFACE_MAX_FRAME, SurfaceBinding, SurfaceSession};
#[cfg(feature = "device")]
pub use work_execution_clock::WorkExecutionEvidence;

use serde_json::Value;

pub type Result<T> = std::result::Result<T, String>;

mod profile_codec;

fn validate_current_json(rule: &str, value: &Value) -> Result<()> {
    // Both schema crates re-export the same ciborium::Value. JSON's map keys
    // are unique text; profile_value preserves integer/depth rejection and the
    // selected schema validator still checks the full profile and shape.
    coglet_types::validate(rule, &profile_value(value, 0)?)
}

pub fn validate(rule: &str, value: &Value) -> Result<()> {
    let abi = matches!(
        rule,
        "manifest"
            | "trace"
            | "step-record"
            | "boundary-record"
            | "abi::manifest"
            | "abi::trace"
            | "abi::step-record"
            | "abi::boundary-record"
    ) || rule.starts_with("database::");
    if (rule == "boundary-change"
        && !hash_upgrade::historical()
        && !(hash_upgrade::recovering_manage() && value["method"] == "debug.write"))
        || (rule == "hub-request"
            && value["method"]
                .as_str()
                .is_some_and(|m| m.starts_with("manage.")))
        || (rule == "hub-request"
            && value["method"] == "hub.install"
            && value["params"]["initial"].is_string())
        || (rule == "hub-status" && value.get("live_tree").is_some())
        || (abi && !(hash_upgrade::historical() && hash_upgrade::legacy_version(&value["version"])))
    {
        validate_current_json(rule, value)
    } else {
        // Current admission and selected surface02 roots use the current codec;
        // only explicitly scoped retained artifacts use private historical rules.
        profile_codec::validate(rule, &profile_value(value, 0)?)
    }
}

#[cfg(test)]
mod direct_profile_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn direct_current_validation_matches_strict_wire_acceptance() {
        let fixtures: Value =
            serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
        fn collect(value: &Value, values: &mut Vec<Value>) {
            match value {
                Value::Object(map) => {
                    if map.contains_key("version") {
                        values.push(value.clone());
                    }
                    for child in map.values() {
                        collect(child, values);
                    }
                }
                Value::Array(array) => {
                    for child in array {
                        collect(child, values);
                    }
                }
                _ => {}
            }
        }
        let mut values = vec![
            json!(null),
            json!([]),
            json!({"version":"1.0"}),
            json!({"version":"0.1"}),
            json!(1.5),
            json!(u64::MAX),
            json!(i64::MIN),
        ];
        collect(&fixtures, &mut values);
        let mut accepted = 0;
        for rule in [
            "manifest",
            "step-record",
            "boundary-record",
            "trace",
            "database::db-step-record",
        ] {
            for value in &values {
                let old = cbor(value).and_then(|raw| coglet_types::decode(rule, &raw).map(|_| ()));
                let direct = validate_current_json(rule, value);
                assert_eq!(direct.is_ok(), old.is_ok(), "{rule}");
                accepted += usize::from(direct.is_ok());
            }
        }
        assert!(
            accepted > 0,
            "differential corpus must exercise valid current roots"
        );
    }

    #[test]
    fn streamed_cbor_hash_matches_independent_profile_encoder() {
        for value in [
            json!(null),
            json!({"é":u64::MAX,"z":i64::MIN,"a":[true,false,null,"x".repeat(100000)]}),
            json!({"files":{"/code/bin/step.wasm":"ab".repeat(1000000)}}),
        ] {
            let reference =
                coglet_types::encode_profile(&profile_value(&value, 0).unwrap()).unwrap();
            assert_eq!(cbor_digest(&value).unwrap(), digest(&reference));
        }
        assert!(cbor_digest(&json!(1.5)).is_err());
        let mut nested = json!(null);
        for _ in 0..=coglet_types::MAX_DEPTH {
            nested = json!([nested]);
        }
        assert!(cbor_digest(&nested).is_err());
    }
}
#[cfg(feature = "integration-test-support")]
pub use device::private_publication_tests::sole_store as sole_store_publication_scenarios;
#[cfg(feature = "integration-test-support")]
pub use execution::transcript_export_chain_tests;
