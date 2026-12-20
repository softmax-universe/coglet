//! Explicitly selected native daemon adapter probe. Synthetic guests only.
#![cfg(unix)]
#[path = "../support/work_daemon_fixture.rs"]
mod fixture;
#[allow(dead_code)] // executor half is exercised by work_router::adapter_slice
#[path = "../support/work_adapter_probe.rs"]
mod probe;
use coglet_hub::{
    memory_boundary::Witness,
    work_router::{WitnessPin, WorkLink, WorkRole},
};
use fixture::*;
use iroh::SecretKey;
use probe::{AdapterConfig, WorkAdapterProbe};
use serde_json::json;
use std::time::{Duration, Instant};
#[test]
#[ignore = "requires explicitly built native-engine cogletd; test-only adapter probe"]
fn origin_request_from_compiled_guest_through_actual_cogletd_is_admitted_then_report_event_delivered()
 {
    let face_key = SecretKey::generate();
    let mut face = node(&face_key);
    let coglet = face.witness.target.clone();
    let owner = format!("coglet:{}", "0b".repeat(32));
    let id = "5".repeat(32);
    let req = request(&owner, &id);
    let action = json!({"coglet":coglet,"id":id,"capability":"intent.request","args":req,
        "deadline":50_000_000u64,"correlation_id":"8".repeat(32)});
    let setup = setup(&coglet, &guest(&action), &action);

    let hub = || format!("hub:{}", SecretKey::generate().public());
    let link = WorkLink {
        role: WorkRole::Origin,
        household: "7".repeat(32),
        local_router: hub(),
        remote_router: hub(),
        origin: coglet.clone(),
        owner: owner.clone(),
        executor: EXEC.into(),
        send_actor: "a1".repeat(32),
        send_ticket: None,
        recv_actor: "b2".repeat(32),
        recv_ticket: None,
        private: None,
        clock_offset: 0,
        witness: WitnessPin::of(&face.witness),
    };
    face.store.work_router_pin_link(&link).unwrap();

    let mut d = Daemon::start(&coglet, &setup);
    let w = Witness {
        hub: face.witness.hub,
        device: face.witness.device,
        target: face.witness.target.clone(),
        scope: face.witness.scope.clone(),
        grant: face.witness.grant.clone(),
        delegation_generation: face.witness.delegation_generation,
    };
    let mut adapter = WorkAdapterProbe::new(
        AdapterConfig {
            role: WorkRole::Origin,
            surface: SURFACE.into(),
            coglet: coglet.clone(),
            witness: w,
            grant_expires: 100_000_000,
            start_seq: 1,
        },
        d.connect(),
    )
    .unwrap();
    adapter.negotiate(1000).unwrap();
    // The daemon wakes the guest, which emits `intent.request`; the adapter
    // admits it into the durable WorkRouter under the pinned Witness.
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut handled = 0;
    while handled == 0 {
        assert!(
            Instant::now() < deadline,
            "no guest action reached the adapter"
        );
        handled += adapter
            .pump(&mut face.store, 4, Duration::from_millis(200), || NOW)
            .unwrap();
    }
    assert_eq!(
        face.store
            .work_router_state(WorkRole::Origin, &id)
            .unwrap()
            .as_deref(),
        Some("admitted")
    );
    // Local Face cancellation before dispatch is a durable terminal; the adapter
    // then discloses it as an ordinary granted `intent.report` event.
    let cancel = json!({"request":id,"owner":owner,"executor":EXEC,"turn":req["turn"],
        "call":id,"epoch":1,"deadline":5_000_000u64});
    face.store
        .work_router_cancel(&face.witness, &cancel, &NOW)
        .unwrap();
    let report = adapter
        .deliver_report(&mut face.store, &id, true, &NOW)
        .unwrap();
    assert_eq!(report["status"], "cancelled");
    assert_eq!(adapter.seq(), 3, "action.outcome event + report event");
    adapter.barrier(1500).unwrap();
    d.stop();
    let _ = &face.path;
    let state = coglet_runtime::DurableStore::open(&d.dir.path().join("state.wal"))
        .unwrap()
        .state()
        .unwrap()
        .clone();
    // The daemon durably admitted both adapter events under the granted source.
    assert_eq!(state["surface_sequences"][SURFACE][0], 2, "{state}");
}
