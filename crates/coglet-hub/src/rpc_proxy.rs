//! Domain-agnostic authenticated `hub.rpc` Unix-socket forwarder for `coglet-hub`.
//!
//! Wire framing over the local AF_UNIX stream socket (matching `operator.sock`):
//! - Request:  `[u32 big-endian length][UTF-8 JSON]`
//! - Response: `[u32 big-endian length][UTF-8 JSON]`
//!
//! Request JSON:
//! ```json
//! {
//!   "peer": "<iroh EndpointId>",
//!   "node_id": "<device node_id or null>",
//!   "role": "<device role or null>",
//!   "name": "<device name or null>",
//!   "correlation_id": "<32-char hex>",
//!   "op": "<params.op>",
//!   "args": { ... }
//! }
//! ```
//!
//! Response JSON:
//! - Success: `{"ok": true, "result": { ... }}` (`result` must be a CBOR-profile object)
//! - Error:   `{"ok": false, "error": {"code": "...", "message": "...", "retryable": false, "details": {}}}`
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

pub const DEFAULT_TIMEOUT_MS: u64 = 15_000;
pub const MAX_TIMEOUT_MS: u64 = 60_000;
pub const DEFAULT_MAX_BYTES: usize = coglet_proto::wire::MAX_FRAME;

fn default_timeout_ms() -> u64 {
    DEFAULT_TIMEOUT_MS
}

