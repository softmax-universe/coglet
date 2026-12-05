//! Explicit release-pinned intent payload validation. Old sessions/WALs retain v1.
//! Validation grants no execution, memory-write or provider disclosure authority.
use crate::{Error, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

pub(crate) const LEGACY_PIN: &str =
    "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346";
fn rules(pin: &str) -> Result<&'static str> {
    static OLD: OnceLock<std::result::Result<String, ()>> = OnceLock::new();
    static BROWSER: OnceLock<std::result::Result<String, ()>> = OnceLock::new();
    let (cache, raw): (&_, &[u8]) = match pin {
        LEGACY_PIN => (
            &OLD,
            include_bytes!("../../../spec/catalogs/intent.catalog.v1.json"),
        ),
        coglet_types_current::browser_work::INTENT_PIN => (
            &BROWSER,
            include_bytes!("../../../spec/catalogs/intent.catalog.v2.json"),
        ),
        _ => return Err(Error::Unavailable),
    };
    cache
        .get_or_init(|| {
            if hex::encode(Sha256::digest(raw)) != pin {
                return Err(());
            }
            let catalog: Value = serde_json::from_slice(raw).map_err(|_| ())?;
            serde_json::to_string(catalog.get("rules").ok_or(())?).map_err(|_| ())
        })
        .as_ref()
        .map(String::as_str)
        .map_err(|_| Error::Unavailable)
}
/// Existing callers deliberately stay on the legacy pin. New browser custody
/// must select v2 explicitly at both ends, never by observing a payload kind.
pub(crate) fn validate_payload(operation: &str, payload: &Value) -> Result<()> {
    validate_payload_at_pin(LEGACY_PIN, operation, payload)
}
pub(crate) fn validate_payload_at_pin(pin: &str, operation: &str, payload: &Value) -> Result<()> {
    let rule = match operation {
        "intent.request" | "intent.assign" => "intent-request",
        "intent.complete" | "intent.report" => "intent-report",
        "intent.cancel" => "intent-cancel",
        _ => return Err(Error::Denied),
    };
    let raw = coglet_proto::wire::encode(payload).map_err(|_| Error::Invalid)?;
    if matches!(operation, "intent.request" | "intent.assign") && raw.len() > 8192 {
        return Err(Error::Invalid);
    }
    let value = coglet_types_current::decode_profile(&raw).map_err(|_| Error::Invalid)?;
    coglet_types_current::validate_with_schema(rules(pin)?, rule, &value)
        .map_err(|_| Error::Invalid)?;
    if matches!(operation, "intent.request" | "intent.assign")
        && payload["kind"] == "do"
        && coglet_types_current::browser_work::command_url(
            payload["text"].as_str().ok_or(Error::Invalid)?,
        )
        .is_none()
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use coglet_types_current::browser_work::INTENT_PIN;
    use serde_json::json;
    fn browser() -> Value {
        json!({"request":"1".repeat(32),"owner":format!("coglet:{}","a".repeat(64)),
        "executor":format!("coglet:{}","b".repeat(64)),"turn":"2".repeat(32),"call":"3".repeat(32),
        "epoch":1,"deadline":100,"kind":"do","app":"browser","text":"open https://example.com/"})
    }
    #[test]
    fn explicit_new_pin_only_old_sessions_refuse_do() {
        let p = browser();
        assert!(validate_payload("intent.request", &p).is_err());
        assert!(validate_payload_at_pin(INTENT_PIN, "intent.request", &p).is_ok());
        assert!(validate_payload_at_pin(&"0".repeat(64), "intent.request", &p).is_err());
        assert_eq!(
            include_str!("../../../spec/catalogs/intent.catalog.v1.sha256").trim(),
            LEGACY_PIN
        );
        assert_eq!(
            include_str!("../../../spec/catalogs/intent.catalog.v2.sha256").trim(),
            INTENT_PIN
        );
    }
    #[test]
    fn exact_alias_vocabulary_and_closed_union() {
        for (k, v) in [
            ("app", "Browser"),
            ("app", "browser "),
            ("app", "*"),
            ("text", "Open https://example.com/"),
            ("text", "open https://example.com/?secret=x"),
            ("text", "open https://example.com/\n"),
        ] {
            let mut p = browser();
            p[k] = json!(v);
            assert!(validate_payload_at_pin(INTENT_PIN, "intent.assign", &p).is_err());
        }
        let mut p = browser();
        p["kind"] = json!("ask");
        assert!(validate_payload_at_pin(INTENT_PIN, "intent.request", &p).is_err());
        p.as_object_mut().unwrap().remove("app");
        assert!(validate_payload_at_pin(LEGACY_PIN, "intent.request", &p).is_ok());
    }
}
