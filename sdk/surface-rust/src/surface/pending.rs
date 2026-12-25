//! An admitted action that has no terminal outcome yet.
use super::Surface;
use crate::error::ApiError;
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

impl Surface {
    /// Commit a backend result; one that violates the output schema fails the action.
    pub(super) fn succeed(
        &mut self,
        now: u64,
        id: &str,
        value: Json,
        out: &mut Vec<Json>,
    ) -> Result<(), String> {
        let Some(op) = self.pending.get(id).map(|p| p.op.clone()) else {
            return Ok(());
        };
        if self.link().validate_output(&op, &value).is_err() {
            let e = ApiError::internal("backend result violates schema");
            return self.finish(now, id, "failed", Some(e), out);
        }
        if let Some(p) = self.pending.get_mut(id) {
            p.result = value;
        }
        self.finish(now, id, "succeeded", None, out)
    }
}
