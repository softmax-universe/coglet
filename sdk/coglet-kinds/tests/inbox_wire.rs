//! Golden values are shared with non-Rust implementations; never generated here.
use coglet_kinds::inbox::Inbox;
use serde_json::Value;

#[test]
fn golden_cbor_and_public_types_agree() {
    let fixtures: Vec<Value> = serde_json::from_str(include_str!(
        "../../../spec/fixtures/user-inbox/wire.json"
    ))
    .unwrap();
    assert!(!fixtures.is_empty());
    for fixture in fixtures {
        let bytes = hex::decode(fixture["cbor_hex"].as_str().unwrap()).unwrap();
        let value = fixture["value"].clone();
        assert_eq!(coglet_types::decode_profile(&bytes).unwrap(), value);
        assert_eq!(coglet_types::encode_profile(&value).unwrap(), bytes);
        let message: Inbox = serde_json::from_value(value).unwrap();
        let normalized = serde_json::to_value(&message).unwrap();
        let encoded = coglet_types::encode_profile(&normalized).unwrap();
        let decoded: Inbox =
            serde_json::from_value(coglet_types::decode_profile(&encoded).unwrap()).unwrap();
        assert_eq!(decoded, message);
    }
}
