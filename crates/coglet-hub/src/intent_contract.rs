//! Closed, release-pinned intent payload validation for ADR-0046 peering.
//! Validation grants no execution, memory-write or provider disclosure authority.
use crate::{Error, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

fn rules() -> Result<&'static str> {
    static RULES: OnceLock<std::result::Result<String, ()>> = OnceLock::new();
    RULES
        .get_or_init(|| {
            let raw = include_bytes!("../../../spec/catalogs/intent.catalog.v1.json");
            let pin = include_str!("../../../spec/catalogs/intent.catalog.v1.sha256").trim();
            if hex::encode(Sha256::digest(raw)) != pin {
                return Err(());
            }
            let catalog: Value = serde_json::from_slice(raw).map_err(|_| ())?;
            serde_json::to_string(catalog.get("rules").ok_or(())?).map_err(|_| ())
        })
        .as_ref()
        .map(String::as_str)
        .map_err(|_| Error::Unavailable)
}

pub(crate) fn validate_payload(operation: &str, payload: &Value) -> Result<()> {
    let rule = match operation {
        "intent.request" | "intent.assign" => "intent-request",
        "intent.complete" | "intent.report" => "intent-report",
        "intent.cancel" => "intent-cancel",
        _ => return Err(Error::Denied),
    };
    let raw = coglet_proto::wire::encode(payload).map_err(|_| Error::Invalid)?;
    let value = coglet_types_current::decode_profile(&raw).map_err(|_| Error::Invalid)?;
    coglet_types_current::validate_with_schema(rules()?, rule, &value).map_err(|_| Error::Invalid)
}
