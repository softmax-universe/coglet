//! Closed MCP headers, request authorization and bounded response parsing.
use super::*;

const ALLOWED_HEADERS: &[&str] = &[
    "host",
    "authorization",
    "content-type",
    "content-length",
    "accept",
    "accept-encoding",
    "accept-language",
    "user-agent",
    "connection",
    "mcp-session-id",
    "mcp-protocol-version",
];
const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26"];

pub(super) fn visible_ascii(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

pub(super) struct Headers {
    pub(super) bearer: String,
    pub(super) session_id: Option<String>,
    pub(super) protocol_version: Option<String>,
}
pub(super) fn check_headers(headers: &[(String, String)]) -> Result<Headers, GatewayError> {
    let mut seen = BTreeSet::new();
    for (name, _) in headers {
        if !ALLOWED_HEADERS.contains(&name.as_str()) {
            return Err(GatewayError::BadRequest("header not allowed"));
        }
        if !seen.insert(name.as_str()) {
            return Err(GatewayError::BadRequest("duplicate header"));
        }
    }
    let get = |n: &str| {
        headers
            .iter()
            .find(|(k, _)| k == n)
            .map(|(_, v)| v.as_str())
    };
    let bearer = bearer(get("authorization")).ok_or(GatewayError::Unauthenticated)?;
    let content_type = get("content-type").unwrap_or("").to_ascii_lowercase();
    let media = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_owned();
    if media != "application/json" {
        return Err(GatewayError::UnsupportedMedia);
    }
    if let Some(accept) = get("accept") {
        let a = accept.to_ascii_lowercase();
        if !(a.contains("application/json") || a.contains("text/event-stream") || a.contains("*/*"))
        {
            return Err(GatewayError::BadRequest("accept"));
        }
    }
    let session_id = match get("mcp-session-id") {
        Some(v) if visible_ascii(v, 128) => Some(v.to_owned()),
        Some(_) => return Err(GatewayError::BadRequest("mcp-session-id")),
        None => None,
    };
    let protocol_version = match get("mcp-protocol-version") {
        Some(v) if PROTOCOL_VERSIONS.contains(&v) => Some(v.to_owned()),
        Some(_) => return Err(GatewayError::BadRequest("mcp-protocol-version")),
        None => None,
    };
    Ok(Headers {
        bearer,
        session_id,
        protocol_version,
    })
}
/// Extract a bearer token from an `Authorization` header value.
pub(crate) fn bearer(value: Option<&str>) -> Option<String> {
    let v = value?;
    let (scheme, token) = v.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && visible_ascii(token, 256)).then(|| token.to_owned())
}

