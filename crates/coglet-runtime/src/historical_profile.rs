//! Read-only retained artifact schemas from the pre-revision snapshot
//! 1e972a7c2f4071af346ba5dc45da1ec6cb7f2f01. This is the exact transitive
//! closure of the roots below, NOT a second protocol or an admission codec.
use coglet_types::Value;

const SCHEMA: &str = include_str!("historical_profile.json");
const ROOTS: &[&str] = &[
    "manifest",
    "step-record",
    "trace",
    "boundary-record",
    "abi::manifest",
    "abi::step-record",
    "abi::trace",
    "abi::boundary-record",
    "database::db-manifest",
    "database::db-step-record",
    "database::db-trace",
    "database::db-boundary-record",
    "hub-build-record",
    "hub-oid",
    "hub-status",
    "debug-read-request",
    "debug-write-request",
    "debug-pause-request",
    "debug-step-request",
];

type Result<T> = std::result::Result<T, String>;

pub(super) fn validate(rule: &str, value: &Value) -> Result<()> {
    if !ROOTS.contains(&rule) {
        return Err("not a retained artifact root".into());
    }
    coglet_types::validate_with_schema(SCHEMA, rule, value)
}

pub(super) fn decode(rule: &str, raw: &[u8]) -> Result<Value> {
    let value = coglet_types::decode_profile(raw)?;
    validate(rule, &value)?;
    Ok(value)
}

