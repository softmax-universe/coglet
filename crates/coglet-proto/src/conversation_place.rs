//! Ephemeral display facts, never routing authority (ADR-0080).
use super::{PresenceBadge, PresenceSite};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceAttribution {
    Reported,
    Inferred,
    Unknown,
}

/// The same record describes an application, game or web page. Web identifiers
/// and all their derived display data must remain memory-only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresencePlace {
    pub id: String,
    pub device: Option<String>,
    pub attribution: DeviceAttribution,
    pub name: String,
    /// Inline base64 PNG, never a fetchable URL.
    pub icon: Option<String>,
    pub coglets: Vec<String>,
    pub in_front: bool,
}
impl PresencePlace {
    pub fn valid(&self) -> bool {
        !self.id.is_empty()
            && self.id.len() <= 512
            && !self.id.chars().any(char::is_control)
            && self
                .device
                .as_ref()
                .is_none_or(|d| d.parse::<iroh::EndpointId>().is_ok())
            && (self.attribution == DeviceAttribution::Unknown || self.device.is_some())
            && PresenceBadge {
                symbol: "P".into(),
                label: self.name.clone(),
            }
            .valid()
            && self.coglets.len() <= 16
            && self.coglets.iter().all(|id| {
                id.strip_prefix("coglet:")
                    .is_some_and(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            })
            && PresenceSite {
                origin: "https://example.com".into(),
                name: None,
                icon: self.icon.clone(),
            }
            .valid()
    }
}
