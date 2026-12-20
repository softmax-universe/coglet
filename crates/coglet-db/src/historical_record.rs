//! Private retained database-record validator. The exact 43-rule closure comes
//! from the pinned implementation snapshot at 1e972a7c2f4071af346ba5dc45da1ec6cb7f2f01.
//! It is not an admission codec: only the coordinator's stored recovery path and
//! its version-preserving abort overlay may use it. No public rule selector.
use coglet_types::Value;

const SCHEMA: &str = include_str!("historical_record.json");
const ROOT: &str = "database::db-step-record";

pub(super) fn decode(raw: &[u8]) -> Result<Value, String> {
    let value = coglet_types::decode_profile(raw)?;
    coglet_types::validate_with_schema(SCHEMA, ROOT, &value)?;
    Ok(value)
}

pub(super) fn encode(value: &Value) -> Result<Vec<u8>, String> {
    coglet_types::validate_with_schema(SCHEMA, ROOT, value)?;
    coglet_types::encode_profile(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn golden() -> (Vec<u8>, serde_json::Value) {
        let raw = hex::decode(include_str!("legacy_step_record.hex").trim()).unwrap();
        let value = decode(&raw).unwrap().deserialized().unwrap();
        (raw, value)
    }
    fn encoded(value: &serde_json::Value) -> Vec<u8> {
        // serde_json/arbitrary_precision serializes numbers as a private struct,
        // which generic Serde-to-CBOR bridges turn into maps, not integers.
        // Build the intended test input explicitly so negative controls cannot
        // pass merely because unrelated numeric fields were already corrupted.
        fn cbor(value: &serde_json::Value) -> Value {
            match value {
                serde_json::Value::Null => Value::Null,
                serde_json::Value::Bool(v) => Value::Bool(*v),
                serde_json::Value::String(v) => Value::Text(v.clone()),
                serde_json::Value::Number(v) => {
                    if let Some(v) = v.as_u64() {
                        Value::Integer(v.into())
                    } else {
                        Value::Integer(v.as_i64().expect("profile integer").into())
                    }
                }
                serde_json::Value::Array(v) => Value::Array(v.iter().map(cbor).collect()),
                serde_json::Value::Object(v) => Value::Map(
                    v.iter()
                        .map(|(k, v)| (Value::Text(k.clone()), cbor(v)))
                        .collect(),
                ),
            }
        }
        coglet_types::encode_profile(&cbor(value)).unwrap()
    }

    #[test]
    fn retained_record_test_inputs_preserve_integer_bytes_and_golden_identity() {
        let (raw, value) = golden();
        assert_eq!(encoded(&value), raw);
        // Independent major-0/major-1 byte oracle, including the uint64 ceiling.
        assert_eq!(
            hex::encode(encoded(&json!([0, -1, u64::MAX]))),
            "8300201bffffffffffffffff"
        );
    }

    #[test]
    fn retained_record_closure_is_exact_and_has_no_router_or_adapter_roots() {
        use sha2::{Digest, Sha256};
        // Independently compared expression-for-expression with the pinned
        // snapshot. Preserve this pin after the whole snapshot crate is deleted.
        assert_eq!(
            hex::encode(Sha256::digest(SCHEMA.as_bytes())),
            "c27a6efa2ddf388668a764bb817fb077d4802df722ec3d641535a86141a2a493"
        );
        let rules: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
        let rules = rules.as_object().unwrap();
        assert_eq!(rules.len(), 43);
        assert!(rules.contains_key(ROOT));
        assert!(rules.keys().all(|k| k.starts_with("abi::")
            || k.starts_with("common::")
            || k.starts_with("database::")));
        for root in [
            "hub-request",
            "hub::hub-request",
            "surface-message",
            "abi::manifest",
            "database::db-manifest",
            "database::db-trace",
        ] {
            assert!(!rules.contains_key(root), "unexpected root {root}");
        }
    }

    #[test]
    fn retained_record_preserves_golden_bytes_and_rejects_current_versions() {
        let (raw, value) = golden();
        assert_eq!(encode(&decode(&raw).unwrap()).unwrap(), raw);
        assert!(coglet_types::decode(ROOT, &raw).is_err());
        for version in ["0.1", "1.0", "1.1", "2.0"] {
            let mut bad = value.clone();
            bad["version"] = json!(version);
            assert!(decode(&encoded(&bad)).is_err(), "version {version}");
        }
        let mut trailing = raw.clone();
        trailing.push(0);
        assert!(decode(&trailing).is_err());
        assert!(raw[0] == 0xb8 && raw[1] > 23);
        let mut noncanonical = vec![0xb9, 0, raw[1]];
        noncanonical.extend_from_slice(&raw[2..]);
        assert!(decode(&noncanonical).is_err());
    }

    #[test]
    fn retained_record_rejects_missing_unknown_nested_and_out_of_profile_fields() {
        let (_, value) = golden();
        for field in value.as_object().unwrap().keys() {
            let mut bad = value.clone();
            bad.as_object_mut().unwrap().remove(field);
            assert!(decode(&encoded(&bad)).is_err(), "missing {field}");
        }
        for (field, replacement) in [
            ("extra", json!(true)),
            ("step", json!(-1)),
            ("db_before", json!(-1)),
            ("record_hash", json!("AB".repeat(32))),
            ("status", json!("queued")),
            ("calls", json!([{"op":"unknown"}])),
            ("budgets", json!({"compute":1})),
            ("events", json!([{}])),
        ] {
            let mut bad = value.clone();
            bad[field] = replacement;
            assert!(decode(&encoded(&bad)).is_err(), "bad {field}");
        }
        for field in ["step", "logical_time", "seed", "db_before", "db_after"] {
            let mut boundary = value.clone();
            boundary[field] = json!(u64::MAX);
            // Schema validation, not semantic commit admission/hash verification.
            assert!(decode(&encoded(&boundary)).is_ok(), "uint64 {field}");
        }
    }
}
