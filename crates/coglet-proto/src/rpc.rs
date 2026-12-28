//! Wire validation for generic authenticated `hub.rpc` calls over `coglet/hub/0`.
use crate::transport::{TransportError, error, validate, validate_unknown_envelope};
use serde_json::Value;

pub const METHOD: &str = "hub.rpc";
pub const MAX_OP_LEN: usize = 128;

fn valid_op(op: &str) -> bool {
    !op.is_empty() && op.len() <= MAX_OP_LEN && op.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// Validate a closed `hub.rpc` request envelope.
///
/// Expected shape:
/// ```json
/// {
///   "method": "hub.rpc",
///   "target": null,
///   "correlation_id": "<32-char lowercase hex>",
///   "timeout_ms": 5000,
///   "params": {
///     "op": "example.op",
///     "args": { ... } // optional; any CBOR-profile value
///   }
/// }
/// ```
pub fn check_request(request: &Value) -> Result<(), TransportError> {
    validate_unknown_envelope(request)?;
    if request["method"] != METHOD
        || !request["target"].is_null()
        || request.get("context").is_some()
    {
        return Err(error("hub.rpc request envelope"));
    }
    let Some(params) = request["params"].as_object() else {
        return Err(error("hub.rpc params map"));
    };
    if !params
        .keys()
        .all(|key| matches!(key.as_str(), "op" | "args"))
    {
        return Err(error("hub.rpc unknown params field"));
    }
    if !params
        .get("op")
        .and_then(Value::as_str)
        .is_some_and(valid_op)
    {
        return Err(error("hub.rpc invalid op"));
    }
    Ok(())
}

/// Validate a `hub.rpc` result object (deterministic CBOR profile map).
pub fn check_result(result: &Value) -> Result<(), TransportError> {
    if !result.is_object() {
        return Err(error("hub.rpc result must be object"));
    }
    validate("profile-map", result)
}

/// Validate a `hub.rpc` terminal reply frame.
pub fn check_reply(request: &Value, reply: &Value) -> Result<(), TransportError> {
    if reply.as_object().is_none_or(|o| o.len() != 3)
        || reply["type"] != "reply"
        || reply["correlation_id"] != request["correlation_id"]
    {
        return Err(error("hub.rpc reply shape"));
    }
    check_result(&reply["result"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_request() -> Value {
        json!({
            "method": METHOD,
            "target": null,
            "correlation_id": "ab".repeat(16),
            "timeout_ms": 5000,
            "params": {
                "op": "example.ping",
                "args": {"count": 1}
            }
        })
    }

    #[test]
    fn valid_request_and_reply_pass() {
        let req = sample_request();
        assert!(check_request(&req).is_ok());

        let mut no_args = sample_request();
        no_args["params"].as_object_mut().unwrap().remove("args");
        assert!(check_request(&no_args).is_ok());

        let reply = json!({
            "type": "reply",
            "correlation_id": "ab".repeat(16),
            "result": {"ok": true, "items": [1, 2, 3]}
        });
        assert!(check_reply(&req, &reply).is_ok());
    }

    #[test]
    fn invalid_requests_are_rejected() {
        for mutate in [
            |r: &mut Value| r["target"] = json!("coglet:abc"),
            |r: &mut Value| r["context"] = json!({"actor": "x"}),
            |r: &mut Value| r["params"]["op"] = json!(""),
            |r: &mut Value| r["params"]["op"] = json!("bad op"),
            |r: &mut Value| r["params"]["op"] = json!("a".repeat(MAX_OP_LEN + 1)),
            |r: &mut Value| r["params"]["extra"] = json!(true),
            |r: &mut Value| {
                r["params"].as_object_mut().unwrap().remove("op");
            },
        ] {
            let mut req = sample_request();
            mutate(&mut req);
            assert!(check_request(&req).is_err(), "{req}");
        }
    }
}
