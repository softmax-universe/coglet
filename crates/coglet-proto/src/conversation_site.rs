//! Ephemeral site display facts (ADR-0079).
use super::MAX_SITE_ICON;
use serde::{Deserialize, Serialize};

/// A site as the device shows it. The browser vouches for `origin`; `name` and `icon` are
/// the site's own claims.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresenceSite {
    /// `https://host[:port]`, or `http://` on this machine.
    pub origin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A PNG in base64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}
impl PresenceSite {
    pub fn valid(&self) -> bool {
        let Some((scheme, host)) = self.origin.split_once("://") else {
            return false;
        };
        let local =
            scheme == "http" && matches!(host.split(':').next(), Some("localhost" | "127.0.0.1"));
        (scheme == "https" || local)
            && (1..=253).contains(&host.len())
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
            && self.name.as_ref().is_none_or(|name| {
                (1..=64).contains(&name.chars().count()) && !name.chars().any(char::is_control)
            })
            && self.icon.as_ref().is_none_or(|icon| {
                (1..=MAX_SITE_ICON).contains(&icon.len())
                    && icon
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
            })
    }
}
