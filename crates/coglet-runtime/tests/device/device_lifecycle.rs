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

// Keep shared fixtures in this scope: browser harness consumers and the existing
// support modules depend on these private builders. Define timed! before users.
include!("../support/device_lifecycle_fixture.rs");
const NATIVE: bool = cfg!(feature = "native-engine");
fn native_compute_mode() -> String {
    #[cfg(feature = "native-engine")]
    {
        coglet_engine_wamr::COMPUTE_MODE.into()
    }
    #[cfg(not(feature = "native-engine"))]
    {
        "fixture.interpreter".into()
    }
}

#[cfg(feature = "native-engine")]
#[path = "../support/database_receiver.rs"]
mod database_receiver;

#[path = "../support/browser_joined.rs"]
mod browser_joined;
#[cfg(target_os = "linux")]
#[path = "../support/browser_registration.rs"]
mod browser_registration;

#[cfg(target_os = "linux")]
#[path = "../support/work_retirement_store.rs"]
mod work_retirement_store;
// Keep the finite composition positives in the existing required native Linux
// lifecycle CI invocation. The standalone target also executes on macOS (the outer
// Linux gate here is NOT credited as Apple execution).
#[cfg(all(target_os = "linux", feature = "native-engine"))]
#[path = "multi_adapter_daemon.rs"]
mod multi_adapter_daemon;

#[path = "../support/incoming_action_listener.rs"]
mod incoming_listener;
#[cfg(target_os = "linux")]
#[path = "../support/installed_basis.rs"]
mod installed_basis;
#[cfg(target_os = "linux")]
#[path = "../support/patch_receipt_custody.rs"]
mod patch_receipt_custody;
#[cfg(target_os = "linux")]
#[path = "../support/device_receiver.rs"]
mod receiver_tests;
#[cfg(target_os = "linux")]
#[path = "../support/retired_receipt.rs"]
mod retired_receipt;
#[cfg(target_os = "linux")]
#[path = "../support/wal_readiness.rs"]
mod wal_readiness;
#[cfg(target_os = "linux")]
#[path = "../support/wal_snapshot.rs"]
mod wal_snapshot;
#[cfg(target_os = "linux")]
use wal_readiness::{wait_wal_code_fence_released, wal_code_fence_released};

#[cfg(target_os = "linux")]
#[path = "../support/generation_lifetime.rs"]
mod generation_lifetime;
#[cfg(target_os = "linux")]
#[path = "../support/installed_push_cases.rs"]
mod installed_push_cases;
#[cfg(target_os = "linux")]
#[path = "../support/preinstall_cancel.rs"]
mod preinstall_cancel;
// M1b.1 shadow-turn skeleton. Its two named tests share this file's real iroh/cogletd
// fixture (Env, MockHub, ChildGuard), so the module lives here instead of a standalone
// tests/shadow_turn.rs that would need a verbatim copy of that fixture.
#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[path = "../support/shadow_turn.rs"]
mod shadow_turn;

// ---- tests ---------------------------------------------------------------

#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[path = "../support/policy_producers.rs"]
mod policy_producers;
#[cfg(target_os = "linux")]
#[path = "../support/restart_adapter.rs"]
mod restart_adapter;
#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[path = "../support/restart_admission.rs"]
mod restart_admission;

#[path = "../support/lifecycle_authority_cases.rs"]
mod lifecycle_authority_cases;

#[path = "../support/lifecycle_artifact_cases.rs"]
mod lifecycle_artifact_cases;

#[path = "../support/lifecycle_daemon_cases.rs"]
mod lifecycle_daemon_cases;

#[path = "../support/lifecycle_patch_recovery_cases.rs"]
mod lifecycle_patch_recovery_cases;

#[path = "../support/lifecycle_patch_crash_cases.rs"]
mod lifecycle_patch_crash_cases;

#[path = "../support/lifecycle_receipt_cases.rs"]
mod lifecycle_receipt_cases;
