use super::*;
pub(crate) fn event() -> Value {
    json!({"source":format!("surface:{}","a".repeat(64)),"kind":KIND,"seq":1,"logical_time":1,
        "correlation_id":"0123456789abcdef0123456789abcdef","payload":{
        "client_turn_id":"turn-1","utterance":"0123456789abcdef0123456789abcdef","device_id":"device-1",
        "speaker":{"reference":"ref","person_id":"person","utterance":"0123456789abcdef0123456789abcdef","device_id":"device-1"},"heard_user":{"text":"hello","end_ms":10,"alignment":[{"end_ms":10,"utf8_end":5}]},
        "heard_reply":{"text":"SECRET"},"health":"SECRET","mail":"SECRET","location":"SECRET","result":"SECRET",
        "timing":{"clock_epoch":"epoch","mono_start_us":1,"mono_end_us":2,"wall_start_ms":3,"wall_end_ms":4}}})
}
#[test]
fn transcript_export_projection_excludes_private_subtrees_and_preserves_identity() {
    let event = event();
    let projected = project(&event).unwrap();
    assert!(!projected.to_string().contains("SECRET"));
    assert!(!projected.to_string().contains("private"));
    for key in ["source", "kind", "seq", "logical_time", "correlation_id"] {
        assert_eq!(projected[key], event[key]);
    }
    assert_eq!(projected["payload"]["heard_reply"], Value::Null);
    assert_eq!(projected["payload"]["heard_user"]["text"], "hello");
    for bad in [
        json!(null),
        json!({"text":"hello"}),
        json!({"text":"hello","end_ms":10,"alignment":[{"end_ms":11,"utf8_end":5}]}),
    ] {
        let mut invalid = event.clone();
        invalid["payload"]["heard_user"] = bad;
        assert!(project(&invalid).is_none());
    }
}