/// Only the original request shapes persisted by the manage receiver. Neither
/// a retired transfer nor install/delegation is a permissible historical root.
/// The caller must already own a private recovery scope, independent of the
/// ABI version: a current-version WAL can retain predecessor manage receipts.
pub(super) fn request(value: &Value) -> Result<()> {
    if !(crate::hash_upgrade::historical() || crate::hash_upgrade::recovering_manage()) {
        return Err("retained request outside private recovery".into());
    }
    let json: serde_json::Value = value.deserialized().map_err(|e| e.to_string())?;
    let rule = match json["method"].as_str() {
        Some("debug.read") => "debug-read-request",
        Some("debug.write") => "debug-write-request",
        Some("debug.pause") => "debug-pause-request",
        Some("debug.step") => "debug-step-request",
        _ => return Err("not a retained manage request".into()),
    };
    validate(rule, value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn retained_schema_digest_and_no_wire_roots() {
        assert_eq!(
            crate::digest(SCHEMA.as_bytes()),
            "07e15e132676c92ba264998008d454a9dbed130980dab1333e683d1cfeb7df35"
        );
        let schema: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
        assert_eq!(schema.as_object().unwrap().len(), 84);
        for root in [
            "hub-request",
            "hub-method",
            "hub-signed-delegation",
            "hub-install-request",
            "common::uint64",
            "missing",
        ] {
            assert!(validate(root, &Value::Null).is_err(), "{root}");
        }
    }

    // Replacement for the removed whole-snapshot version-boundary test: every
    // retained ABI/database rule must be identical to current except the exact
    // root version literals. No record field or nested shape may drift.
    #[test]
    fn retained_abi_database_rules_differ_only_at_explicit_versions() {
        let old: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
        let current: serde_json::Value = serde_json::from_str(coglet_types::SCHEMA_JSON).unwrap();
        fn bump(shape: &mut serde_json::Value) {
            match shape {
                serde_json::Value::Object(map) => {
                    if map.get("name").and_then(|v| v.as_str()) == Some("version") {
                        let literal = &mut map["type"]["value"];
                        match literal.as_str() {
                            Some("0.1") => *literal = json!("1.0"),
                            Some("0.2") => *literal = json!("1.1"),
                            _ => {}
                        }
                    }
                    for value in map.values_mut() {
                        bump(value);
                    }
                }
                serde_json::Value::Array(items) => {
                    for item in items {
                        bump(item);
                    }
                }
                _ => {}
            }
        }
        let mut checked = 0;
        for (name, shape) in old.as_object().unwrap() {
            if name.starts_with("abi::")
                || name.starts_with("database::")
                || ["manifest", "step-record", "boundary-record", "trace"].contains(&name.as_str())
            {
                let mut expected = shape.clone();
                bump(&mut expected);
                assert_eq!(current.get(name), Some(&expected), "{name}");
                checked += 1;
            }
        }
        assert!(checked > 20);
    }

    #[test]
    fn retained_requests_require_private_scope_and_keep_original_bytes() {
        let request = json!({"method":"debug.pause", "target":format!("coglet:{}", "b".repeat(64)),
            "correlation_id":"c".repeat(32), "timeout_ms":1000, "params":{},
            "context":{"actor":format!("hub:{}", "a".repeat(64))}});
        let value = crate::profile_value(&request, 0).unwrap();
        let original = coglet_types::encode_profile(&value).unwrap();
        assert!(super::request(&value).is_err());
        crate::hash_upgrade::recovering_manage_scope(|| super::request(&value)).unwrap();
        assert!(super::request(&value).is_err());
        assert_eq!(coglet_types::encode_profile(&value).unwrap(), original);
        assert!(coglet_types::validate("hub-request", &value).is_err());
        let mut extra = request;
        extra["unexpected"] = json!(true);
        crate::hash_upgrade::recovering_manage_scope(|| {
            assert!(super::request(&crate::profile_value(&extra, 0).unwrap()).is_err());
            extra["method"] = json!("hub.install");
            assert!(super::request(&crate::profile_value(&extra, 0).unwrap()).is_err());
        });
    }

    #[test]
    fn original_build_record_is_closed_canonical_and_version_disjoint() {
        let old = json!({"version":"0.1", "source_commit":"ab".repeat(20),
            "recipe_sha256":"aa".repeat(32), "policy_sha256":"bb".repeat(32),
            "transform_sha256":"cc".repeat(32), "original_sha256":"dd".repeat(32),
            "rewritten_sha256":"ee".repeat(32)});
        let value = crate::profile_value(&old, 0).unwrap();
        let original = coglet_types::encode_profile(&value).unwrap();
        assert!(coglet_types::decode("hub-build-record", &original).is_err());
        assert_eq!(
            coglet_types::encode_profile(&decode("hub-build-record", &original).unwrap()).unwrap(),
            original
        );
        let mut trailing = original.clone();
        trailing.push(0);
        assert!(decode("hub-build-record", &trailing).is_err());
        for mutation in [json!(null), json!([]), json!({"version":"0.1"})] {
            assert!(
                validate(
                    "hub-build-record",
                    &crate::profile_value(&mutation, 0).unwrap()
                )
                .is_err()
            );
        }
        for key in old.as_object().unwrap().keys() {
            let mut missing = old.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(
                validate(
                    "hub-build-record",
                    &crate::profile_value(&missing, 0).unwrap()
                )
                .is_err()
            );
        }
        let mut current = old.clone();
        current.as_object_mut().unwrap().remove("source_commit");
        current["version"] = json!("2.0");
        current["source_tree"] = json!("ab".repeat(32));
        let selected = crate::profile_value(&current, 0).unwrap();
        coglet_types::validate("hub-build-record", &selected).unwrap();
        assert!(validate("hub-build-record", &selected).is_err());
        current["version"] = json!("1.0");
        let rejected = crate::profile_value(&current, 0).unwrap();
        assert!(coglet_types::validate("hub-build-record", &rejected).is_err());
        assert!(validate("hub-build-record", &rejected).is_err());
        let mut extra = old;
        extra["unexpected"] = json!(true);
        assert!(
            validate(
                "hub-build-record",
                &crate::profile_value(&extra, 0).unwrap()
            )
            .is_err()
        );
        assert!(validate("hub-oid", &Value::Text("a".repeat(40))).is_ok());
        assert!(validate("hub-oid", &Value::Text("a".repeat(64))).is_err());
    }
}
