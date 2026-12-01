//! Router 2.2 `hub.realtime_token` wire shapes (ADR-0050).
//!
//! The serving router still validates against the frozen `coglet-types-hub0`
//! snapshot, which must not be regenerated. Until the separate hub/0 migration
//! lands, this module is an exact, closed overlay for this one method: it accepts
//! only the shapes in `spec/messages/hub.cddl` (`hub-realtime_token-request`,
//! `hub-realtime-token-result`) and delegates every other rule to hub/0 unchanged.
//! Delete it with the migration. It grants nothing and never reads a secret.
use serde_json::Value;

pub const METHOD: &str = "hub.realtime_token";
pub const ROUTES: [&str; 2] = ["openai_realtime", "gemini_live"];

fn closed(value: &Value, keys: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|m| m.len() == keys.len() && keys.iter().all(|k| m.contains_key(*k)))
}
fn graphic(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && text.bytes().all(|b| (0x21..=0x7e).contains(&b))
}
fn base(rule: &str, value: &Value) -> bool {
    crate::wire::profile(value).is_ok_and(|v| coglet_types::validate(rule, &v).is_ok())
}

/// True only for a closed `hub-realtime_token-request` (also profile-checked).
pub fn valid_request(request: &Value) -> bool {
    closed(
        request,
        &["method", "target", "correlation_id", "timeout_ms", "params"],
    ) && request["method"] == METHOD
        && request["target"].is_null()
        && base("correlation-id", &request["correlation_id"])
        && base("hub-timeout", &request["timeout_ms"])
        && closed(&request["params"], &["route"])
        && request["params"]["route"]
            .as_str()
            .is_some_and(|r| ROUTES.contains(&r))
}

/// True only for a closed `hub-realtime-token-result`.
pub fn valid_result(result: &Value) -> bool {
    let wss = |u: &str| {
        u.strip_prefix("wss://").is_some_and(|rest| {
            let (host, path) = rest.split_once('/').unwrap_or(("", ""));
            !host.is_empty()
                && host.len() <= 253
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
                && path.len() <= 1024
                && path.bytes().all(|b| (0x21..=0x7e).contains(&b))
        })
    };
    closed(result, &["route", "token", "expires_at", "model", "url"])
        && crate::wire::profile(result).is_ok()
        && result["route"]
            .as_str()
            .is_some_and(|r| ROUTES.contains(&r))
        && result["token"].as_str().is_some_and(|t| graphic(t, 4096))
        && result["expires_at"].as_u64().is_some()
        && result["model"].as_str().is_some_and(|m| {
            !m.is_empty()
                && m.len() <= 128
                && m.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
        })
        && result["url"].as_str().is_some_and(wss)
}

/// Hub/0 validation plus the exact 2.2 overlay. Fail closed.
pub fn valid(rule: &str, value: &Value) -> bool {
    match rule {
        "hub-method" if value == METHOD => true,
        "hub-request" if value["method"] == METHOD => valid_request(value),
        "hub-realtime-token-result" => valid_result(value),
        "hub-frame" | "hub-success"
            if value["type"] == "reply"
                && value["result"].is_object()
                && value["result"].get("token").is_some() =>
        {
            closed(value, &["type", "correlation_id", "result"])
                && base("correlation-id", &value["correlation_id"])
                && valid_result(&value["result"])
        }
        _ => base(rule, value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn request() -> Value {
        json!({"method":METHOD,"target":null,"correlation_id":"ab".repeat(16),"timeout_ms":1000,"params":{"route":"openai_realtime"}})
    }
    fn result() -> Value {
        json!({"route":"gemini_live","token":"auth_tokens/x","expires_at":9,"model":"m-1","url":"wss://h.example/ws?a=b"})
    }
    #[test]
    fn request_is_closed_and_contextless() {
        assert!(valid("hub-request", &request()));
        for mutate in [
            |r: &mut Value| r["params"]["extra"] = json!(1),
            |r: &mut Value| r["context"] = json!({"actor":"x"}),
            |r: &mut Value| r["params"]["route"] = json!("local_mac"),
            |r: &mut Value| r["target"] = json!("coglet:a"),
            |r: &mut Value| r["timeout_ms"] = json!(0),
            |r: &mut Value| r["method"] = json!("hub.realtime_token "),
        ] {
            let mut r = request();
            mutate(&mut r);
            assert!(!valid("hub-request", &r), "{r}");
        }
    }
    #[test]
    fn result_shape_and_bounds() {
        assert!(valid_result(&result()));
        for (k, v) in [
            ("token", json!("")),
            ("token", json!("a b")),
            ("url", json!("ws://h.example/")),
            ("url", json!("wss://u:p@h.example/")),
            ("route", json!("text")),
            ("expires_at", json!(-1)),
        ] {
            let mut r = result();
            r[k] = v;
            assert!(!valid_result(&r), "{k}");
        }
        let frame = json!({"type":"reply","correlation_id":"ab".repeat(16),"result":result()});
        assert!(valid("hub-frame", &frame));
        assert!(!valid("hub-mutation-receipt", &result()));
    }
}
