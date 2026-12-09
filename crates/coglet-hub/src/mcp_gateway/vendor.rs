//! Vendor (Composio) session client. Holds the vendor API key; nothing here ever
//! returns it. Fields follow the official docs:
//! - create: `POST {base}/api/v3.1/tool_router/session` (header `x-api-key`), body
//!   `user_id`, `toolkits.enable`, `tools.<toolkit>.enable`, `connected_accounts.<toolkit>`,
//!   `manage_connections.enable`, `workbench.enable`, `preload.tools`, `search.enable`,
//!   `execute.enable_multi_execute` (direct-tools preset); response `session_id`, `mcp.type`, `mcp.url`.
//! - delete: `DELETE {base}/api/v3.1/tool_router/session/{session_id}`.
//! - MCP: POST JSON-RPC to the returned `mcp.url` with the same `x-api-key` header.
use super::Secret;
use serde_json::{Value, json};
use std::{collections::BTreeSet, io::Read, net::IpAddr, time::Duration};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VendorError {
    #[error("vendor unavailable")]
    Unavailable,
    #[error("vendor timeout")]
    Timeout,
    #[error("vendor rejected request ({0})")]
    Rejected(u16),
    #[error("vendor response too large")]
    TooLarge,
    #[error("vendor response invalid")]
    InvalidResponse,
    #[error("vendor response echoed the vendor credential")]
    SecretEcho,
}

#[derive(Clone, Debug)]
pub struct SessionSpec {
    pub user_id: String,
    pub toolkit: String,
    pub tools: BTreeSet<String>,
    /// Pinned vendor connected account; `None` creates a discovery session.
    pub connected_account_id: Option<String>,
}
#[derive(Clone)]
pub struct VendorSession {
    pub session_id: String,
    pub mcp_url: String,
}
pub struct UpstreamRequest {
    pub body: Vec<u8>,
    pub mcp_session_id: Option<String>,
    pub protocol_version: Option<String>,
    pub timeout: Duration,
}
impl std::fmt::Debug for UpstreamRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpstreamRequest")
            .field("contents", &"[redacted]")
            .finish()
    }
}
pub struct UpstreamResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub mcp_session_id: Option<String>,
    pub body: Vec<u8>,
}

impl std::fmt::Debug for VendorSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VendorSession")
            .field("contents", &"[redacted]")
            .finish()
    }
}
impl std::fmt::Debug for UpstreamResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpstreamResponse")
            .field("status", &self.status)
            .field("contents", &"[redacted]")
            .finish()
    }
}

/// Seam for the vendor. `forward` MUST make exactly one attempt.
pub trait VendorSessions: Send + Sync {
    fn create_session(&self, spec: &SessionSpec) -> Result<VendorSession, VendorError>;
    fn delete_session(&self, session_id: &str) -> Result<(), VendorError>;
    fn forward(
        &self,
        session: &VendorSession,
        request: UpstreamRequest,
    ) -> Result<UpstreamResponse, VendorError>;
}

pub struct ComposioVendor {
    base: reqwest::Url,
    api_key: Secret,
    client: reqwest::blocking::Client,
    max_response_bytes: usize,
}
impl std::fmt::Debug for ComposioVendor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ComposioVendor")
            .field("base", &self.base.as_str())
            .field("api_key", &"[redacted]")
            .finish()
    }
}

fn client() -> Result<reqwest::blocking::Client, VendorError> {
    // Linking ring does not select the reqwest rustls-no-provider default.
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .build()
        .map_err(|_| VendorError::Unavailable)
}

