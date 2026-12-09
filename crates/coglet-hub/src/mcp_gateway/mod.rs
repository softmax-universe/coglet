//! Hub-owned managed MCP lease gateway (SoftmaxMCPHost lease service).
//!
//! Implements the hub side of `apps/softmax-mac/MCPHost/README.md` "Lease service
//! integration contract" and `spec/capabilities/browser-mcp-macos.md` §2.
//!
//! Why a gateway: Composio's exported `session.mcp.headers` carry the project API
//! key (`x-api-key`), not a minted short-lived credential
//! (<https://docs.composio.dev/docs/sessions-via-mcp#what-the-mcp-headers-carry>).
//! Putting an expiry next to that key in a lease response would not bound it. So the
//! vendor key never leaves this process. The node receives a random, short-lived,
//! revocable bearer token that is only meaningful to this gateway; the gateway
//! forwards a bounded set of MCP JSON-RPC requests to a Composio session that it
//! created hub-side, pinned to one toolkit, the reviewed tools and one connected
//! account (fields exactly as documented for `POST /api/v3.1/tool_router/session`).
//!
//! Trust model / bounds enforced here (see `tests/mcp_gateway.rs`):
//! - tokens are 256-bit random, stored only as SHA-256, bound to node/server/account
//!   and the reviewed tool set; expire (<= 900 s) and are revocable;
//! - only `POST`, an allow-listed header set, one `Content-Length` JSON object body,
//!   an allow-listed JSON-RPC method set, `tools/call` only for reviewed tools on a
//!   lease that selected an account (discovery leases cannot call);
//! - exactly one upstream attempt per request: no retries, no redirects;
//! - upstream bodies are bounded, the vendor key is never forwarded to or accepted
//!   from the node, and responses that echo it are dropped.
//!
//! Not provided here: TLS termination for the node-facing listener, durable node
//! lease storage, node enrollment/provisioning, wiring into the `coglet-hub` binary, and
//! the unverified-against-live-vendor items listed in the PR notes.

mod cleanup;
mod http;
pub use cleanup::SessionJournal;
mod service;
mod vendor;

pub use http::{GatewayServer, ServerConfig, ServerHandle};
pub use service::{
    AuditRecord, Gateway, GatewayConfig, GatewayError, GatewayRequest, GatewayResponse, LeaseGrant,
    LeaseRequest,
};
pub use vendor::{
    ComposioVendor, SessionSpec, UpstreamRequest, UpstreamResponse, VendorError, VendorSession,
    VendorSessions,
};

use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    io::Read,
    sync::Arc,
};

/// Maximum lifetime of any lease (contract: "at most 900 seconds").
pub const MAX_LEASE_TTL_SECS: u64 = 900;
/// Adapter identity the lease endpoint serves.
pub const ADAPTER_NAME: &str = "SoftmaxMCPHost";
/// Path of the node-authenticated lease issuing endpoint (`leaseEndpoint`).
pub const LEASE_PATH: &str = "/v1/mcp/lease";
/// Path where a node revokes its own lease using that lease's token.
pub const REVOKE_PATH: &str = "/v1/mcp/lease/revoke";
/// Path of the token-authenticated MCP gateway (the returned `endpoint`).
pub const GATEWAY_PATH: &str = "/mcp/v1/gateway";

/// A secret string whose `Debug`/`Display` never reveal the value.
#[derive(Clone)]
pub struct Secret(Arc<str>);
impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Arc::from(value.into()))
    }
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

/// Unix-seconds clock; injectable so expiry is testable without sleeping.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;
pub fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    })
}

/// A hub-owned account binding. `connected_account_id` is the vendor's connected
/// account nano-id; it is never sent to the node.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountBinding {
    /// Non-secret id the node names in `mcp.call` (`McpAccount`).
    pub id: String,
    /// Non-secret display label.
    pub label: String,
    /// Vendor connected-account id pinned into the session (`connected_accounts`).
    pub connected_account_id: String,
}

/// Hub-owned policy for one managed server (`McpServer`). Only the hub operator
/// edits this; guests and nodes cannot.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerPolicy {
    /// Composio toolkit slug, e.g. `gmail`.
    pub toolkit: String,
    /// Vendor `user_id` whose connected accounts back this server.
    pub vendor_user_id: String,
    /// Reviewed tool slugs the session and gateway may expose, e.g. `GMAIL_FETCH_EMAILS`.
    pub reviewed_tools: BTreeSet<String>,
    /// Operator-pinned top-level arguments, e.g. a dedicated test calendar.
    /// Missing values refuse; they are never silently defaulted or overwritten.
    #[serde(default)]
    pub required_arguments: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    pub accounts: Vec<AccountBinding>,
    /// Nodes allowed to lease this server.
    pub nodes: BTreeSet<String>,
}

/// A registered node. Only the SHA-256 of its credential is held.
#[derive(Clone, Debug)]
pub struct NodePolicy {
    pub credential_sha256: [u8; 32],
}
impl NodePolicy {
    pub fn from_credential(credential: &str) -> Self {
        Self {
            credential_sha256: Sha256::digest(credential.as_bytes()).into(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GatewayPolicy {
    pub nodes: BTreeMap<String, NodePolicy>,
    pub servers: BTreeMap<String, ServerPolicy>,
}

pub(crate) fn sha256_hex(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// 256-bit (or `n`-byte) OS randomness. A failure is fatal for issuing a lease.
pub(crate) fn random_hex(n: usize) -> Result<String, GatewayError> {
    let mut buf = vec![0u8; n];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .map_err(|_| GatewayError::Unavailable)?;
    Ok(hex::encode(buf))
}
