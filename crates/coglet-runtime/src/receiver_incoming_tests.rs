//! Component pressure/recovery controls, separate from real listener proof.
use super::*;
#[path = "receiver_browser_tests.rs"]
mod browser;

#[test]
fn incoming_action_empty_extension_preserves_original_receiver_shape() {
    let encoded = serde_json::to_value(ReceiverState::default()).unwrap();
    for name in [
        "incoming_actions",
        "incoming_action_aliases",
        "action_events",
        "action_events_ack",
    ] {
        assert!(
            encoded.get(name).is_none(),
            "empty incoming custody changed frozen receiver oracle shape: {name}"
        );
    }
    let recovered: ReceiverState = serde_json::from_value(encoded).unwrap();
    assert!(recovered.incoming_actions.is_empty());
    assert_eq!(recovered.action_events_ack, 0);
}
#[path = "receiver_collision_tests.rs"]
mod collisions;

fn incoming(setup: &Value, id: u64) -> Value {
    request(
        setup,
        "hub.actions",
        id,
        json!({"action":{
        "id":format!("{id:032x}"),"coglet":setup["manifest"]["id"],
        "capability":"expression.set_expression","args":{"expression":"happy","intensity":500,"duration_ms":10},
        "deadline":60_000_000,"correlation_id":format!("{:032x}", id+10000)}}),
    )
}

#[test]
fn incoming_action_recovery_enforces_pending_count_and_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let setup = setup();
    let mut service = service(&dir.path().join("s"), &setup, 8);
    service.managed_start().unwrap();
    let request = incoming(&setup, 1);
    assert!(
        service
            .receiver_action_admit(&request, (1, 1))
            .unwrap()
            .is_none()
    );
    let mut encoded = serde_json::to_value(&service.state).unwrap();
    let row = encoded["receiver"]["incoming_actions"][format!("{:032x}", 1)].clone();
    let mut rows = serde_json::Map::new();
    for n in 1..=256 {
        let id = format!("{n:032x}");
        let mut next = row.clone();
        next["request"]["correlation_id"] = json!(id);
        next["request"]["params"]["action"]["id"] = json!(id);
        next["receipt"]["operation_id"] = json!(id);
        rows.insert(id, next);
    }
    encoded["receiver"]["incoming_actions"] = json!(rows);
    let state: ServiceState = serde_json::from_value(encoded.clone()).unwrap();
    RuntimeService::validate_incoming_pending(&state).unwrap();
    service.state = state;
    assert_eq!(
        service
            .receiver_action_admit(&incoming(&setup, 300), (1, 1))
            .unwrap_err(),
        "resource_exhausted"
    );
    let id = format!("{:032x}", 257);
    let mut extra = row.clone();
    extra["request"]["correlation_id"] = json!(id);
    extra["request"]["params"]["action"]["id"] = json!(id);
    extra["receipt"]["operation_id"] = json!(id);
    encoded["receiver"]["incoming_actions"][&id] = extra;
    let state: ServiceState = serde_json::from_value(encoded).unwrap();
    assert!(
        RuntimeService::validate_receiver_actions(&state, &service.catalog)
            .unwrap_err()
            .contains("pending bounds")
    );
    let mut encoded = serde_json::to_value(&service.state).unwrap();
    encoded["receiver"]["incoming_actions"] = json!({format!("{:032x}",1):row});
    encoded["receiver"]["incoming_actions"][format!("{:032x}", 1)]["request"]["params"]["action"]
        ["args"]["pad"] = json!("x".repeat(PENDING_BYTES));
    let state: ServiceState = serde_json::from_value(encoded).unwrap();
    assert!(
        RuntimeService::validate_receiver_actions(&state, &service.catalog)
            .unwrap_err()
            .contains("pending bounds")
    );
}

#[test]
fn incoming_action_lifetime_bound_is_pre_admission() {
    let dir = tempfile::tempdir().unwrap();
    let setup = setup();
    let mut service = service(&dir.path().join("s"), &setup, 8);
    let mut expired = incoming(&setup, 1);
    expired["params"]["action"]["deadline"] = json!(0);
    service.receiver_action_admit(&expired, (1, 1)).unwrap();
    let row = service
        .state
        .receiver
        .rejected_actions
        .values()
        .next()
        .unwrap()
        .clone();
    for n in 2..=LEDGER_LIMIT as u64 {
        service
            .state
            .receiver
            .rejected_actions
            .insert(format!("{n:032x}"), row.clone());
    }
    assert_eq!(
        service
            .receiver_action_admit(&incoming(&setup, 5000), (1, 1))
            .unwrap_err(),
        "resource_exhausted"
    );
    assert!(service.state.receiver.incoming_actions.is_empty());
}
