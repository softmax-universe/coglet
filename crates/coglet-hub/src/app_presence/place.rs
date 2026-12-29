//! Self-described application and game display metadata.
use coglet_proto::conversation::{DeviceAttribution, PresencePlace};
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceDescription {
    pub name: String,
    pub icon: Option<String>,
}
impl PlaceDescription {
    pub fn valid(&self) -> bool {
        PresencePlace {
            id: "app:validation".into(),
            device: None,
            attribution: DeviceAttribution::Unknown,
            name: self.name.clone(),
            icon: self.icon.clone(),
            coglets: vec![],
            in_front: false,
        }
        .valid()
            && self.icon.as_deref().is_none_or(super::web::is_small_png)
    }
}

/// Generic fallback for peers without display metadata.
pub fn domain_badge(domain: &str) -> coglet_proto::conversation::PresenceBadge {
    use coglet_proto::conversation::PresenceBadge;
    let segments: Vec<String> = domain
        .split('-')
        .map(|seg| {
            seg.chars()
                .filter(char::is_ascii_alphanumeric)
                .collect::<String>()
        })
        .filter(|seg| !seg.is_empty())
        .collect();
    if segments.is_empty() {
        return PresenceBadge {
            symbol: "U".into(),
            label: "Update".into(),
        };
    }
    let symbol: String = segments
        .iter()
        .take(2)
        .filter_map(|seg| seg.chars().next())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let joined: String = segments
        .iter()
        .map(|seg| {
            let mut chars = seg.chars();
            match chars.next() {
                Some(first) => {
                    let mut out = String::with_capacity(seg.len());
                    out.push(first.to_ascii_uppercase());
                    for c in chars {
                        out.push(c.to_ascii_lowercase());
                    }
                    out
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let label: String = joined.chars().take(64).collect();
    let label = label.trim_end().to_owned();
    PresenceBadge {
        symbol: if symbol.is_empty() {
            "U".into()
        } else {
            symbol
        },
        label: if label.is_empty() {
            "Update".into()
        } else {
            label
        },
    }
}
