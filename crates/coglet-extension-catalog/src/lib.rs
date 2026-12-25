//! Host-only leaf shared by the runtime and native surface adapters: the pinned
//! built-in binding table, the trusted extension catalog parser and the local
//! contract profile. One copy of this security-critical validation. Guests must
//! not depend on it (`scripts/check_structure.py`).
pub mod catalog;
mod cbor;
mod contract_profile;
mod trusted_catalog;

pub use cbor::{cbor, cbor_digest, cbor_size, digest, profile_value};
pub use contract_profile::ContractProfile;
pub use trusted_catalog::TrustedExtensionCatalog;

pub type Result<T> = std::result::Result<T, String>;
