//! Browser installation, finite drivers and sole-Store WorkRouter custody.
//!
//! This tree is declared beneath WorkRouter to retain its existing private
//! transaction boundary, and re-exported as `crate::browser`. Legacy public
//! embedding paths remain aliases, not parallel implementations.
use super::*;
pub(in crate::work_router) mod binding;
pub mod correction;
pub(in crate::work_router) mod delivery;
pub mod episode;
#[cfg(all(unix, feature = "private-ownership-foundation"))]
pub mod installed_owner;
#[cfg(all(unix, feature = "private-ownership-foundation"))]
pub mod installed_router;
pub(in crate::work_router) mod local;
#[allow(dead_code)]
pub(crate) mod poll;
#[cfg(all(unix, feature = "browser-installed-host"))]
pub mod process;
mod receipt;
mod receiver;
mod validation;
/// Maximum finite browser owner lifetime, shared by local and remote drivers.
pub(crate) const LEASE_US: u64 = 30_000_000;
pub(in crate::work_router) mod recovery;
#[allow(dead_code)]
pub(crate) mod remote;
#[cfg(all(unix, feature = "browser-provider-native"))]
pub mod supervisor;
