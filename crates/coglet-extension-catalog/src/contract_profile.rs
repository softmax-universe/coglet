//! Trusted local validation profile, independent of manifest format and wire negotiation.
use crate::{Result, profile_value};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum ContractProfile {
    #[default]
    #[serde(rename = "surface-0.1")]
    Surface01,
    #[serde(rename = "surface-0.2")]
    Surface02,
}

impl FromStr for ContractProfile {
    type Err = String;
    fn from_str(value: &str) -> Result<Self> {
        match value {
            "surface-0.1" => Ok(Self::Surface01),
            "surface-0.2" => Ok(Self::Surface02),
            _ => Err("unsupported local contract_profile".into()),
        }
    }
}

impl ContractProfile {
    /// Select only transitive name-bearing contracts; unchanged leaves and
    /// operation-specific bindings retain their frozen grammar. This is local
    /// validation selection, not connection negotiation or registration.
    pub fn rule(self, frozen: &str) -> &str {
        if self == Self::Surface01 {
            return frozen;
        }
        match frozen {
            "capability-name" | "common::capability-name" => "surface02::s02-capability-name",
            "event" | "common::event" => "surface02::s02-event",
            "action" | "common::action" => "surface02::s02-action",
            "call" | "abi::call" => "surface02::s02-call",
            "inbox-message" | "abi::inbox-message" => "surface02::s02-inbox-message",
            "llm-request" | "abi::llm-request" => "surface02::s02-llm-request",
            "manifest" | "abi::manifest" => "surface02::s02-manifest",
            "step-record" | "abi::step-record" => "surface02::s02-step-record",
            "trace" | "abi::trace" => "surface02::s02-trace",
            "database::db-enqueue" => "surface02::s02-db-enqueue",
            "database::db-request" => "surface02::s02-db-request",
            "database::db-host-call" => "surface02::s02-db-host-call",
            "database::db-manifest" => "surface02::s02-db-manifest",
            "database::db-step-record" => "surface02::s02-db-step-record",
            "database::db-trace" => "surface02::s02-db-trace",
            "surface-message" | "surface::surface-message" => "surface02::s02-surface-message",
            "capabilities" | "surface::capabilities" => "surface02::s02-capabilities",
            "cap-entry" | "surface::cap-entry" => "surface02::s02-cap-entry",
            "schema-refs" | "surface::schema-refs" => "surface02::s02-schema-refs",
            "grant" | "surface::grant" => "surface02::s02-grant",
            "grants" | "surface::grants" => "surface02::s02-grants",
            "read" | "surface::read" => "surface02::s02-read",
            "act" | "surface::act" => "surface02::s02-act",
            _ => frozen,
        }
    }
    /// Validate against the current generated schemas. There is no historical
    /// projection here; retained-artifact replay stays in `coglet-runtime`.
    pub fn validate_current(self, rule: &str, value: &Value) -> Result<()> {
        coglet_types::validate(self.rule(rule), &profile_value(value, 0)?)
    }

    /// Local shape validation is not binding registration or wire authority.
    pub fn validate_name(self, name: &str) -> Result<()> {
        coglet_types::validate(
            match self {
                Self::Surface01 => "common::capability-name",
                Self::Surface02 => "surface02::s02-capability-name",
            },
            &coglet_types::Value::Text(name.to_owned()),
        )
    }
}
