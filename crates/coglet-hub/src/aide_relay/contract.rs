//! Frozen contract data from softmax-universe/softmax
//! 5e1caf0d684aed59320fa25aa75010c8cbc173b0, published static/aide/1.0.0/asyncapi.json.
//! Minified JSON only (no imported implementation). External resolution disabled.
use super::{Error, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const SCHEMA: &str = include_str!("asyncapi.json");
pub const SHA256: &str = "c567e82b050a10bd38493361b0d4be8606e130ea1adabfaae0fd359bbe446e2e";
pub const MAX_BYTES: usize = 1048576;
pub struct Contract {
    validators: BTreeMap<String, jsonschema::Validator>,
}
impl Contract {
    pub fn pinned() -> Result<Self> {
        Self::from_pinned(SCHEMA.as_bytes())
    }
    pub fn from_pinned(bytes: &[u8]) -> Result<Self> {
        if hex::encode(Sha256::digest(bytes)) != SHA256 {
            return Err(Error::Invalid);
        }
        let doc: Value = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
        let mut validators = BTreeMap::new();
        let names = [
            "backend_binding",
            "backend_frontend_closed",
            "backend_chat_send",
            "backend_surface_event",
            "backend_chat_cancel",
            "backend_task_cancel",
            "backend_input_respond",
            "backend_clarification_response",
            "backend_state_get",
            "backend_state_list",
            "backend_chat_message",
            "backend_clarification_request",
            "backend_surface_act",
            "backend_state_changed",
        ];
        for name in names {
            let schema = json!({"$ref":format!("#/components/messages/{name}/payload"),
                "components":doc["components"]});
            let validator = jsonschema::options()
                .should_validate_formats(true)
                .build(&schema)
                .map_err(|_| Error::Invalid)?;
            validators.insert(name.to_owned(), validator);
        }
        for method in [
            "chat_send",
            "surface_event",
            "chat_cancel",
            "task_cancel",
            "input_respond",
            "clarification_response",
            "state_get",
            "state_list",
        ] {
            let schema = json!({"type":"object", "properties":{"frontend_id":{"type":"string","format":"uuid"},"message":{"$ref":format!("#/components/schemas/{method}Reply")}},"required":["frontend_id","message"],"additionalProperties":false,"components":doc["components"]});
            validators.insert(
                format!("reply_{method}"),
                jsonschema::options()
                    .should_validate_formats(true)
                    .build(&schema)
                    .map_err(|_| Error::Invalid)?,
            );
        }
        Ok(Self { validators })
    }
    pub fn validate(&self, name: &str, frame: &Value) -> Result<()> {
        if serde_json::to_vec(frame).map_err(|_| Error::Invalid)?.len() > MAX_BYTES {
            return Err(Error::Invalid);
        }
        if !self
            .validators
            .get(name)
            .ok_or(Error::Invalid)?
            .is_valid(frame)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
