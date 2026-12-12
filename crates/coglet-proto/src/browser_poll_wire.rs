use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserPollKey {
    pub request: String,
    pub kind: String,
    pub cursor: String,
    pub ordinal: u32,
}

impl BrowserPollKey {
    pub fn decode(value: &Value) -> Option<Self> {
        let key: Self = serde_json::from_value(value.clone()).ok()?;
        let id = |s: &str| {
            s.len() == 32
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        (id(&key.request)
            && id(&key.cursor)
            && matches!(key.kind.as_str(), "effect" | "provider")
            && (1..=4096).contains(&key.ordinal))
        .then_some(key)
    }
}

pub(super) fn valid(operation: &Value, body: &Value) -> bool {
    let hex = |v: &Value, size| {
        v.as_str().is_some_and(|s| {
            s.len() == size
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    };
    let shared = || {
        body.as_object().is_some_and(|b| b.len() == 4)
            && hex(&body["owner_lifetime"], 32)
            && body["clock"].as_u64().is_some_and(|n| n > 0)
            && BrowserPollKey::decode(&body["poll"]).is_some()
    };
    match operation.as_str() {
        Some("poll.begin") => shared() && hex(&body["digest"], 64),
        Some("poll.resolve") => {
            shared()
                && matches!(
                    body["progress"].as_str(),
                    Some("pending" | "complete" | "failed")
                )
        }
        _ => true,
    }
}

pub(super) fn valid_reply(request: &Value, result: &Value) -> bool {
    let key = &request["body"]["poll"];
    let len = result.as_object().map(|r| r.len());
    match request["operation"].as_str() {
        Some("poll.begin") => {
            len == Some(5)
                && result["poll"] == *key
                && matches!((result["unix"].as_u64(), result["expires"].as_u64()), (Some(a), Some(b)) if a < b)
                && matches!((result["clock"].as_u64(), result["deadline"].as_u64()), (Some(a), Some(b)) if a > 0 && a < b)
        }
        Some("poll.resolve") => len == Some(1) && result["resolved"] == *key,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_poll_wire_rejects_open_records_and_out_of_range_ordinals() {
        let fixtures: Vec<Value> = serde_json::from_str(include_str!(
            "../../../spec/fixtures/browser-poll/cases.json"
        ))
        .unwrap();
        for fixture in fixtures {
            let mut body = fixture["body"].clone();
            let operation = &fixture["operation"];
            assert!(valid(operation, &body));
            body["extra"] = Value::Bool(true);
            assert!(!valid(operation, &body));
            body.as_object_mut().unwrap().remove("extra");
            for ordinal in [0, 4097] {
                body["poll"]["ordinal"] = serde_json::json!(ordinal);
                assert!(!valid(operation, &body));
            }
        }
    }
}
