//! Reconnect fencing for a caller-owned, durably checkpointed control plane.
//! This is not authorization. Authenticate the controller and bind one fence per
//! controlled resource. Hold the existing writer lock through admission, effect
//! staging and checkpoint commit; never run external effects inside `apply`.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const GENERATION_HEADER: &str = "X-Coworld-Generation";
pub const OPERATION_HEADER: &str = "Operation-ID";
const MAX_OPERATIONS: usize = 128;
const MAX_BYTES: usize = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Invalid,
    Conflict,
    Exhausted,
}
impl Refusal {
    /// HTTP adapters map stale generations and conflicting ID reuse to 409.
    pub fn http_status(self) -> u16 {
        match self {
            Self::Invalid => 400,
            Self::Conflict => 409,
            Self::Exhausted => 429,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Receipt {
    request: Value,
    response: Value,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ControlFence {
    generation: u64,
    // No eviction: otherwise a reconnect can replay an already entered operation.
    // IDs span generations, so a retry with a new generation returns its receipt.
    operations: BTreeMap<String, Receipt>,
}
impl ControlFence {
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn apply(
        &mut self,
        generation_header: &str,
        operation_id: &str,
        request: &Value,
        stage: impl FnOnce() -> Result<Value, Refusal>,
    ) -> Result<Value, Refusal> {
        let generation = generation_header
            .parse::<u64>()
            .map_err(|_| Refusal::Invalid)?;
        if generation == 0
            || generation.to_string() != generation_header
            || operation_id.is_empty()
            || operation_id.len() > 128
            || operation_id.chars().any(char::is_control)
            || serde_json::to_vec(request)
                .map_err(|_| Refusal::Invalid)?
                .len()
                > MAX_BYTES
        {
            return Err(Refusal::Invalid);
        }
        // Check before deduplication: an old controller never gets a success ACK.
        if generation < self.generation {
            return Err(Refusal::Conflict);
        }
        if let Some(receipt) = self.operations.get(operation_id) {
            if receipt.request != *request {
                return Err(Refusal::Conflict);
            }
            self.generation = generation;
            return Ok(receipt.response.clone());
        }
        if self.operations.len() >= MAX_OPERATIONS {
            return Err(Refusal::Exhausted);
        }
        let response = stage()?;
        if serde_json::to_vec(&response)
            .map_err(|_| Refusal::Invalid)?
            .len()
            > MAX_BYTES
        {
            return Err(Refusal::Exhausted);
        }
        self.operations.insert(
            operation_id.into(),
            Receipt {
                request: request.clone(),
                response: response.clone(),
            },
        );
        self.generation = generation;
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn stale_generation_is_409_and_operation_retry_survives_reconnect() {
        let mut fence = ControlFence::default();
        let request = json!({"action":"move"});
        assert_eq!(
            fence.apply("2", "op", &request, || Ok(json!({"id":7}))),
            Ok(json!({"id":7}))
        );
        let raw = serde_json::to_vec(&fence).unwrap();
        let mut fence: ControlFence = serde_json::from_slice(&raw).unwrap();
        let stale = fence
            .apply("1", "new", &request, || panic!("stale effect"))
            .unwrap_err();
        assert_eq!(stale.http_status(), 409);
        assert_eq!(
            fence.apply("3", "op", &request, || panic!("duplicate effect")),
            Ok(json!({"id":7}))
        );
        assert_eq!(fence.generation(), 3);
        assert_eq!(
            fence.apply("3", "op", &json!({"action":"other"}), || panic!()),
            Err(Refusal::Conflict)
        );
        assert_eq!(
            fence.apply("4", "failed", &request, || Err(Refusal::Invalid)),
            Err(Refusal::Invalid)
        );
        assert_eq!(fence.generation(), 3);
    }
}
