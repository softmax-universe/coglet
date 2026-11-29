//! Router protocol over the frozen `coglet/hub/0` framing ALPN.
//! Session selects current message versions; the ALPN is not a message version.
pub mod authority;
pub mod git_metadata;
mod historical_artifact;
pub mod manage_code;
pub mod manage_names;
pub mod manage_patch;
pub mod quarantine;
pub mod scheduler;
pub mod signing;
pub mod transfer;
pub mod transport;
pub mod validator;
pub mod wire;
