//! Host-owned Face and application-domain presence orchestration.
mod accounts;
<<<<<<< 05e5f8ba2bbb4935b9f167d0ca126aa06c24f987
pub mod apps;
=======
mod arbitration;
>>>>>>> b42b1e0da447e95f1f545de68c0f9de06a121fcf
mod backend;
mod media;
mod place;
pub use place::{PlaceDescription, domain_badge};
mod bridge;
pub use bridge::Bridge;
mod resources;
pub use resources::AdapterResource;
mod chrome;
mod cleaner;
pub mod clock;
pub mod cogent;
mod dispatcher;
mod media_call;
pub mod runtime;
mod secret_talk;
pub mod secrets;
pub mod socket;
mod turn_log;
mod unread;
pub mod web;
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
    #[serde(default = "default_cleaner_model")]
    pub cleaner_model: String,
    #[serde(default = "default_tts_endpoint")]
    pub tts_endpoint: String,
    #[serde(default = "default_llm_endpoint")]
    pub llm_endpoint: String,
    /// The person's language, such as `en-US`. Babybear replies in it unless asked otherwise.
    #[serde(default)]
    pub language: Option<String>,
    /// Shares the conversation with the person's cogent on Cogora. Absent unless they chose it.
    #[serde(default)]
    pub cogent: Option<cogent::Settings>,
    /// Enables app-lifetime face arbitration and foreground web-page presence (ADR-0079).
    /// Shares no conversation and does not depend on `cogent`.
    #[serde(default)]
    pub web_presence: Option<cogent::Settings>,
}
pub const DEFAULT_TTS_ENDPOINT: &str = "https://api.openai.com/v1/audio/speech";
pub const DEFAULT_LLM_ENDPOINT: &str = "https://api.openai.com/v1/chat/completions";
fn default_tts_endpoint() -> String {
    DEFAULT_TTS_ENDPOINT.into()
}
fn default_llm_endpoint() -> String {
    DEFAULT_LLM_ENDPOINT.into()
}
fn valid_endpoint(raw: &str, canonical: &str) -> bool {
    if raw == canonical {
        return true;
    }
    let Some(rest) = raw
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| raw.strip_prefix("http://[::1]:"))
    else {
        return false;
    };
    let (port, path) = match rest.split_once('/') {
        Some((port, tail)) => (port, tail),
        None => (rest, ""),
    };
    raw.len() <= 256
        && !port.is_empty()
        && port.parse::<u16>().is_ok_and(|p| p > 0)
        && !path.contains(['?', '#', '@', ' ', '\t', '\r', '\n'])
}
fn default_scope() -> String {
    "openai.inference".into()
}
fn default_cleaner_model() -> String {
    "gpt-5.4-mini".into()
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
            || self.cleaner_model.is_empty()
            || self.cleaner_model.len() > 128
            || !self.cleaner_model.bytes().all(|b| b.is_ascii_graphic())
            || !self
                .language
                .as_deref()
                .is_none_or(coglet_llm::realtime_token::valid_language)
            || self.model.is_empty()
            || self.model.len() > 128
            || !valid_endpoint(&self.tts_endpoint, DEFAULT_TTS_ENDPOINT)
            || !valid_endpoint(&self.llm_endpoint, DEFAULT_LLM_ENDPOINT)
            || self.cogent.as_ref().is_some_and(|c| !c.valid())
            || self.web_presence.as_ref().is_some_and(|c| !c.valid())
        {
            return Err(crate::Error::Invalid);
        }
        Ok(())
    }
}
