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
