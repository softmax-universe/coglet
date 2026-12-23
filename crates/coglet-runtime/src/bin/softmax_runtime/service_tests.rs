use super::*;
use coglet_runtime::{DurableStore, SurfaceSession};
use serde_json::json;

#[test]
fn startup_reconciles_expired_wal_before_exposing_surface() {
    for past_boundary in [0, 1] {
        let dir = tempfile::tempdir().unwrap();
        let wal = dir.path().join("state.wal");
        let cases: Value =
            serde_json::from_str(include_str!("../../../../../conformance/abi/cases.json"))
                .unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        let owner = setup["manifest"]["id"].as_str().unwrap().to_owned();
        let surface = format!("surface:{}", "b".repeat(64));
        let id = "a".repeat(32);
        let deadline = 1_000_000;
        setup["initial_actions"] = json!([{
            "coglet":owner,"id":id,"capability":"speech.work_result",
            "args":{"turn":"6".repeat(32),"call":id,"epoch":1,"status":"succeeded","value":{}},
            "deadline":deadline,"correlation_id":id
        }]);
        setup["initial_effect_ids"]["actions"] = json!([id]);
        let mut runtime = RuntimeService::open(&wal, &setup, 128).unwrap();
        runtime.supervised_now().unwrap();
        let make_session = |now| {
            let binding = SurfaceBinding::new(surface.clone(), vec![owner.clone()]).unwrap();
            let mut session = SurfaceSession::new(binding);
            for frame in [
                json!({"type":"hello","body":{"surface":surface,"offer":{"versions":["0.1"]},"clock":now,"correlation_id":"1".repeat(32)}}),
                json!({"type":"capabilities","body":{"revision":1,"clock":now,"entries":[
                {"name":"speech.control","events":[],"reads":[],"actions":[],"exclusive":["audio.mic","audio.speaker"],"schemas":{}},
                {"name":"speech.work","events":[],"reads":[],"actions":["speech.work_result"],"exclusive":[],"schemas":{"speech.work_result":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-result"}}
            ],"correlation_id":"2".repeat(32)}}),
                json!({"type":"grants","body":{"epoch":1,"entries":[{"coglet":owner,"operations":["speech.work_result"],"resources":["audio.mic","audio.speaker"],"expires":u64::MAX}],"correlation_id":"3".repeat(32)}}),
            ] {
                assert_eq!(
                    // Workspace tests enable serde_json/arbitrary_precision;
                    // encode JSON numbers explicitly rather than as Serde's
                    // private number-map representation. SurfaceSession still
                    // validates the complete surface-message on receipt.
                    session.send(&coglet_runtime::cbor(&frame).unwrap(), now),
                    0
                );
            }
            session
        };
        let session = make_session(0);
        runtime.prepare_dispatch(&session, &id, 0).unwrap();
        runtime
            .record_surface_accept(
                &session,
                &json!({"id":id,"correlation_id":id,"accepted":true}),
                0,
            )
            .unwrap();
        drop(runtime);

        // Advance the retained epoch in this isolated fixture, not the OS clock.
        // The production startup still samples the real kernel and reopens WAL.
        let expired = deadline + 86_400_000_000 + past_boundary;
        let mut store = DurableStore::open(&wal).unwrap();
        let mut state = store.state().unwrap().clone();
        state["clock_anchor"]["runtime_micros"] = json!(expired);
        store.commit(&state, None).unwrap();
        drop(store);
        let prefix = std::fs::read(&wal).unwrap();
        let setup_file = dir.path().join("setup.json");
        std::fs::write(&setup_file, serde_json::to_vec(&setup).unwrap()).unwrap();
        let binding_file = dir.path().join("binding.json");
        std::fs::write(
            &binding_file,
            serde_json::to_vec(&json!({
                "surface":surface,"permitted_coglets":[owner]
            }))
            .unwrap(),
        )
        .unwrap();
        let args: Vec<String> = vec![
            "--surface-service-socket".into(),
            dir.path().join("run/s").display().to_string(),
            binding_file.display().to_string(),
            unsafe { libc::getuid() }.to_string(),
            wal.display().to_string(),
            setup_file.display().to_string(),
        ];
        let session = make_session(expired);
        // The old launch can open WAL but bricks on its first surface dispatch.
        let old = open(&args).unwrap();
        let error = old
            .service
            .lock()
            .unwrap()
            .prepare_dispatch(&session, &id, expired)
            .unwrap_err();
        assert!(error.contains("retention reconciliation"), "{error}");
        drop(old);
        let mut args = args;
        args.push("--reconcile-retained-dispatches".into());
        let started = open(&args).unwrap();
        assert!(
            started
                .service
                .lock()
                .unwrap()
                .prepare_dispatch(&session, &id, expired)
                .unwrap_err()
                .contains("historical receipts only"),
            "expired action must not be retransmitted"
        );
        drop(started);
        let after = std::fs::read(&wal).unwrap();
        assert!(
            after.starts_with(&prefix),
            "startup must append, never reset history"
        );
        let store = DurableStore::open(&wal).unwrap();
        let saved = &store.state().unwrap()["dispatches"][&id];
        assert_eq!(saved["stopped"], true);
        assert!(saved["retention_retired_at"].as_u64().unwrap() >= expired);
        assert_eq!(saved["accept"], state["dispatches"][&id]["accept"]);
        assert_eq!(
            saved["envelope_hex"],
            state["dispatches"][&id]["envelope_hex"]
        );
        assert!(
            saved["outcome"].is_null(),
            "unknown completion must stay unknown"
        );
        drop(store);
        drop(open(&args).unwrap());
        assert_eq!(
            std::fs::read(&wal).unwrap(),
            after,
            "startup reconciliation is idempotent"
        );
    }
}

#[test]
fn startup_recovers_wal_from_an_earlier_boot_only_for_the_app() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("state.wal");
    let cases: Value =
        serde_json::from_str(include_str!("../../../../../conformance/abi/cases.json")).unwrap();
    let setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let mut runtime = RuntimeService::open(&wal, &setup, 128).unwrap();
    runtime.supervised_now().unwrap();
    drop(runtime);
    // Rewrite only this fixture's boot identity: the real kernel differs from it.
    let mut store = DurableStore::open(&wal).unwrap();
    let mut state = store.state().unwrap().clone();
    state["clock_anchor"]["boot"] = json!("earlier-boot");
    state["clock_anchor"]["boot_micros"] = json!(u64::MAX);
    store.commit(&state, None).unwrap();
    drop(store);
    let prefix = std::fs::read(&wal).unwrap();
    let setup_file = dir.path().join("setup.json");
    std::fs::write(&setup_file, serde_json::to_vec(&setup).unwrap()).unwrap();
    let binding_file = dir.path().join("binding.json");
    std::fs::write(
        &binding_file,
        serde_json::to_vec(&json!({
            "surface":format!("surface:{}", "b".repeat(64)),
            "permitted_coglets":[setup["manifest"]["id"]]
        }))
        .unwrap(),
    )
    .unwrap();
    let mut args: Vec<String> = vec![
        "--surface-service-socket".into(),
        dir.path().join("run/s").display().to_string(),
        binding_file.display().to_string(),
        unsafe { libc::getuid() }.to_string(),
        wal.display().to_string(),
        setup_file.display().to_string(),
    ];
    let refused = open(&args).err().unwrap();
    assert_eq!(refused, "runtime clock continuity unavailable after reboot");
    assert_eq!(
        std::fs::read(&wal).unwrap(),
        prefix,
        "strict refusal writes nothing"
    );

    args.push("--reconcile-retained-dispatches".into());
    drop(open(&args).unwrap());
    let recovered = std::fs::read(&wal).unwrap();
    assert!(recovered.starts_with(&prefix), "recovery only appends");
    let store = DurableStore::open(&wal).unwrap();
    let mut after = store.state().unwrap().clone();
    assert!(after["clock_anchor"]["runtime_micros"].as_u64().unwrap() >= 86_400_000_000);
    after["clock_anchor"] = state["clock_anchor"].clone();
    assert_eq!(after, state, "only the clock anchor changes");
    drop(store);
    drop(open(&args).unwrap());
    assert_eq!(
        std::fs::read(&wal).unwrap(),
        recovered,
        "later launches write nothing"
    );
}
