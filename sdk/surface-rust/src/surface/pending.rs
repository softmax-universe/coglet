//! An admitted action that has no terminal outcome yet.
use serde_json::Value as Json;

pub(super) struct Pending {
    pub(super) wire_id: String,
    pub(super) coglet: String,
    pub(super) op: String,
    pub(super) args: Json,
    pub(super) corr: String,
    pub(super) deadline: u64,
    /// Output of a successful completion; `{}` unless the backend returned one.
    pub(super) result: Json,
}