impl ComposioVendor {
    /// Production constructor: the base URL (e.g. `https://backend.composio.dev`) must be HTTPS.
    pub fn new(
        base_url: &str,
        api_key: Secret,
        max_response_bytes: usize,
    ) -> Result<Self, VendorError> {
        let base = reqwest::Url::parse(base_url).map_err(|_| VendorError::InvalidResponse)?;
        if base.scheme() != "https"
            || base.host_str().is_none()
            || base.query().is_some()
            || base.fragment().is_some()
            || !base.username().is_empty()
            || base.password().is_some()
        {
            return Err(VendorError::InvalidResponse);
        }
        Ok(Self {
            base,
            api_key,
            client: client()?,
            max_response_bytes,
        })
    }
    /// Test-only seam: plaintext HTTP, accepted solely for a loopback IP literal so
    /// a misconfiguration cannot send the vendor key over a network in clear text.
    pub fn loopback_plaintext_for_tests(
        base_url: &str,
        api_key: Secret,
        max_response_bytes: usize,
    ) -> Result<Self, VendorError> {
        let base = reqwest::Url::parse(base_url).map_err(|_| VendorError::InvalidResponse)?;
        let loopback = base
            .host_str()
            .and_then(|h| h.parse::<IpAddr>().ok())
            .is_some_and(|ip| ip.is_loopback());
        if base.scheme() != "http" || !loopback {
            return Err(VendorError::InvalidResponse);
        }
        Ok(Self {
            base,
            api_key,
            client: client()?,
            max_response_bytes,
        })
    }

    fn read_bounded(
        &self,
        mut response: reqwest::blocking::Response,
    ) -> Result<Vec<u8>, VendorError> {
        let mut body = Vec::new();
        (&mut response)
            .take(self.max_response_bytes as u64 + 1)
            .read_to_end(&mut body)
            .map_err(map_err_io)?;
        if body.len() > self.max_response_bytes {
            return Err(VendorError::TooLarge);
        }
        Ok(body)
    }
    fn read_mcp_bounded(
        &self,
        mut response: reqwest::blocking::Response,
        expected_id: Option<&Value>,
    ) -> Result<Vec<u8>, VendorError> {
        let sse = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("text/event-stream")
            });
        if !sse {
            return self.read_bounded(response);
        }
        let mut body = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut event_start = 0;
        loop {
            let n = response.read(&mut chunk).map_err(map_err_io)?;
            if n == 0 {
                return Ok(body);
            }
            if body.len().saturating_add(n) > self.max_response_bytes {
                return Err(VendorError::TooLarge);
            }
            body.extend_from_slice(&chunk[..n]);
            loop {
                let rest = &body[event_start..];
                let lf = rest.windows(2).position(|w| w == b"\n\n").map(|i| (i, 2));
                let crlf = rest
                    .windows(4)
                    .position(|w| w == b"\r\n\r\n")
                    .map(|i| (i, 4));
                let boundary = match (lf, crlf) {
                    (Some(a), Some(b)) => Some(if a.0 < b.0 { a } else { b }),
                    (a, b) => a.or(b),
                };
                let Some((end, delimiter)) = boundary else {
                    break;
                };
                let text =
                    std::str::from_utf8(&rest[..end]).map_err(|_| VendorError::InvalidResponse)?;
                let data = text
                    .lines()
                    .filter_map(|l| l.strip_prefix("data:"))
                    .map(|l| l.strip_prefix(' ').unwrap_or(l))
                    .collect::<Vec<_>>()
                    .join("\n");
                let matching = if data.is_empty() {
                    false
                } else {
                    let value: Value =
                        serde_json::from_str(&data).map_err(|_| VendorError::InvalidResponse)?;
                    expected_id.is_some()
                        && value.get("id") == expected_id
                        && (value.get("result").is_some() || value.get("error").is_some())
                };
                event_start += end + delimiter;
                if matching {
                    body.truncate(event_start);
                    return Ok(body); // Never wait for long-lived SSE EOF.
                }
            }
        }
    }
    fn echoes_key(&self, bytes: &[u8]) -> bool {
        let key = self.api_key.expose().as_bytes();
        !key.is_empty() && bytes.windows(key.len()).any(|w| w == key)
    }
    fn echoes_decoded_key(&self, value: &Value) -> bool {
        match value {
            Value::String(s) => self.echoes_key(s.as_bytes()),
            Value::Array(values) => values.iter().any(|v| self.echoes_decoded_key(v)),
            Value::Object(values) => values
                .iter()
                .any(|(k, v)| self.echoes_key(k.as_bytes()) || self.echoes_decoded_key(v)),
            _ => false,
        }
    }
    fn echoes_json_or_sse_key(&self, body: &[u8]) -> bool {
        if self.echoes_key(body) {
            return true;
        }
        if let Ok(value) = serde_json::from_slice::<Value>(body) {
            return self.echoes_decoded_key(&value);
        }
        if let Ok(text) = std::str::from_utf8(body) {
            let normalized = text.replace("\r\n", "\n");
            for event in normalized.split("\n\n") {
                let data = event
                    .lines()
                    .filter_map(|l| l.strip_prefix("data:"))
                    .map(|l| l.strip_prefix(' ').unwrap_or(l))
                    .collect::<Vec<_>>()
                    .join("\n");
                if let Ok(value) = serde_json::from_str::<Value>(&data)
                    && self.echoes_decoded_key(&value)
                {
                    return true;
                }
            }
        }
        false
    }
    fn permitted_mcp_url(&self, url: &reqwest::Url, session_id: &str) -> bool {
        if !safe_token(session_id) {
            return false;
        }
        // Live v3.1 creation returns this exact same-origin, unversioned path.
        // Keep the documented older path below; neither is learned from a
        // response or generalized to an arbitrary credential destination.
        if self.base.origin()
            == reqwest::Url::parse("https://backend.composio.dev")
                .unwrap()
                .origin()
            && self
                .base
                .join(&format!("/tool_router/{session_id}/mcp"))
                .is_ok_and(|expected| *url == expected)
        {
            return true;
        }
        // Composio's documented API and MCP origins are DIFFERENT. Do not
        // learn a credential destination from the creation response, and do not
        // broaden this to a suffix/domain allowlist. Private deployments/tests
        // retain their explicitly configured API origin, with the same closed
        // session path. The hub keeps the project key; no vendor headers reach
        // the Mac. No redirects are followed by client().
        let official_api = reqwest::Url::parse("https://backend.composio.dev").unwrap();
        let mcp_base = if self.base.origin() == official_api.origin() {
            reqwest::Url::parse("https://app.composio.dev").unwrap()
        } else {
            self.base.clone()
        };
        mcp_base
            .join(&format!("/tool_router/v3/{session_id}/mcp"))
            .is_ok_and(|expected| *url == expected)
    }
}

