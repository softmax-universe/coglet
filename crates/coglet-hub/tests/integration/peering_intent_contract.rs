//! Peering admission must reject malformed intent shapes before durable enqueue.
//! This is shape qualification, not consumer/executor or return custody proof.
use coglet_hub::peering::validate_capability_payload;
use serde_json::{Value, json};

#[test]
fn peering_intent_payloads_use_closed_release_contract() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/intent/cases.json")).unwrap();
    let mut compared = 0;
    for case in cases.as_array().unwrap() {
        let ops: &[&str] = match case["type"].as_str().unwrap() {
            "intent-request" => &["intent.request", "intent.assign"],
            "intent-report" => &["intent.report", "intent.complete"],
            "intent-cancel" => &["intent.cancel"],
            _ => continue,
        };
        for op in ops {
            assert_eq!(
                validate_capability_payload(op, &case["value"]).is_ok(),
                // The unconfigured public validator remains on its historical
                // v1 pin. Only exact installed per-link bindings select v2.
                case["valid"].as_bool().unwrap() && case["value"]["kind"] != "do",
                "{} {op}",
                case["name"]
            );
            compared += 1;
        }
    }
    assert_eq!(compared, 249, "finite contract inventory changed");
    for op in [
        "intent.shell",
        "intent.write",
        "intent.report",
        "intent.assign",
        "intent.cancel",
    ] {
        assert!(validate_capability_payload(op, &json!({})).is_err());
        assert!(validate_capability_payload(op, &json!([])).is_err());
    }
}
