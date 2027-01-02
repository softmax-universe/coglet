//! Inputs retained by one app-presence turn.
use super::{cogent, turn_log::TurnLog};
use coglet_llm::computer::TurnModality;
use serde_json::Value;
use std::sync::{Arc, atomic::AtomicBool};
pub(super) struct TurnRequest<'a> {
    pub(super) target: &'a str,
    /// Whether the planner serves the turn: the Mac's own, or an App Bridge's.
    pub(super) planner: bool,
    pub(super) turn: &'a str,
    pub(super) text: &'a str,
    /// The person's original text or transcript, before any cleanup.
    pub(super) original_words: &'a str,
    pub(super) image: Option<coglet_proto::conversation::ConversationImage>,
    pub(super) modality: TurnModality,
    pub(super) language: Option<String>,
    pub(super) history: Vec<(String, String)>,
    pub(super) stopped: Arc<AtomicBool>,
    pub(super) stop_notify: Arc<tokio::sync::Notify>,
    pub(super) log: TurnLog,
    /// The app's answer to `context.now`, or null.
    pub(super) context: &'a Value,
    /// Where the person was for each request in `history`.
    pub(super) places: Vec<Option<Value>>,
    /// Whether `history` can hold exchanges from the person's other faces.
    pub(super) shared: bool,
    /// Search queries that the host established to hold public facts only, never made
    /// from what was said, a page or a model. The coglets search for no other. Nothing
    /// supplies them yet, so their search is off.
    pub(super) public_search_queries: super::chrome::PublicSearchQueries,
    pub(super) page_foreground: Option<(u64, String)>,
    pub(super) page_settings: Option<cogent::Settings>,
}