fn map_err_io(error: std::io::Error) -> VendorError {
    if error.kind() == std::io::ErrorKind::TimedOut {
        VendorError::Timeout
    } else {
        VendorError::Unavailable
    }
}
fn map_err(error: reqwest::Error) -> VendorError {
    if error.is_timeout() {
        VendorError::Timeout
    } else {
        VendorError::Unavailable
    }
}
fn safe_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[cfg(test)]
mod endpoint_tests {
    use super::*;

    #[test]
    fn documented_split_origin_is_pinned_to_the_exact_session_path() {
        let vendor = ComposioVendor::new(
            "https://backend.composio.dev",
            Secret::new("never-exported"),
            65536,
        )
        .unwrap();
        let allows =
            |url: &str| vendor.permitted_mcp_url(&reqwest::Url::parse(url).unwrap(), "trs_example");
        assert!(allows(
            "https://app.composio.dev/tool_router/v3/trs_example/mcp"
        ));
        assert!(allows(
            "https://backend.composio.dev/tool_router/trs_example/mcp"
        ));
        for url in [
            "https://backend.composio.dev/tool_router/trs_other/mcp",
            "https://backend.composio.dev/tool_router/trs_example/mcp?key=anything",
            "https://backend.composio.dev:444/tool_router/trs_example/mcp",
            "https://backend.composio.dev.attacker.test/tool_router/trs_example/mcp",
            "https://app.composio.dev/tool_router/trs_example/mcp",
            "https://backend.composio.dev/tool_router/v3/trs_example/mcp",
            "https://app.composio.dev.attacker.test/tool_router/v3/trs_example/mcp",
            "https://attacker.test/tool_router/v3/trs_example/mcp",
            "http://app.composio.dev/tool_router/v3/trs_example/mcp",
            "https://app.composio.dev:444/tool_router/v3/trs_example/mcp",
            "https://user@app.composio.dev/tool_router/v3/trs_example/mcp",
            "https://app.composio.dev/tool_router/v3/trs_other/mcp",
            "https://app.composio.dev/tool_router/v3/trs_example/mcp/",
            "https://app.composio.dev/tool_router/v3/trs_example/mcp?key=anything",
            "https://app.composio.dev/tool_router/v3/trs_example/mcp#fragment",
            "https://app.composio.dev/api/v3.1/tool_router/session",
        ] {
            assert!(!allows(url), "unexpected credential destination: {url}");
        }
        assert!(
            !vendor.permitted_mcp_url(
                &reqwest::Url::parse("https://app.composio.dev/tool_router/v3/trs_example/mcp")
                    .unwrap(),
                "../trs_example",
            )
        );
    }

