use ciborium::Value;

#[test]
fn generated_validation_remains_available_without_full_schema_feature() {
    assert!(coglet_types::validate("common::uint64", &Value::Integer(42.into())).is_ok());
    assert!(coglet_types::validate("common::uint64", &Value::Text("bad".into())).is_err());
}
