//! Public gateway configuration, requests, responses and errors.
use super::*;

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum GatewayError {
    #[error("invalid_argument: {0}")]
    BadRequest(&'static str),
    #[error("unauthenticated")]
    Unauthenticated,
    #[error("permission_denied")]
    Denied,
    #[error("not_found")]
    NotFound,
    #[error("method_not_allowed")]
    MethodNotAllowed,
    #[error("payload_too_large")]
    TooLarge,
    #[error("unsupported_media_type")]
    UnsupportedMedia,
    #[error("resource_exhausted")]
    Exhausted,
    #[error("upstream_failed")]
    Upstream,
    #[error("unavailable")]
    Unavailable,
}
impl GatewayError {
    pub fn status(&self) -> u16 {
        match self {
            Self::BadRequest(_) => 400,
            Self::Unauthenticated => 401,
            Self::Denied => 403,
            Self::NotFound => 404,
            Self::MethodNotAllowed => 405,
            Self::TooLarge => 413,
            Self::UnsupportedMedia => 415,
            Self::Exhausted => 429,
            Self::Upstream => 502,
            Self::Unavailable => 503,
        }
    }
    pub fn code(&self) -> &'static str {
        match self {
            Self::BadRequest(_) => "invalid_argument",
            Self::Unauthenticated => "unauthenticated",
            Self::Denied => "permission_denied",
            Self::NotFound => "not_found",
            Self::MethodNotAllowed => "method_not_allowed",
            Self::TooLarge => "payload_too_large",
            Self::UnsupportedMedia => "unsupported_media_type",
            Self::Exhausted => "resource_exhausted",
            Self::Upstream => "upstream_failed",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Clone, Debug)]
pub struct GatewayConfig {
    /// The HTTPS URL nodes reach this gateway at; returned as `endpoint`.
    pub public_gateway_url: String,
    pub lease_ttl_secs: u64,
    pub max_leases_per_node: usize,
    /// Active leases plus in-progress vendor creations, across all nodes.
    pub max_total_leases: usize,
    /// Attempt budget per node per window; failed creations consume this budget too.
    pub max_lease_attempts_per_window: u32,
    pub lease_attempt_window_secs: u64,
    pub max_requests_per_lease: u32,
    pub max_in_flight_per_lease: u32,
    pub max_request_body: usize,
    pub upstream_timeout: Duration,
    pub max_audit_records: usize,
}
impl GatewayConfig {
    pub fn new(public_gateway_url: impl Into<String>) -> Self {
        Self {
            public_gateway_url: public_gateway_url.into(),
            lease_ttl_secs: MAX_LEASE_TTL_SECS,
            max_leases_per_node: 16,
            max_total_leases: 1024,
            max_lease_attempts_per_window: 32,
            lease_attempt_window_secs: 60,
            max_requests_per_lease: 512,
            max_in_flight_per_lease: 4,
            // args_json is capped at 65,536 bytes by the spec; leave envelope room.
            max_request_body: 98_304,
            upstream_timeout: Duration::from_secs(30),
            max_audit_records: 1024,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseRequest {
    pub adapter: String,
    pub server: String,
    #[serde(default)]
    pub account: Option<String>,
}

/// Wire response of the lease endpoint (README "Managed session request").
#[derive(Serialize)]
pub struct LeaseGrant {
    pub endpoint: String,
    pub headers: HashMap<String, String>,
    #[serde(rename = "expiresUnixSeconds")]
    pub expires_unix_seconds: u64,
    pub accounts: Vec<Value>,
    pub secrets: Vec<String>,
    #[serde(rename = "selectedAccount", skip_serializing_if = "Option::is_none")]
    pub selected_account: Option<String>,
    /// Non-secret lease identifier for operators (not serialized to nodes).
    #[serde(skip)]
    pub lease_id: String,
}

impl std::fmt::Debug for LeaseGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeaseGrant")
            .field("lease_id", &self.lease_id)
            .field("expires_unix_seconds", &self.expires_unix_seconds)
            .field("credentials", &"[redacted]")
            .finish()
    }
}

pub struct GatewayRequest {
    pub method: String,
    /// Lower-cased header names, one entry per received header line.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}
impl std::fmt::Debug for GatewayRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatewayRequest")
            .field("contents", &"[redacted]")
            .finish()
    }
}
pub struct GatewayResponse {
    pub status: u16,
    pub content_type: Option<&'static str>,
    pub mcp_session_id: Option<String>,
    pub body: Vec<u8>,
}

impl std::fmt::Debug for GatewayResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatewayResponse")
            .field("status", &self.status)
            .field("contents", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct AuditRecord {
    pub at: u64,
    pub kind: &'static str,
    pub lease_id: Option<String>,
    pub node: Option<String>,
    pub server: Option<String>,
    pub account: Option<String>,
    pub tool: Option<String>,
    pub outcome: String,
}
