//! Host-owned Face and application-domain presence orchestration.
mod backend;
mod bridge;
pub mod clock;
mod dispatcher;
pub mod runtime;
pub mod secrets;
pub mod socket;
pub use backend::{AppPresenceBackend, Focus, MatchRule};
pub use dispatcher::PresenceOutboxDispatcher;

use serde::Deserialize;

/// Trusted host configuration; absent configuration leaves conversation disabled.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub paired_device: String,
    pub face_coglet: String,
    #[serde(default = "default_scope")]
    pub openai_scope: String,
    #[serde(default = "default_model")]
    pub model: String,
}
fn default_scope() -> String {
    "openai.inference".into()
}
fn default_model() -> String {
    "gpt-5.4".into()
}
impl Settings {
    pub fn validate(&self) -> crate::Result<()> {
        self.paired_device
            .parse::<iroh::EndpointId>()
            .map_err(|_| crate::Error::Invalid)?;
        let id = self
            .face_coglet
            .strip_prefix("coglet:")
            .ok_or(crate::Error::Invalid)?;
        if id.len() != 64
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
            || !matches!(
                self.openai_scope.as_str(),
                "openai.inference" | "user/openai-bb-phone"
            )
            || self.model.is_empty()
            || self.model.len() > 128
        {
            return Err(crate::Error::Invalid);
        }
        Ok(())
    }
}
