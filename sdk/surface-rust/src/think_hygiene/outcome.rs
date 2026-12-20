//! Stable refusal reasons and the successful reply/recall outcomes.

use std::fmt;

/// Stable refusal reasons. Every refusal leaves budget, history and stop state
/// unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The exact canonical tool call was already admitted in this think.
    DuplicateTool,
    /// A size, depth, node, call-count, history or reply bound was exceeded.
    Limit,
    /// Unsupported or ambiguous input.
    InvalidCall,
    /// The shared work budget cannot cover the operation.
    Budget,
    /// A reply stop has latched; all further operations refuse.
    Stopped,
}

impl Refusal {
    /// Same stable strings as the Python helper's `Refused.reason`.
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::DuplicateTool => "duplicate_tool",
            Refusal::Limit => "limit",
            Refusal::InvalidCall => "invalid_call",
            Refusal::Budget => "budget",
            Refusal::Stopped => "stopped",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "think refused: {}", self.reason())
    }
}

impl std::error::Error for Refusal {}

/// Successful reply inspection (a stop is not a refusal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyDecision {
    Continue,
    Stop,
}

/// Explicit recall feedback, so an empty recall is never silence. Result items
/// stay caller-owned and are only borrowed.
#[derive(Debug, PartialEq, Eq)]
pub struct Recall<'a, T> {
    pub results: &'a [T],
}

impl<T> Recall<'_, T> {
    pub fn found_nothing(&self) -> bool {
        self.results.is_empty()
    }

    /// `Some("Recall found nothing.")` for an empty recall; forward it.
    pub fn message(&self) -> Option<&'static str> {
        self.found_nothing().then_some("Recall found nothing.")
    }
}
