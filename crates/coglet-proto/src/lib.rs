//! Router protocol over the frozen `coglet/hub/0` framing ALPN.
//! Session selects current message versions; the ALPN is not a message version.
pub mod authority;
mod browser_poll_wire;
pub mod conversation;
pub mod git_metadata;
mod historical_artifact;
pub mod manage_admit;
pub mod manage_canary;
pub mod manage_charon;
pub mod manage_code;
pub mod manage_names;
pub mod manage_patch;
pub mod mcp_skill_patch;
pub mod peering;
pub mod private_ownership;
pub mod provision;
pub mod quarantine;
pub mod realtime;
pub mod rpc;
/// Exact identities of retained records, never current admission or aliases.
pub use coglet_types::retired_method;
pub mod scheduler;
pub mod signing;
pub mod speech_act;
pub use coglet_common::sqlite;
pub mod transfer;
pub mod transport;
pub mod validator;
pub mod wire;

pub mod conversation_image;
