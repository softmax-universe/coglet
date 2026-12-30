//! Golden values are shared with non-Rust implementations; never generated here.
use coglet_kinds::inbox::Inbox;
use serde_json::Value;

#[test]
fn golden_cbor_and_public_types_agree() {
    let fixtures: Vec<Value> =
        serde_json::from_str(include_str!("../../../spec/fixtures/user-inbox/wire.json")).unwrap();
    assert!(!fixtures.is_empty());
    for fixture in fixtures {
        let bytes = hex::decode(fixture["cbor_hex"].as_str().unwrap()).unwrap();
        let value = fixture["value"].clone();
        let cbor = coglet_types::Value::serialized(&value).unwrap();
        assert_eq!(
            coglet_types::decode_profile(&bytes)
                .unwrap()
                .deserialized::<Value>()
                .unwrap(),
            value
        );
        assert_eq!(coglet_types::encode_profile(&cbor).unwrap(), bytes);
        let message: Inbox = serde_json::from_value(value).unwrap();
        let normalized = coglet_types::Value::serialized(&message).unwrap();
        let encoded = coglet_types::encode_profile(&normalized).unwrap();
        let decoded: Inbox = coglet_types::decode_profile(&encoded)
            .unwrap()
            .deserialized()
            .unwrap();
        assert_eq!(decoded, message);
    }
}
