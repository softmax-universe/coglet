//! Normal-library local custody composition. Real signed install, compiled guest,
//! negotiated SurfaceSessions and opaque receipt import. Browser responses and
//! authenticated peering ingress are trusted-host fixtures, NOT native enrollment,
//! a remote evidence transport, provider disclosure or the full L3 fault matrix.
#![cfg(all(
    feature = "private-ownership-foundation",
    feature = "optimizer-operator"
))]
use super::*;
use coglet_hub::work_router::{AdapterEpoch, AdapterNow};
use coglet_hub::{
    Store,
    memory_boundary::Witness,
    peering::{
        AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin, PeeringLimits,
        RouteAdmissionInput,
    },
    work_router::{Ingested, WitnessPin, WorkClock, WorkLink, WorkRole},
};
use coglet_runtime::{NativeEngine, RuntimeService, SurfaceBinding, SurfaceSession, cbor, digest};
use coglet_types::browser_work::{BROWSER_PIN, BrowserBinding, INTENT_PIN, SUMMARY};
#[path = "browser_adapter_completion.rs"]
mod adapter_completion;
#[path = "browser_joined/admission.rs"]
mod admission;
#[path = "browser_joined/completion.rs"]
mod completion;
#[path = "browser_joined/execution.rs"]
mod execution;
#[path = "browser_joined_face.rs"]
mod face;
#[path = "browser_joined_faults.rs"]
mod faults;
#[path = "browser_joined/helpers.rs"]
mod helpers;
#[path = "browser_local_controls.rs"]
mod local_controls;
#[path = "browser_joined/receiver.rs"]
mod receiver;
#[path = "browser_joined/setup.rs"]
mod setup;
#[path = "browser_store_window_controls.rs"]
mod store_window_controls;
use helpers::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires COGLET_BROWSER_WORK_WASM from check.py; explicit local custody composition"]
async fn browser_store_authorization_highwater() {
    for stage in ["prepare", "pending", "write", "physical", "expiry"] {
        run_compiled_browser_case(Some(&json!({"clock_stage":stage}))).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires COGLET_BROWSER_WORK_WASM from check.py; explicit local custody composition"]
async fn signed_compiled_browser_joins_opaque_store_custody() {
    run_compiled_browser_case(None).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires compiled browser; installed receiver clock/ack custody only"]
async fn browser_installed_receiver_clock_tests() {
    for suppressed in [false, true] {
        run_compiled_browser_case(Some(
            &json!({"phase":"receiver_clock","suppressed":suppressed}),
        ))
        .await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires compiled browser consumer; ordinary Store/runtime crash boundary fixture"]
async fn compiled_browser_operation_entry_crash_cases() {
    let cases: Value = serde_json::from_str(include_str!("browser_entry_crashes.json")).unwrap();
    for case in cases.as_array().unwrap() {
        run_compiled_browser_case(Some(case)).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires compiled browser; retained original local delivery controls"]
async fn browser_installed_delivery_tests() {
    for phase in [
        "delivery_storage",
        "delivery_expiry",
        "delivery_receiver_expiry",
        "delivery_epoch",
        "delivery_recovery",
    ] {
        run_compiled_browser_case(Some(&json!({"phase":phase}))).await;
    }
}
/// Actual qualified Face/browser bytes and ordinary action ledgers on one
/// Store, WITHOUT fixture peering ingress or invented second router identity.
/// Browser responses and the authority enrollment remain explicit test fixtures;
/// this is not RuntimeHost activation, native effects or live provider acceptance.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires qualified compiled Face/browser; finite local WorkRouter topology"]
async fn browser_local_work_router_tests() {
    for control in [
        "success",
        "origin_revoke",
        "executor_revoke",
        "cancel",
        "report_fence",
        "binding_replace",
    ] {
        eprintln!("local WorkRouter control: {control}");
        run_compiled_browser_case(Some(
            &json!({"local":true,"with_face":true,"local_control":control}),
        ))
        .await;
    }
}

/// Exact selected local pair's independent signed Store windows survive to the
/// final writer guard. Transport callback is a fixture; physical gate is proved
/// separately by browser_store_windows_checked_after_physical_wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires qualified compiled Face/browser; Store final-time controls"]
async fn browser_local_store_window_tests() {
    for side in ["origin", "executor"] {
        for bound in ["grant", "scope", "delegation"] {
            run_compiled_browser_case(Some(&json!({"local":true,"with_face":true,
                "phase":"store_final_window","side":side,"bound":bound})))
            .await;
        }
    }
}

/// IntentWorkAdmissionTests: actual signed compiled artifact, negotiated full
/// capabilities and independently withheld per-operation grants.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires COGLET_BROWSER_WORK_WASM; portable joined admission gate"]
async fn browser_intent_work_admission_tests() {
    let cases: Value = serde_json::from_str(include_str!("browser_admission_cases.json")).unwrap();
    for case in cases.as_array().unwrap() {
        run_compiled_browser_case(Some(case)).await;
    }
}
/// IntentWorkReceiptTests: the compiled consumer supplies the original actions;
/// late authenticated operation outcomes remain audit-only after unknown expiry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires COGLET_BROWSER_WORK_WASM; portable joined receipt gate"]
async fn browser_intent_work_receipt_tests() {
    let cases: Value = serde_json::from_str(include_str!("browser_receipt_cases.json")).unwrap();
    for case in cases.as_array().unwrap() {
        run_compiled_browser_case(Some(case)).await;
    }
}
/// FaceIntentReportTests at the portable compiled Face + browser-work boundary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires qualified compiled browser-work AND Face; not native/provider proof"]
async fn browser_face_intent_report_tests() {
    run_compiled_browser_case(Some(&json!({"with_face":true}))).await;
    run_compiled_browser_case(Some(
        &json!({"with_face":true,"face_mode":"generic-report"}),
    ))
    .await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires both compiled consumers; original report delivery currency only"]
async fn browser_installed_report_delivery_tests() {
    for mode in ["delivery-report-expiry", "delivery-report-epoch"] {
        run_compiled_browser_case(Some(&json!({"with_face":true,"face_mode":mode}))).await;
    }
}
/// FaceAsyncAcknowledgementTests: actual execution finishes while Face waits;
/// its original timer wins before receiver delivery, with no started result or
/// replacement success from the later authenticated joined outcome.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires both qualified compiled consumers; portable timeout gate"]
async fn browser_face_async_acknowledgement_tests() {
    let cases: Value =
        serde_json::from_str(include_str!("browser_face_lifecycle_cases.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let mode = case["mode"].as_str().unwrap();
        eprintln!("portable Face lifecycle case: {mode}");
        run_compiled_browser_case(Some(&json!({"with_face":true,"face_mode":mode}))).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires both qualified compiled consumers; portable duck barge writer gate"]
async fn browser_face_barge_writer_tests() {
    run_compiled_browser_case(Some(&json!({"with_face":true,"face_mode":"fence-barge"}))).await;
}
/// FaceUnavailableWorkTests: even a registered installed browser consumer and
/// grants cannot activate default Face do without its explicit trusted config.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires both qualified compiled consumers; portable unavailable gate"]
async fn browser_face_unavailable_work_tests() {
    for mode in [
        "unavailable",
        "missing-catalog",
        "missing-consumer",
        "missing-grant",
        "lost-link",
    ] {
        run_compiled_browser_case(Some(&json!({"with_face":true,"face_mode":mode,"missing_grant":if mode == "missing-grant" {Some("browser.keep")} else {None}}))).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires both qualified compiled consumers; portable origin restart gate"]
async fn browser_face_permission_release_tests() {
    for mode in ["denied-before-write", "denied-after-deadline"] {
        run_compiled_browser_case(Some(&json!({"with_face":true,"face_mode":mode}))).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires both qualified compiled consumers; portable origin restart gate"]
async fn browser_face_origin_restart_tests() {
    for mode in ["restart-unprepared", "restart-prepared"] {
        run_compiled_browser_case(Some(&json!({"with_face":true,"face_mode":mode}))).await;
    }
}

/// Compose the phases without changing the stable browser_joined test paths.
/// Only this owner performs async recovery, after each phase has returned its
/// guard and explicitly identified whether the whole case must stop.
async fn run_compiled_browser_case(fault: Option<&Value>) {
    let Some((mut fixture, shared)) = setup::install(fault).await else {
        return;
    };
    let Some(mut admission) = admission::admit(&mut fixture, &shared, fault).await else {
        return;
    };
    let service = shared.lock().unwrap();
    let Some((service, ack)) = receiver::receive(&mut fixture, &mut admission, service, fault)
    else {
        return;
    };
    let mut recovery = None;
    let completed = match execution::execute(&mut fixture, admission, &shared, service, &ack, fault)
    {
        execution::Execution::Finished => return,
        execution::Execution::RecoverAssignment { admission, receipt } => {
            recovery = Some((admission, receipt));
            None
        }
        execution::Execution::Complete {
            admission,
            service,
            kept,
        } => Some((admission, service, kept)),
    };
    if let Some((admission, receipt)) = recovery {
        // Retire the guard-bearing result before releasing the original sessions
        // and last coordinator Arc, then reopen the original WAL owner.
        drop(completed);
        drop(fixture.router);
        drop(fixture.browser);
        drop(shared);
        let request = admission.request["request"].as_str().unwrap();
        check_recovered_assignment(&mut fixture.env, request, &receipt).await;
        return;
    }
    let (admission, service, kept) = completed.unwrap();
    match completion::finish(&mut fixture, admission, service, kept, fault) {
        completion::Completion::Finished => {}
        completion::Completion::RestartOrigin {
            face,
            report,
            admission: _admission,
        } => {
            // As before, only the executor guard retires for this origin probe.
            face.check_origin_restart(Some(&report)).await;
        }
        completion::Completion::RecoverFace {
            face,
            saved,
            recover,
            admission: _admission,
        } => {
            drop(fixture.router);
            drop(fixture.browser);
            drop(shared);
            if recover {
                face.check_recovery(saved).await;
            }
        }
        completion::Completion::Continue(admission) => {
            admission::check_unbound_and_replaced(&fixture, admission).await;
        }
    }
}