fn default_max_bytes() -> usize {
    DEFAULT_MAX_BYTES
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RpcProxyConfig {
    pub socket: PathBuf,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_max_bytes")]
    pub max_bytes: usize,
    #[serde(default)]
    pub allowed_roles: Vec<String>,
}

impl RpcProxyConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !self.socket.is_absolute() {
            return Err("rpc_proxy.socket must be an absolute path".into());
        }
        if self.timeout_ms == 0 || self.timeout_ms > MAX_TIMEOUT_MS {
            return Err("rpc_proxy.timeout_ms must be between 1 and 60000".into());
        }
        if self.max_bytes == 0 || self.max_bytes > coglet_proto::wire::MAX_FRAME {
            return Err("rpc_proxy.max_bytes out of range".into());
        }
        if self
            .allowed_roles
            .iter()
            .any(|r| !matches!(r.as_str(), "pod" | "client" | "hub"))
        {
            return Err("rpc_proxy.allowed_roles contains invalid role".into());
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum ForwardError {
    PayloadTooLarge,
    Timeout,
    Unavailable,
}

/// Forward a single authenticated `hub.rpc` request over the configured local Unix socket.
pub async fn forward(
    config: &RpcProxyConfig,
    payload: &Value,
    timeout: Duration,
) -> Result<Value, ForwardError> {
    let bytes = serde_json::to_vec(payload).map_err(|_| ForwardError::Unavailable)?;
    if bytes.is_empty() || bytes.len() > config.max_bytes {
        return Err(ForwardError::PayloadTooLarge);
    }
    let len = u32::try_from(bytes.len()).map_err(|_| ForwardError::PayloadTooLarge)?;
    let max_bytes = config.max_bytes;
    let socket = config.socket.clone();

    tokio::time::timeout(timeout, async move {
        let mut stream = UnixStream::connect(&socket)
            .await
            .map_err(|_| ForwardError::Unavailable)?;
        stream
            .write_u32(len)
            .await
            .map_err(|_| ForwardError::Unavailable)?;
        stream
            .write_all(&bytes)
            .await
            .map_err(|_| ForwardError::Unavailable)?;
        stream
            .flush()
            .await
            .map_err(|_| ForwardError::Unavailable)?;

        let resp_len = stream
            .read_u32()
            .await
            .map_err(|_| ForwardError::Unavailable)? as usize;
        if resp_len == 0 || resp_len > max_bytes {
            return Err(ForwardError::Unavailable);
        }
        let mut buf = vec![0u8; resp_len];
        stream
            .read_exact(&mut buf)
            .await
            .map_err(|_| ForwardError::Unavailable)?;
        serde_json::from_slice(&buf).map_err(|_| ForwardError::Unavailable)
    })
    .await
    .map_err(|_| ForwardError::Timeout)?
}

fn valid_error_code(code: &str) -> bool {
    matches!(
        code,
        "invalid_argument"
            | "unsupported_version"
            | "unauthenticated"
            | "permission_denied"
            | "not_found"
            | "conflict"
            | "resource_exhausted"
            | "deadline_exceeded"
            | "cancelled"
            | "unavailable"
            | "internal"
    )
}

/// Convert a decoded Unix-socket JSON response into a schema-valid `coglet/hub/0` frame.
pub fn decode_backend_response(
    correlation_id: Value,
    response: Value,
) -> Result<Value, crate::Error> {
    let ok = response.get("ok").and_then(Value::as_bool);
    match ok {
        Some(true) => {
            let result = response.get("result").ok_or(crate::Error::Unavailable)?;
            coglet_proto::rpc::check_result(result).map_err(|_| crate::Error::Unavailable)?;
            let frame = json!({
                "type": "reply",
                "correlation_id": correlation_id,
                "result": result,
            });
            let encoded =
                coglet_proto::wire::encode(&frame).map_err(|_| crate::Error::Unavailable)?;
            if encoded.len() > coglet_proto::wire::MAX_FRAME {
                return Err(crate::Error::Full);
            }
            Ok(frame)
        }
        Some(false) => {
            let err = response.get("error").and_then(Value::as_object);
            let code = err
                .and_then(|e| e.get("code"))
                .and_then(Value::as_str)
                .filter(|c| valid_error_code(c))
                .unwrap_or("internal");
            let message = err
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .filter(|m| !m.is_empty())
                .unwrap_or(code);
            let retryable = err
                .and_then(|e| e.get("retryable"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let details = err
                .and_then(|e| e.get("details"))
                .filter(|d| coglet_proto::rpc::check_result(d).is_ok())
                .cloned()
                .unwrap_or_else(|| json!({}));
            let frame = json!({
                "type": "error",
                "correlation_id": correlation_id,
                "error": {
                    "code": code,
                    "message": message,
                    "retryable": retryable,
                    "details": details,
                }
            });
            let valid_frame = coglet_proto::wire::encode(&frame).is_ok_and(|encoded| {
                encoded.len() <= coglet_proto::wire::MAX_FRAME
                    && coglet_types::decode_profile(&encoded)
                        .is_ok_and(|v| coglet_types::validate("hub-frame", &v).is_ok())
            });
            if valid_frame {
                Ok(frame)
            } else {
                Ok(json!({
                    "type": "error",
                    "correlation_id": correlation_id,
                    "error": {
                        "code": code,
                        "message": code,
                        "retryable": retryable,
                        "details": {},
                    }
                }))
            }
        }
        None => Err(crate::Error::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_validation_rejects_invalid_values() {
        let valid = RpcProxyConfig {
            socket: PathBuf::from("/tmp/rpc.sock"),
            timeout_ms: 5000,
            max_bytes: 65536,
            allowed_roles: vec!["pod".into(), "client".into()],
        };
        assert!(valid.validate().is_ok());

        let mut relative = valid.clone();
        relative.socket = PathBuf::from("relative.sock");
        assert!(relative.validate().is_err());

        let mut zero_timeout = valid.clone();
        zero_timeout.timeout_ms = 0;
        assert!(zero_timeout.validate().is_err());

        let mut huge_timeout = valid.clone();
        huge_timeout.timeout_ms = MAX_TIMEOUT_MS + 1;
        assert!(huge_timeout.validate().is_err());

        let mut bad_bytes = valid.clone();
        bad_bytes.max_bytes = coglet_proto::wire::MAX_FRAME + 1;
        assert!(bad_bytes.validate().is_err());

        let mut bad_role = valid;
        bad_role.allowed_roles = vec!["admin".into()];
        assert!(bad_role.validate().is_err());
    }

    #[test]
    fn decode_backend_response_handles_success_error_and_malformed() {
        let id = json!("aa".repeat(16));
        let ok = decode_backend_response(id.clone(), json!({"ok": true, "result": {"count": 2}}))
            .unwrap();
        assert_eq!(ok["type"], "reply");
        assert_eq!(ok["result"]["count"], 2);

        let err = decode_backend_response(
            id.clone(),
            json!({
                "ok": false,
                "error": {
                    "code": "not_found",
                    "message": "missing item",
                    "retryable": false,
                    "details": {"id": "x"}
                }
            }),
        )
        .unwrap();
        assert_eq!(err["type"], "error");
        assert_eq!(err["error"]["code"], "not_found");
        assert_eq!(err["error"]["message"], "missing item");

        // Unknown error codes sanitize to "internal".
        let unknown = decode_backend_response(
            id.clone(),
            json!({"ok": false, "error": {"code": "made_up", "message": ""}}),
        )
        .unwrap();
        assert_eq!(unknown["error"]["code"], "internal");
        assert_eq!(unknown["error"]["message"], "internal");

        // Non-object result fails closed.
        assert!(decode_backend_response(id.clone(), json!({"ok": true, "result": 42})).is_err());
        // Missing "ok" fails closed.
        assert!(decode_backend_response(id, json!({"result": {}})).is_err());
    }

    #[test]
    fn decode_backend_response_sanitizes_oversized_and_over_deep_error_frames() {
        let id = json!("bb".repeat(16));

        // Oversized message + details exceeding MAX_FRAME falls back to compact error frame.
        let huge = "x".repeat(coglet_proto::wire::MAX_FRAME);
        let oversized = decode_backend_response(
            id.clone(),
            json!({
                "ok": false,
                "error": {
                    "code": "unavailable",
                    "message": huge,
                    "retryable": true,
                    "details": {"blob": "y".repeat(1024)}
                }
            }),
        )
        .unwrap();
        assert_eq!(oversized["type"], "error");
        assert_eq!(oversized["correlation_id"], id);
        assert_eq!(oversized["error"]["code"], "unavailable");
        assert_eq!(oversized["error"]["message"], "unavailable");
        assert_eq!(oversized["error"]["retryable"], true);
        assert_eq!(oversized["error"]["details"], json!({}));
        let encoded = coglet_proto::wire::encode(&oversized).unwrap();
        assert!(encoded.len() <= coglet_proto::wire::MAX_FRAME);

        // Over-deep details that pass standalone check_result but exceed MAX_DEPTH once
        // wrapped under frame["error"]["details"] also fall back cleanly.
        let mut deep = json!({"leaf": 1});
        while coglet_proto::rpc::check_result(&json!({"n": deep})).is_ok() {
            deep = json!({"n": deep});
        }
        assert!(coglet_proto::rpc::check_result(&deep).is_ok());
        let over_deep = decode_backend_response(
            id.clone(),
            json!({
                "ok": false,
                "error": {
                    "code": "invalid_argument",
                    "message": "too deep",
                    "retryable": false,
                    "details": deep
                }
            }),
        )
        .unwrap();
        assert_eq!(over_deep["type"], "error");
        assert_eq!(over_deep["error"]["code"], "invalid_argument");
        assert_eq!(over_deep["error"]["message"], "invalid_argument");
        assert_eq!(over_deep["error"]["retryable"], false);
        assert_eq!(over_deep["error"]["details"], json!({}));
        assert!(coglet_proto::wire::encode(&over_deep).is_ok());
    }
}
