//! Seeded lifecycle-custody regression for the production apply_start ordering.
//! Full authority, guest execution and reopen coverage lives in policy_producers.
use super::*;
use crate::device::{DeviceConfig, DeviceHandler};
use coglet_proto::authority::Authority;
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn prearmed_stop_conflict_precedes_native_execution_reservation() {
    let root = tempfile::tempdir().unwrap();
    let hub = iroh::SecretKey::from_bytes(&[71; 32]).public();
    let device = iroh::SecretKey::from_bytes(&[72; 32]).public();
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["subscriptions"] = json!([]);
    setup["manifest"]["required_capabilities"] = json!([]);
    setup["manifest"]["exclusive_outputs"] = json!([]);
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| !p.starts_with("/data/"));
    let target = setup["manifest"]["id"].as_str().unwrap().to_owned();
    let kill = root.path().join("kill.json");
    std::fs::write(&kill, br#"{"latched":false}"#).unwrap();
    let schedule =
        json!({"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8_388_608,"stack_bytes":65_536});
    let handler = DeviceHandler::new(
        DeviceConfig {
            hub,
            device,
            wal_root: root.path().join("wal"),
            quarantine: root.path().join("quarantine"),
            catalog: json!([]),
            grants: json!({"coglet":target,"operations":[],"resources":[]}),
            kill_switch: Some(kill),
            targets: BTreeMap::from([(
                target.clone(),
                serde_json::from_value(json!({
                    "grant_generation":7,"delegation_generation":9,"native_schedule":schedule
                }))
                .unwrap(),
            )]),
            adapter: None,
            profile: None,
        },
        Authority::open(root.path().join("authority.sqlite")).unwrap(),
        root.path().join("unused-validator"),
        Arc::new(|| Some(100)),
    )
    .unwrap();
    let service = Arc::new(Mutex::new(
        RuntimeService::open(&root.path().join("test.wal"), &setup, 128).unwrap(),
    ));
    let stop_id = "e".repeat(32);
    let request = json!({"method":"hub.start","target":target,"correlation_id":stop_id,
        "params":{},"context":{"actor":"operator","ticket":null},"timeout_ms":10000});
    let mut stop = request.clone();
    stop["method"] = json!("hub.stop");
    let stop_intent = crate::digest(&crate::cbor(&json!({"peer":hub.to_string(), "method":stop["method"], "target":stop["target"], "params":stop["params"], "context":stop["context"]})).unwrap());
    {
        let mut locked = service.lock().unwrap();
        locked
            .managed_install(&json!({"live_commit":"a".repeat(40)}), &"1".repeat(32))
            .unwrap();
        // Seed only the retained identity for this component test. No claim of
        // policy admission is made here; the daemon regression proves that seam.
        let mut state = serde_json::to_value(&locked.state).unwrap();
        state["managed"]["emergency"] = json!({"phase":"armed","revoked_by":null,
            "obligation":{"version":1,"target":target,"operation_id":stop_id,
            "intent":stop_intent,"request":stop,"actor":"operator","ticket":null,
            "grant_generation":7,"delegation_generation":9}});
        locked.state = serde_json::from_value(state).unwrap();
        // Exact custody predicate set by prepare_detached, without a timing race.
        locked.detached_execution = true;
        let error = locked
            .enable_native(serde_json::from_value(schedule).unwrap())
            .unwrap_err();
        assert_eq!(error, "runtime execution already reserved");
    }
    let before = serde_json::to_value(&service.lock().unwrap().state).unwrap();
    let mut distinct = request.clone();
    distinct["correlation_id"] = json!("d".repeat(32));
    let busy = handler
        .test_apply_start(&target, &distinct, &setup, service.clone())
        .unwrap_err();
    assert_eq!(
        busy, "runtime execution already reserved",
        "distinct-ID control reaches native custody"
    );
    let error = handler
        .test_apply_start(&target, &request, &setup, service.clone())
        .unwrap_err();
    assert_eq!(error, "conflict: emergency operation scope differs");
    let locked = service.lock().unwrap();
    assert_eq!(serde_json::to_value(&locked.state).unwrap(), before);
    assert!(
        locked.detached_execution,
        "start must not steal engine custody"
    );
    assert!(
        locked
            .managed_operation_receipt(&stop_id, &stop_intent)
            .unwrap()
            .is_none(),
        "the original stop remains eligible; no start receipt is recorded"
    );
}
