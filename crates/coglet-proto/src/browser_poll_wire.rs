use crate::transport::{TransportError, error, validate, validate_unknown_envelope};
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
        (hex(&key.request, 32)
            && hex(&key.cursor, 32)
            && matches!(key.kind.as_str(), "effect" | "provider")
            && (1..=4096).contains(&key.ordinal))
        .then_some(key)
    }
}

pub(super) fn check_request(request: &Value) -> Result<(), TransportError> {
    validate_unknown_envelope(request)?;
    validate("coglet-id", &request["target"])?;
    let params = &request["params"];
    if request.get("context").is_some()
        || params.as_object().is_none_or(|p| p.len() != 2)
        || !params["body"].is_object()
        || !valid(&params["operation"], &params["body"])
    {
        return Err(error("browser work request shape"));
    }
    Ok(())
}

pub(super) fn check_reply(request: &Value, reply: &Value) -> Result<(), TransportError> {
    if reply.as_object().is_none_or(|o| o.len() != 3)
        || reply["correlation_id"] != request["correlation_id"]
        || !reply["result"].is_object()
        || !valid_reply(&request["params"], &reply["result"])
    {
        return Err(error("browser work reply shape"));
    }
    validate("profile-map", &reply["result"])
}

fn hex(value: &str, size: usize) -> bool {
    value.len() == size
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid(operation: &Value, body: &Value) -> bool {
    let shared = || {
        body.as_object().is_some_and(|b| b.len() == 4)
            && body["owner_lifetime"]
                .as_str()
                .is_some_and(|id| hex(id, 32))
            && body["clock"].as_u64().is_some_and(|n| n > 0)
            && BrowserPollKey::decode(&body["poll"]).is_some()
    };
    match operation.as_str() {
        Some("poll.begin") => {
            shared()
                && body["digest"]
                    .as_str()
                    .is_some_and(|digest| hex(digest, 64))
        }
        Some("poll.resolve") => {
            shared()
                && matches!(
                    body["progress"].as_str(),
                    Some("pending" | "complete" | "failed")
                )
        }
        Some(
            "open" | "intent.request" | "intent.complete" | "intent.cancel" | "intent.assign.ack"
            | "intent.report.ack",
        ) => true,
        _ => false,
    }
}

fn valid_reply(request: &Value, result: &Value) -> bool {
    let key = &request["body"]["poll"];
    let len = result.as_object().map(|r| r.len());
    match request["operation"].as_str() {
        Some("poll.begin") => {
            (len == Some(1) && result["refused"] == *key)
                || len == Some(5)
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
