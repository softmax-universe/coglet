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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::Message;
    #[test]
    fn site_presence_is_bounded_and_omits_what_is_not_there() {
        let site = |origin: &str, name: Option<&str>, icon: Option<String>| Message::SitePresence {
            revision: 3,
            site: Some(PresenceSite {
                origin: origin.into(),
                name: name.map(Into::into),
                icon,
            }),
        };
        assert!(site("https://example.com", Some("Example"), Some("aGk=".into())).valid());
        assert!(site("http://127.0.0.1:8080", None, None).valid());
        for bad in [
            "http://example.com",
            "https://example.com/path",
            "https://a@b",
            "null",
        ] {
            assert!(!site(bad, None, None).valid(), "{bad}");
        }
        assert!(!site("https://a.test", Some("a\nb"), None).valid());
        assert!(!site("https://a.test", None, Some("A".repeat(MAX_SITE_ICON + 1))).valid());
        let none = Message::SitePresence {
            revision: 4,
            site: None,
        };
        assert_eq!(
            serde_json::to_string(&none).unwrap(),
            r#"{"type":"site_presence","revision":4}"#
        );
    }

}
