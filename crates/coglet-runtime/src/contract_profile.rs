//! Runtime-only validation on the shared `ContractProfile`: these routes know
//! the historical hash-upgrade scope and guest reads.
use crate::{ContractProfile, Result, validate};
use serde_json::Value;

pub trait ContractProfileExt: Sized {
    fn validate(self, rule: &str, value: &Value) -> Result<()>;
    fn from_setup(setup: &Value) -> Result<Self>;
    /// Select the manifest format first; the profile only selects name rules.
    /// This is structural validation, not capability admission or DB authority.
    fn validate_manifest(self, manifest: &Value) -> Result<()>;
}

impl ContractProfileExt for ContractProfile {
    fn validate(self, rule: &str, value: &Value) -> Result<()> {
        validate(self.rule(rule), value)
    }

    fn from_setup(setup: &Value) -> Result<Self> {
        match setup.get("contract_profile") {
            None => Ok(Self::Surface01),
            Some(value) => serde_json::from_value(value.clone()).map_err(|e| e.to_string()),
        }
    }

    fn validate_manifest(self, manifest: &Value) -> Result<()> {
        if crate::guest_read::selected(manifest) {
            return crate::guest_read::manifest(self, manifest);
        }
        let rule = match (self, manifest["version"].as_str()) {
            (Self::Surface01, Some("1.0")) => "abi::manifest",
            (Self::Surface01, Some("1.1")) => "database::db-manifest",
            (Self::Surface02, Some("1.0")) => "surface02::s02-manifest",
            (Self::Surface02, Some("1.1")) => "surface02::s02-db-manifest",
            // Private historical scope only; the projection maps the version.
            (Self::Surface02, Some("0.1")) if crate::hash_upgrade::historical() => {
                "surface02::s02-manifest"
            }
            (Self::Surface02, Some("0.2")) if crate::hash_upgrade::historical() => {
                "surface02::s02-db-manifest"
            }
            _ => return Err("unsupported manifest format".into()),
        };
        validate(rule, manifest)
    }
}
