//! Closed request-envelope validation shared by browser Store transports.
use crate::{Error, Result};
use serde_json::Value;

pub(in crate::work_router) fn exact(value: &Value, keys: &[&str]) -> Result<()> {
    value
        .as_object()
        .filter(|map| map.len() == keys.len() && keys.iter().all(|key| map.contains_key(*key)))
        .map(|_| ())
        .ok_or(Error::Invalid)
}
