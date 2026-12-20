//! ABI 1.2 request codec, distinct from a surface read envelope.
//! This carries no caller-supplied owner, grant epoch or source authority.
use crate::Value;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const PROFILE: &str = "guest-read-1.2";
pub const MAX_REQUEST_BYTES: usize = 65_536;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub id: String,
    pub surface: String,
    pub capability: String,
    pub args: BTreeMap<String, Value>,
    pub deadline: u64,
    pub correlation_id: String,
}

impl Request {
    pub fn validate(&self) -> Result<(), String> {
        for (rule, text) in [
            ("common::correlation-id", &self.id),
            ("common::surface-id", &self.surface),
            ("common::capability-name", &self.capability),
            ("common::correlation-id", &self.correlation_id),
        ] {
            crate::validate(rule, &Value::Text(text.clone()))?;
        }
        let value = Value::serialized(&self.args).map_err(|e| e.to_string())?;
        crate::validate("common::profile-map", &value)
    }

    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let value = Value::serialized(self).map_err(|e| e.to_string())?;
        let bytes = crate::encode_profile(&value)?;
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err("read request too large".into());
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err("read request too large".into());
        }
        let value = crate::decode_profile(bytes)?;
        // Serde structs also accept sequence representations. The wire is a closed map.
        if !matches!(value, Value::Map(_)) {
            return Err("read request must be a map".into());
        }
        let request: Self = value.deserialized().map_err(|e| e.to_string())?;
        request.validate()?;
        Ok(request)
    }
}
