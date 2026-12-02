//! Current strict codec with private read-only retained-artifact validation.
use coglet_types::Value;

#[path = "historical_profile.rs"]
mod historical;

type Result<T> = std::result::Result<T, String>;

pub(crate) fn validate(rule: &str, value: &Value) -> Result<()> {
    let projected = crate::hash_upgrade::current_projection(rule, value)?;
    if let Some(selected) = projected {
        return coglet_types::validate(rule, &selected);
    }
    if rule == "hub-oid" {
        // Used only by original authenticated root/code identity validation.
        return historical::validate(rule, value);
    }
    if rule == "hub-request" {
        let json: serde_json::Value = value.deserialized().map_err(|e| e.to_string())?;
        if json["method"]
            .as_str()
            .is_some_and(|m| m.starts_with("debug."))
        {
            return historical::request(value);
        }
    }
    if rule == "hub-status" {
        let json: serde_json::Value = value.deserialized().map_err(|e| e.to_string())?;
        if json.get("live_tree").is_none() {
            // Read-only projection of retained 40-digit managed identities;
            // the actual protocol Session still validates current wire status.
            return historical::validate(rule, value);
        }
    }
    if crate::hash_upgrade::historical() {
        let json: serde_json::Value = value.deserialized().map_err(|e| e.to_string())?;
        if crate::hash_upgrade::legacy_version(&json["version"]) {
            return historical::validate(rule, value);
        }
    }
    coglet_types::validate(rule, value)
}

pub(crate) fn encode(rule: &str, value: &Value) -> Result<Vec<u8>> {
    validate(rule, value)?;
    coglet_types::encode_profile(value)
}

pub(crate) fn decode(rule: &str, raw: &[u8]) -> Result<Value> {
    let value = coglet_types::decode_profile(raw)?;
    validate(rule, &value)?;
    Ok(value)
}

/// Version-disjoint build records during runtime custody migration. New patch
/// admission separately requires 2.0; 0.1 remains readable for retained roots.
/// Each decoder validates the complete closed record; malformed current data
/// cannot fall through to a historical schema with different field meanings.
pub(crate) fn decode_build_record(raw: &[u8]) -> Result<serde_json::Value> {
    if let Ok(value) = coglet_types::decode("hub-build-record", raw) {
        return value.deserialized().map_err(|e| e.to_string());
    }
    historical::decode("hub-build-record", raw)?
        .deserialized()
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_family_and_original_build_reader_are_disjoint() {
        let name = Value::Text("softmax.app.state".into());
        assert!(coglet_types::validate("surface02::s02-capability-name", &name).is_ok());
        assert!(validate("surface02::s02-capability-name", &name).is_ok());
        assert!(validate("capability-name", &name).is_err());
        assert!(validate("surface02::missing", &name).is_err());
        let old = serde_json::json!({"version":"0.1", "source_commit":"ab".repeat(20),
            "recipe_sha256":"aa".repeat(32), "policy_sha256":"bb".repeat(32),
            "transform_sha256":"cc".repeat(32), "original_sha256":"dd".repeat(32),
            "rewritten_sha256":"ee".repeat(32)});
        let value = crate::profile_value(&old, 0).unwrap();
        assert!(validate("hub-build-record", &value).is_err());
        let bytes = coglet_types::encode_profile(&value).unwrap();
        assert!(coglet_types::decode("hub-build-record", &bytes).is_err());
        assert_eq!(decode_build_record(&bytes).unwrap(), old);
        let mut extra = old;
        extra["unexpected"] = serde_json::json!(true);
        assert!(
            validate(
                "hub-build-record",
                &crate::profile_value(&extra, 0).unwrap()
            )
            .is_err()
        );
    }

    #[test]
    fn selected_codec_preserves_integer_boundaries_and_closed_validation() {
        let event = serde_json::json!({
            "source":format!("surface:{}", "b".repeat(64)), "kind":"softmax.app.changed", "seq":u64::MAX,
            "logical_time":0, "correlation_id":"1".repeat(32),
            "payload":{"low":i64::MIN,"high":u64::MAX}
        });
        let value = crate::profile_value(&event, 0).unwrap();
        let raw = encode("surface02::s02-event", &value).unwrap();
        assert_eq!(raw, coglet_types::encode_profile(&value).unwrap());
        let decoded = decode("surface02::s02-event", &raw).unwrap();
        assert_eq!(coglet_types::encode_profile(&decoded).unwrap(), raw);
        assert_eq!(decoded.deserialized::<serde_json::Value>().unwrap(), event);
        assert!(decode("event", &raw).is_err());
        let bad = Value::Map(vec![(Value::Text("unexpected".into()), Value::Bool(true))]);
        assert!(encode("surface02::s02-event", &bad).is_err());
    }
}
