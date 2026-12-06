//! A router-reserved ID refuses only the later guest effect, not its turn.
use super::*;

#[test]
fn incoming_action_guest_collision_is_a_durable_rejection_not_unknown_attempt() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "action")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| !p.starts_with("/data/"));
    let action_id = setup["guest_script"]["calls"][0]["argument"]["id"]
        .as_str()
        .unwrap();
    for (guest_first, expired) in [(false, false), (false, true), (true, false)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s");
        let mut service = service(&path, &setup, 8);
        service.managed_start().unwrap();
        let mut remote = super::incoming(&setup, 200);
        remote["params"]["action"]["id"] = json!(action_id);
        if expired {
            remote["params"]["action"]["deadline"] = json!(0);
        }
        if !guest_first {
            service.receiver_action_admit(&remote, (1, 1)).unwrap();
        }
        service
            .enqueue(setup["inputs"]["events"][0].clone())
            .unwrap();
        let result = service
            .run_next(
                &setup["inputs"],
                &mut crate::MockEngine::new(setup["guest_script"].clone()),
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            result["journal"]["actions"][0]["id"], action_id,
            "do not forge the ABI record"
        );
        assert!(service.state.runtime.unresolved_attempt.is_none());
        if guest_first {
            assert_eq!(
                service.receiver_action_admit(&remote, (1, 1)).unwrap_err(),
                "conflict"
            );
        } else {
            let staged = service.state.staged_boundary.as_ref().unwrap();
            let inbox = crate::boundary::inbox_with_profile(
                &staged.runtime.files,
                staged.runtime.contract_profile,
            )
            .unwrap();
            let event = &inbox.last().unwrap()["event"];
            assert_eq!(event["kind"], "runtime.action_rejected");
            assert_eq!(event["payload"]["error"]["code"], "conflict");
            let session = crate::SurfaceSession::new(
                crate::SurfaceBinding::new(
                    format!("surface:{}", "2".repeat(64)),
                    vec![setup["manifest"]["id"].as_str().unwrap().into()],
                )
                .unwrap(),
            );
            assert!(
                service
                    .prepare_dispatch(&session, action_id, 10)
                    .unwrap_err()
                    .starts_with("conflict")
            );
            assert!(service.state.dispatches.is_empty());
        }
        drop(service);
        let mut service = RuntimeService::open(&path, &setup, 8).unwrap();
        assert!(service.state.runtime.unresolved_attempt.is_none());
        service.managed_stop(20).unwrap();
        service.managed_start().unwrap();
        assert_eq!(service.records().len(), 1);
    }
}
