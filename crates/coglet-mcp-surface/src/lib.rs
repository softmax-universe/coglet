//! MCP servers as a Coglet Surface 0.2 peer, on any Unix host.
//!
//! Trust rules are ADR-0049 (`spec/capabilities/browser-mcp-macos.md` section 2):
//! only the supervisor's pin manifest classifies a tool, unpinned or changed
//! tools are refused, and every write needs a fresh approval from a person.
//! Server annotations such as `readOnlyHint` are never read.
#![cfg(unix)]

pub mod approval;
pub mod backend;
pub mod config;
mod http;
mod rpc;
pub mod schema;
pub mod scrub;
mod stdio;
#[cfg(test)]
mod tests;

pub use approval::{Approver, Denied, Request, Tty};
pub use backend::McpBackend;

/// The reviewed ADR-0022 artifact and its pin.
pub const CATALOG: &[u8] = include_bytes!("../../../spec/catalogs/mcp.catalog.v1.json");
pub const CATALOG_PIN: &str = include_str!("../../../spec/catalogs/mcp.catalog.v1.sha256");

pub const READ_OPERATIONS: [&str; 4] = [
    "mcp.accounts",
    "mcp.call",
    "mcp.catalog",
    "mcp.catalog_changed",
];
pub const WRITE_OPERATION: &str = "mcp.write_call";

/// The pinned catalog, loaded through the supervisor pin path.
pub fn catalog() -> Result<coglet_surface_rust::TrustedExtensionCatalog, String> {
    coglet_surface_rust::TrustedExtensionCatalog::from_pinned_bytes_with_profile(
        CATALOG,
        CATALOG_PIN.trim(),
        coglet_surface_rust::ContractProfile::Surface02,
    )
}
