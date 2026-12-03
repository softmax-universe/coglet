//! Narrow two-native-daemon transport/ABI proof, not the Softmax vertical slice.
//! Synthetic WAT consumers, test-only adapters and fixed fixture Store clocks.
use super::*;
#[path = "work_daemon_fixture.rs"]
#[allow(dead_code, unused_imports)]
pub(super) mod fixture;
#[path = "work_adapter_probe.rs"]
mod probe;
use probe::{AdapterConfig, WorkAdapterProbe};

fn copy_witness(w: &Witness) -> Witness {
    Witness {
        hub: w.hub,
        device: w.device,
        target: w.target.clone(),
        scope: w.scope.clone(),
        grant: w.grant.clone(),
        delegation_generation: w.delegation_generation,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires explicitly built native-engine cogletd; synthetic adapter probe only"]
async fn two_native_daemons_guest_request_peer_assign_guest_complete_peer_report() {
    let env = Env::new().await;
    let live =
        drive::LiveDriver::new(Arc::new(|| NOW), Some(0), drive::LiveLimits::default()).unwrap();
    let req = env.request("61", 20_000_000);
    let id = req["request"].as_str().unwrap();
    // Distinct correlation deliberately differs from the request ID.
    let corr = "92".repeat(16);
    let action = json!({"coglet":env.face,"id":id,"capability":"intent.request","args":req,"deadline":50_000_000u64,"correlation_id":corr});
    let complete = env.complete(&req, "succeeded");
    let completion = json!({"coglet":env.exec,"id":"93".repeat(16),"capability":"intent.complete","args":complete,"deadline":50_000_000u64,"correlation_id":id});
    let origin_setup = fixture::setup(&env.face, &fixture::guest(&action), &action);
    let exec_setup = fixture::setup(&env.exec, &fixture::guest(&completion), &completion);
    assert_eq!(origin_setup["initial_actions"], json!([]));
    assert_eq!(exec_setup["initial_actions"], json!([]));
    assert_eq!(exec_setup["initial_timers"], json!([]));
    let mut origin = fixture::Daemon::start(&env.face, &origin_setup);
    let mut executor = fixture::Daemon::start(&env.exec, &exec_setup);
    let config = |role, coglet: &str, w: &Witness| AdapterConfig {
        role,
        surface: fixture::SURFACE.into(),
        coglet: coglet.into(),
        witness: copy_witness(w),
        grant_expires: 100_000_000,
        start_seq: 1,
    };
    let mut a = WorkAdapterProbe::new(
        config(WorkRole::Origin, &env.face, &env.a.witness),
        origin.connect(),
    )
    .unwrap();
    let mut b = WorkAdapterProbe::new(
        config(WorkRole::Executor, &env.exec, &env.b.witness),
        executor.connect(),
    )
    .unwrap();
    a.negotiate(1000).unwrap();
    b.negotiate(1000).unwrap();
    assert_eq!(
        b.pump(&mut env.b(), 4, Duration::from_millis(20), || NOW)
            .unwrap(),
        0,
        "no executor completion before assignment event"
    );
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while env
        .a()
        .work_router_state(WorkRole::Origin, id)
        .unwrap()
        .is_none()
    {
        assert!(std::time::Instant::now() < until);
        a.pump(&mut env.a(), 8, Duration::from_millis(100), || NOW)
            .unwrap();
    }
    assert_eq!(
        live.dispatch(
            &env.a.store,
            &env.sess_a,
            WorkRole::Origin,
            id,
            MsgKind::Request
        )
        .await
        .unwrap()
        .as_deref(),
        Some("accepted")
    );
    assert_eq!(
        env.b().work_router_ingest_inbox(true).unwrap(),
        Ingested::Request(id.into())
    );
    // Exact current consumer binding is checked before payload release.
    assert!(matches!(
        env.b()
            .work_router_assign_for(&env.a.witness, id, true, &NOW),
        Err(Error::Denied)
    ));
    assert_eq!(
        env.b()
            .work_router_state(WorkRole::Executor, id)
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    b.deliver_assign(&mut env.b(), id, true, &NOW).unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while env
        .b()
        .work_router_state(WorkRole::Executor, id)
        .unwrap()
        .as_deref()
        != Some("terminal")
    {
        assert!(std::time::Instant::now() < until, "no native completion");
        b.pump(&mut env.b(), 8, Duration::from_millis(100), || NOW)
            .unwrap();
    }
    assert_eq!(
        live.dispatch(
            &env.b.store,
            &env.sess_b,
            WorkRole::Executor,
            id,
            MsgKind::Report
        )
        .await
        .unwrap()
        .as_deref(),
        Some("accepted")
    );
    assert_eq!(
        env.a().work_router_ingest_inbox(true).unwrap(),
        Ingested::Report {
            request: id.into(),
            terminal: true
        }
    );
    // Lose the router connection object before returning the report. The
    // original correlation must come from durable action custody, not an
    // in-memory probe map. This is Store reopen, NOT socket/daemon recovery.
    *env.a.store.lock().unwrap() = Store::open(&env.a.path).unwrap();
    let retained = env.a().work_adapter_action(&env.face, id).unwrap().unwrap();
    assert!(retained.accepted);
    assert_eq!(retained.correlation, corr);
    assert_eq!(retained.envelope["act"]["action"]["args"], req);
    let retained_complete = env
        .b()
        .work_adapter_action(&env.exec, &"93".repeat(16))
        .unwrap()
        .unwrap();
    assert!(retained_complete.accepted);
    assert_eq!(
        retained_complete.envelope["act"]["action"]["args"],
        complete
    );
    assert_eq!(
        a.deliver_report(&mut env.a(), id, true, &NOW).unwrap(),
        complete
    );
    a.barrier(2000).unwrap();
    b.barrier(2000).unwrap();
    assert_eq!(a.seq(), 3);
    assert_eq!(b.seq(), 3);
    origin.stop();
    executor.stop();
    for (d, expected, capability) in [
        (&origin, 2, "intent.request"),
        (&executor, 2, "intent.complete"),
    ] {
        let wal = coglet_runtime::DurableStore::open(&d.dir.path().join("state.wal")).unwrap();
        let emitted: Vec<_> = wal
            .records()
            .iter()
            .filter(|r| {
                r["actions"]
                    .as_array()
                    .is_some_and(|aa| aa.iter().any(|a| a["capability"] == capability))
            })
            .collect();
        assert_eq!(
            emitted.len(),
            1,
            "actual native guest emission, not seeded action"
        );
        assert_eq!(emitted[0]["status"], "committed");
        assert!(emitted[0]["usage"]["compute"].as_u64().unwrap() > 0);
        assert_eq!(
            emitted[0]["engine"]["build"],
            "0e47872fb4e57833dbeccf7c312a406fa2dac2bc+cumulative-v1"
        );
        if capability == "intent.complete" {
            assert!(
                emitted[0]["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e["kind"] == "intent.assign")
            );
        } else {
            assert!(
                wal.records()
                    .iter()
                    .any(|r| r["events"].as_array().is_some_and(|ee| ee
                        .iter()
                        .any(|e| e["kind"] == "intent.report" && e["correlation_id"] == corr))),
                "report retained original speech correlation"
            );
        }
        assert_eq!(
            wal.state().unwrap()["surface_sequences"][fixture::SURFACE][0],
            expected
        );
    }
    assert_eq!(
        env.a()
            .work_router_state(WorkRole::Origin, id)
            .unwrap()
            .as_deref(),
        Some("reported")
    );
    env.close().await;
}
