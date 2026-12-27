//! MCP servers reached over https, or run sandboxed on Linux, as a Coglet
//! Surface 0.2 peer on a Unix host.
//!
//! Trust rules are ADR-0049 (`spec/capabilities/browser-mcp-macos.md` section 2):
//! only the supervisor's pin manifest classifies a tool, unpinned or changed
//! tools are refused, and every write needs a fresh approval from a person.
//! Server annotations such as `readOnlyHint` are never read.
#![cfg(unix)]

mod approval;
pub mod backend;
pub mod config;
mod http;
pub mod paths;
mod rpc;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod sandbox;
pub mod schema;
pub mod scrub;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod stdio;
#[cfg(test)]
mod tests;
mod wire;
mod worker;

pub use backend::McpBackend;
pub use paths::ProtectedPaths;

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

/// The adapter's surface configuration: protocol 0.2, the pinned catalog and one
/// owner. Writes stay subject to per-invocation approval despite the grant.
pub fn surface_config(
    surface: &str,
    coglet: &str,
    expires_us: u64,
) -> Result<coglet_surface_rust::Config, String> {
    let mut config = coglet_surface_rust::Config::new(surface);
    config.bound_coglets = vec![coglet.to_owned()];
    config.versions = vec!["0.2".into()];
    config.extension_catalog = Some(catalog()?);
    config.grants = vec![coglet_surface_rust::GrantSpec {
        coglet: coglet.to_owned(),
        operations: READ_OPERATIONS
            .iter()
            .chain([&WRITE_OPERATION])
            .map(|o| (*o).to_owned())
            .collect(),
        resources: Vec::new(),
        expires: expires_us,
    }];
    Ok(config)
}
