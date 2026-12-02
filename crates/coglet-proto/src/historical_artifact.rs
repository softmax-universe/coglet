//! Read-only validation of retained signed artifacts, not a second wire schema.
//!
//! The 14-rule closure is copied without semantic changes from the implementation
//! snapshot at 1e972a7c2f4071af346ba5dc45da1ec6cb7f2f01. It contains only signed
//! ref and build-record roots and their dependencies: no request, delegation,
//! method, reply, transfer or ABI roots. Current admission uses current types.
use coglet_router_types::Value;

const SCHEMA: &str = include_str!("historical_artifact.json");

pub(crate) fn validate(rule: &str, value: &Value) -> Result<(), String> {
    if !matches!(rule, "hub-signed-ref" | "hub-build-record") {
        return Err("not a retained artifact root".into());
    }
    coglet_router_types::validate_with_schema(SCHEMA, rule, value)
}

pub(crate) fn decode_build_record(raw: &[u8]) -> Result<serde_json::Value, String> {
    let value = coglet_router_types::decode_profile(raw)?;
    validate("hub-build-record", &value)?;
    value.deserialized().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn retained_schema_cannot_validate_wire_or_internal_helper_roots() {
        let rules: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
        assert_eq!(rules.as_object().unwrap().len(), 14);
        for name in rules.as_object().unwrap().keys() {
            assert!(!name.contains("request") && !name.contains("delegation"));
        }
        for rule in [
            "hub-request",
            "hub-reply",
            "hub-signed-delegation",
            "hub-method",
            "step-record",
            "common::uint64",
            "hub::hub-ref-statement",
        ] {
            assert!(
                validate(rule, &Value::Null)
                    .unwrap_err()
                    .contains("artifact root")
            );
        }
    }

    #[test]
    fn retained_signed_ref_shape_rejects_unknown_missing_and_out_of_profile_fields() {
        let vectors: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/fixtures/history/pre-manage-signatures.json"
        ))
        .unwrap();
        let mut count = 0;
        for mut signed in vectors {
            if signed["statement"]["purpose"] == "delegation" {
                continue;
            }
            count += 1;
            signed.as_object_mut().unwrap().remove("preimage_hex");
            let check = |v: &serde_json::Value| {
                let v = crate::wire::profile(v).unwrap();
                validate("hub-signed-ref", &v)
            };
            assert!(check(&signed).is_ok());
            for field in signed.as_object().unwrap().keys() {
                let mut bad = signed.clone();
                bad.as_object_mut().unwrap().remove(field);
                assert!(check(&bad).is_err(), "missing {field}");
            }
            for field in signed["statement"].as_object().unwrap().keys() {
                let mut bad = signed.clone();
                bad["statement"].as_object_mut().unwrap().remove(field);
                assert!(check(&bad).is_err(), "missing statement {field}");
            }
            for (field, value) in [
                ("generation", json!(-1)),
                ("old", json!("AB".repeat(20))),
                ("new", json!("ab".repeat(32))),
                ("ref", json!("refs/heads/other")),
                ("purpose", json!("delegation")),
                ("extra", json!(true)),
            ] {
                let mut bad = signed.clone();
                bad["statement"][field] = value;
                assert!(check(&bad).is_err(), "statement {field}");
            }
            let mut extra = signed.clone();
            extra["extra"] = json!(true);
            assert!(check(&extra).is_err());
            signed["statement"]["generation"] = json!(u64::MAX);
            assert!(check(&signed).is_ok());
        }
        assert_eq!(count, 3);
    }

    #[test]
    fn retained_build_record_is_closed_canonical_and_version_disjoint() {
        let record = json!({"version":"0.1", "source_commit":"ab".repeat(20),
            "recipe_sha256":"11".repeat(32), "policy_sha256":"22".repeat(32),
            "transform_sha256":"33".repeat(32), "original_sha256":"44".repeat(32),
            "rewritten_sha256":"55".repeat(32)});
        let encode = |v: &serde_json::Value| crate::wire::encode(v).unwrap();
        let raw = encode(&record);
        assert_eq!(decode_build_record(&raw).unwrap(), record);
        assert!(coglet_router_types::decode("hub-build-record", &raw).is_err());
        for field in record.as_object().unwrap().keys() {
            let mut bad = record.clone();
            bad.as_object_mut().unwrap().remove(field);
            assert!(
                decode_build_record(&encode(&bad)).is_err(),
                "missing {field}"
            );
        }
        for (field, value) in [
            ("unexpected", json!(true)),
            ("version", json!("2.0")),
            ("source_commit", json!("ab".repeat(32))),
            ("rewritten_sha256", json!("AB".repeat(32))),
        ] {
            let mut bad = record.clone();
            bad[field] = value;
            assert!(decode_build_record(&encode(&bad)).is_err(), "{field}");
        }
        let mut trailing = raw.clone();
        trailing.push(0);
        assert!(decode_build_record(&trailing).is_err());
        // Non-shortest encoding of the initial seven-entry map.
        let mut noncanonical = vec![0xb8, 7];
        noncanonical.extend_from_slice(&raw[1..]);
        assert!(decode_build_record(&noncanonical).is_err());
    }
}
