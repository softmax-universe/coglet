use super::*;

fn event() -> Value {
    json!({"source":format!("surface:{}", "bc".repeat(32)),"kind":KIND,"seq":1,"logical_time":1,"correlation_id":"ab".repeat(16),
        "payload":{"client_turn_id":"turn","utterance":"ab".repeat(16),"device_id":"kitchen",
        "heard_user":{"text":"hello é","end_ms":10,"alignment":[{"end_ms":10,"utf8_end":8,"private":"CANARY"}],"result":"CANARY"},
        "heard_reply":{"text":"CANARY"},"health":"CANARY","mail":"CANARY","location":"CANARY","result":"CANARY",
        "speaker":{"person_id":"CANARY"},"timing":{"clock_epoch":"epoch","mono_start_us":1,"mono_end_us":2,"wall_start_ms":3,"wall_end_ms":4,"result":"CANARY"}}})
}
#[test]
fn transcript_projection_is_fresh_allowlist() {
    let input = event();
    let output = project(&input).unwrap();
    assert!(!output.to_string().contains("CANARY"));
    assert_eq!(output["payload"]["heard_reply"], Value::Null);
    for key in ["source", "kind", "seq", "logical_time", "correlation_id"] {
        assert_eq!(output[key], input[key]);
    }
    assert_eq!(output["payload"]["heard_user"]["text"], "hello é");
}
#[test]
fn transcript_projection_refuses_invalid_user_and_alignment() {
    for value in [json!(null), json!(""), json!(" "), json!("x".repeat(16385))] {
        let mut e = event();
        e["payload"]["heard_user"]["text"] = value;
        assert!(project(&e).is_none());
    }
    for point in [
        json!({"end_ms":11,"utf8_end":8}),
        json!({"end_ms":10,"utf8_end":7}),
        json!({"end_ms":10,"utf8_end":99}),
    ] {
        let mut e = event();
        e["payload"]["heard_user"]["alignment"] = json!([point]);
        assert!(project(&e).is_none());
    }
}