#[derive(Debug)]
pub(super) struct Call {
    pub(super) method: String,
    pub(super) id: Option<Value>,
    pub(super) tool: Option<String>,
}
pub(super) fn only_keys(map: &Map<String, Value>, allowed: &[&str]) -> bool {
    map.keys().all(|k| allowed.contains(&k.as_str()))
}
pub(super) fn authorize_body(lease: &Lease, body: &[u8], max: usize) -> Result<Call, GatewayError> {
    if body.len() > max {
        return Err(GatewayError::TooLarge);
    }
    let value: Value =
        serde_json::from_slice(body).map_err(|_| GatewayError::BadRequest("json"))?;
    // Batches are rejected: exactly one JSON-RPC object per request.
    let Value::Object(map) = value else {
        return Err(GatewayError::BadRequest("single json-rpc object required"));
    };
    if !only_keys(&map, &["jsonrpc", "id", "method", "params"])
        || map.get("jsonrpc") != Some(&json!("2.0"))
    {
        return Err(GatewayError::BadRequest("json-rpc envelope"));
    }
    let id = match map.get("id") {
        None => None,
        Some(v @ Value::Number(_)) => Some(v.clone()),
        Some(Value::String(s)) if s.len() <= 256 => Some(Value::String(s.clone())),
        Some(_) => return Err(GatewayError::BadRequest("id")),
    };
    let method = map
        .get("method")
        .and_then(Value::as_str)
        .ok_or(GatewayError::BadRequest("method"))?
        .to_owned();
    let params = match map.get("params") {
        None => None,
        Some(Value::Object(p)) => Some(p),
        Some(_) => return Err(GatewayError::BadRequest("params")),
    };
    let mut tool = None;
    match method.as_str() {
        "initialize" => {
            if id.is_none() || params.is_none() {
                return Err(GatewayError::BadRequest("initialize"));
            }
        }
        "ping" => {
            if id.is_none() {
                return Err(GatewayError::BadRequest("id required"));
            }
        }
        "notifications/initialized" | "notifications/cancelled" => {
            if id.is_some() {
                return Err(GatewayError::BadRequest("notification must not carry id"));
            }
        }
        "tools/list" => {
            if id.is_none() || params.is_some_and(|p| !only_keys(p, &["cursor", "_meta"])) {
                return Err(GatewayError::BadRequest("tools/list"));
            }
        }
        "tools/call" => {
            if id.is_none() {
                return Err(GatewayError::BadRequest("id required"));
            }
            // Discovery leases (no selected account) can never call tools.
            if lease.account.is_none() {
                return Err(GatewayError::Denied);
            }
            let p = params.ok_or(GatewayError::BadRequest("params"))?;
            if !only_keys(p, &["name", "arguments", "_meta"]) {
                return Err(GatewayError::BadRequest("tools/call params"));
            }
            if let Some(meta) = p.get("_meta") {
                // Only a progress token may ride in _meta: no smuggled account/session fields.
                let ok = meta
                    .as_object()
                    .is_some_and(|m| only_keys(m, &["progressToken"]));
                if !ok {
                    return Err(GatewayError::BadRequest("_meta"));
                }
            }
            if p.get("arguments").is_some_and(|a| !a.is_object()) {
                return Err(GatewayError::BadRequest("arguments"));
            }
            let name = p
                .get("name")
                .and_then(Value::as_str)
                .ok_or(GatewayError::BadRequest("name"))?;
            if !lease.tools.contains(name) {
                return Err(GatewayError::Denied);
            }
            if let Some(required) = lease.required_arguments.get(name) {
                let args = p
                    .get("arguments")
                    .and_then(Value::as_object)
                    .ok_or(GatewayError::Denied)?;
                if required
                    .iter()
                    .any(|(key, value)| args.get(key) != Some(value))
                {
                    return Err(GatewayError::Denied);
                }
            }
            tool = Some(name.to_owned());
        }
        _ => return Err(GatewayError::Denied),
    }
    Ok(Call { method, id, tool })
}

/// Validate and rewrite upstream JSON-RPC messages. Server-initiated requests,
/// unrelated responses and unreviewed tools in `tools/list` are removed.
pub(super) fn filter_messages(
    lease: &Lease,
    call: &Call,
    messages: Vec<Value>,
) -> Result<Vec<Value>, GatewayError> {
    let mut out = Vec::new();
    for mut message in messages {
        let Some(obj) = message.as_object_mut() else {
            return Err(GatewayError::Upstream);
        };
        if obj.contains_key("method") {
            // Notifications pass; server->client requests (sampling, elicitation, roots) never do.
            let notification = !obj.contains_key("id")
                && obj
                    .get("method")
                    .and_then(Value::as_str)
                    .is_some_and(|m| m.starts_with("notifications/"));
            if notification {
                out.push(message);
            }
            continue;
        }
        if !(obj.contains_key("result") || obj.contains_key("error"))
            || obj.get("id") != call.id.as_ref()
            || call.id.is_none()
        {
            continue;
        }
        if call.method == "tools/list"
            && let Some(tools) = obj
                .get_mut("result")
                .and_then(|r| r.get_mut("tools"))
                .and_then(Value::as_array_mut)
        {
            tools.retain(|t| {
                t.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| lease.tools.contains(n))
            });
        }
        out.push(message);
    }
    Ok(out)
}

pub(super) fn sse_messages(body: &[u8]) -> Result<Vec<Value>, GatewayError> {
    let text = std::str::from_utf8(body)
        .map_err(|_| GatewayError::Upstream)?
        .replace("\r\n", "\n");
    let mut out = Vec::new();
    for event in text.split("\n\n") {
        let data: Vec<&str> = event
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .map(|d| d.strip_prefix(' ').unwrap_or(d))
            .collect();
        if data.is_empty() {
            continue; // comment / keepalive / id-only event
        }
        out.push(serde_json::from_str(&data.join("\n")).map_err(|_| GatewayError::Upstream)?);
    }
    Ok(out)
}