    #[test]
    fn custom_origin_cannot_receive_a_different_sessions_or_arbitrary_api_path() {
        let vendor = ComposioVendor::loopback_plaintext_for_tests(
            "http://127.0.0.1:1234",
            Secret::new("never-exported"),
            65536,
        )
        .unwrap();
        assert!(vendor.permitted_mcp_url(
            &reqwest::Url::parse("http://127.0.0.1:1234/tool_router/v3/trs_example/mcp").unwrap(),
            "trs_example",
        ));
        for path in [
            "/mcp",
            "/api/v3.1/tool_router/session",
            "/tool_router/v3/trs_other/mcp",
        ] {
            let error = vendor
                .forward(
                    &VendorSession {
                        session_id: "trs_example".into(),
                        mcp_url: format!("http://127.0.0.1:1234{path}"),
                    },
                    UpstreamRequest {
                        body: br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#.to_vec(),
                        mcp_session_id: None,
                        protocol_version: None,
                        timeout: Duration::from_millis(10),
                    },
                )
                .unwrap_err();
            // InvalidResponse, not Unavailable/Timeout: no network was attempted.
            assert_eq!(error, VendorError::InvalidResponse);
        }
    }
}

#[cfg(test)]
#[test]
fn escaped_key_is_detected_in_structured_json_keys_values_and_sse() {
    let vendor = ComposioVendor::loopback_plaintext_for_tests(
        "http://127.0.0.1:1",
        Secret::new("key-sensitive"),
        65536,
    )
    .unwrap();
    // None of these bodies contain the raw key byte sequence.
    for body in [
        r#"{"nested":[{"value":"\u006bey-sensitive"}]}"#,
        r#"{"\u006bey-sensitive":true}"#,
        "data: {\"result\":\"\\u006bey-sensitive\"}\n\n",
    ] {
        assert!(!vendor.echoes_key(body.as_bytes()));
        assert!(vendor.echoes_json_or_sse_key(body.as_bytes()));
    }
    assert!(!vendor.echoes_json_or_sse_key(br#"{"result":"public"}"#));
}

impl VendorSessions for ComposioVendor {
    fn create_session(&self, spec: &SessionSpec) -> Result<VendorSession, VendorError> {
        let mut body = json!({
            "user_id": spec.user_id,
            "toolkits": {"enable": [spec.toolkit]},
            "tools": {spec.toolkit.clone(): {"enable": spec.tools.iter().collect::<Vec<_>>()}},
            "manage_connections": {"enable": false},
            "workbench": {"enable": false},
            "preload": {"tools": "all"},
            "search": {"enable": false},
            "execute": {"enable_multi_execute": false},
        });
        if let Some(account) = &spec.connected_account_id {
            body["connected_accounts"] = json!({spec.toolkit.clone(): [account]});
        }
        let url = self
            .base
            .join("/api/v3.1/tool_router/session")
            .map_err(|_| VendorError::InvalidResponse)?;
        let response = self
            .client
            .post(url)
            .header("x-api-key", self.api_key.expose())
            .timeout(Duration::from_secs(30))
            .json(&body)
            .send()
            .map_err(map_err)?;
        let status = response.status().as_u16();
        let bytes = self.read_bounded(response)?;
        if self.echoes_json_or_sse_key(&bytes) {
            return Err(VendorError::SecretEcho);
        }
        if status != 201 && status != 200 {
            return Err(VendorError::Rejected(status));
        }
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|_| VendorError::InvalidResponse)?;
        let session_id = value["session_id"]
            .as_str()
            .ok_or(VendorError::InvalidResponse)?;
        let mcp = &value["mcp"];
        let mcp_url = mcp["url"].as_str().ok_or(VendorError::InvalidResponse)?;
        if mcp["type"] != "http" || !safe_token(session_id) {
            return Err(VendorError::InvalidResponse);
        }
        let parsed = reqwest::Url::parse(mcp_url).map_err(|_| VendorError::InvalidResponse)?;
        // The API key is attached later. Only a fixed approved MCP origin and
        // the exact returned session's MCP path may receive it.
        if !self.permitted_mcp_url(&parsed, session_id) {
            return Err(VendorError::InvalidResponse);
        }
        Ok(VendorSession {
            session_id: session_id.to_owned(),
            mcp_url: mcp_url.to_owned(),
        })
    }

    fn delete_session(&self, session_id: &str) -> Result<(), VendorError> {
        if !safe_token(session_id) {
            return Err(VendorError::InvalidResponse);
        }
        let url = self
            .base
            .join(&format!("/api/v3.1/tool_router/session/{session_id}"))
            .map_err(|_| VendorError::InvalidResponse)?;
        let response = self
            .client
            .delete(url)
            .header("x-api-key", self.api_key.expose())
            .timeout(Duration::from_secs(15))
            .send()
            .map_err(map_err)?;
        let status = response.status().as_u16();
        // Retain ambiguous failures (including 404) until vendor semantics are
        // qualified or an operator reconciles them; do not infer deletion.
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(VendorError::Rejected(status))
        }
    }

    fn forward(
        &self,
        session: &VendorSession,
        request: UpstreamRequest,
    ) -> Result<UpstreamResponse, VendorError> {
        let url =
            reqwest::Url::parse(&session.mcp_url).map_err(|_| VendorError::InvalidResponse)?;
        if !self.permitted_mcp_url(&url, &session.session_id) {
            return Err(VendorError::InvalidResponse);
        }
        let mut builder = self
            .client
            .post(url)
            .header("x-api-key", self.api_key.expose())
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .timeout(request.timeout);
        if let Some(id) = &request.mcp_session_id {
            builder = builder.header("mcp-session-id", id);
        }
        if let Some(v) = &request.protocol_version {
            builder = builder.header("mcp-protocol-version", v);
        }
        // Single attempt. Never retried here or by the client (retry::never).
        let value: Value =
            serde_json::from_slice(&request.body).map_err(|_| VendorError::InvalidResponse)?;
        let expected_id = value.get("id");
        let response = builder.body(request.body).send().map_err(map_err)?;
        let status = response.status().as_u16();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let content_type = header("content-type");
        let mcp_session_id = header("mcp-session-id");
        let body = self.read_mcp_bounded(response, expected_id)?;
        if self.echoes_json_or_sse_key(&body)
            || mcp_session_id
                .as_deref()
                .is_some_and(|id| self.echoes_key(id.as_bytes()))
        {
            return Err(VendorError::SecretEcho);
        }
        Ok(UpstreamResponse {
            status,
            content_type,
            mcp_session_id,
            body,
        })
    }
}
