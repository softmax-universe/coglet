//! Browser installation, finite drivers and sole-Store WorkRouter custody.
//!
//! Browser implementation at the crate boundary. WorkRouter shares its internal
//! transaction helpers with this module; legacy public embedding paths remain
//! aliases, not parallel implementations.
use crate::work_router::*;
pub(crate) mod binding;
pub mod correction;
pub(crate) mod delivery;
pub mod episode;
#[cfg(all(unix, feature = "private-ownership-foundation"))]
pub mod installed_owner;
#[cfg(all(unix, feature = "private-ownership-foundation"))]
pub mod installed_router;
pub(crate) mod local;
#[allow(dead_code)]
pub(crate) mod poll;
#[cfg(all(unix, feature = "browser-installed-host"))]
pub mod process;
mod receipt;
mod receiver;
mod validation;
/// Maximum finite browser owner lifetime, shared by local and remote drivers.
pub(crate) const LEASE_US: u64 = 30_000_000;
pub(crate) mod recovery;
#[allow(dead_code)]
pub(crate) mod remote;
#[cfg(all(unix, feature = "browser-provider-native"))]
pub mod supervisor;
