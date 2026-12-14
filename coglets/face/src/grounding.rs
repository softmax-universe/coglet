//! Bounded application-level L9 projection, not Work admission or a model call.
//!
//! A producer attaches `grounding` to its application mission report and the
//! router pins the same `request` on `face.focus`. To resolve a question, that
//! producer sends `grounded` with an explicit typed `answer`; Face never treats
//! speech text, a background report, or a candidate as permission to execute.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_CANDIDATES: usize = 8;
pub const MAX_VALUE_BYTES: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExpectedType {
    Text,
    Integer,
    Boolean,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    pub slot_name: String,
    pub expected_type: ExpectedType,
    pub required: bool,
    pub candidates: Vec<Value>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub slot_name: String,
    pub value: Value,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum Grounding {
    Grounded {
        request: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<Answer>,
    },
    Ambiguous {
        request: String,
        slot: Slot,
    },
    Missing {
        request: String,
        slot: Slot,
    },
}
fn name(s: &str) -> bool {
    // Human slot labels, not opaque IDs or encoded credential suffixes.
    !s.is_empty()
        && s.len() <= 32
        && s.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_')
        && s.bytes().any(|b| b.is_ascii_alphabetic())
}
fn text(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= MAX_VALUE_BYTES
        && !s.chars().any(char::is_control)
        // Preserve Face's existing surface privacy/prose boundary; never leak
        // paths, markup or internal operation tokens through candidate labels.
        && coglet_fast_loop::face_prose(s, usize::MAX).as_deref() == Some(s)
}
impl Slot {
    fn accepts(&self, value: &Value) -> bool {
        match self.expected_type {
            ExpectedType::Text => value.as_str().is_some_and(text),
            ExpectedType::Integer => value.as_i64().is_some(),
            ExpectedType::Boolean => value.is_boolean(),
        }
    }
    fn valid(&self, ambiguous: bool) -> bool {
        name(&self.slot_name)
            && self.required
            && if ambiguous {
                (2..=MAX_CANDIDATES).contains(&self.candidates.len())
                    && self
                        .candidates
                        .iter()
                        .enumerate()
                        .all(|(i, v)| self.accepts(v) && !self.candidates[..i].contains(v))
            } else {
                self.candidates.is_empty()
            }
    }
}
impl Grounding {
    pub fn request(&self) -> &str {
        match self {
            Self::Grounded { request, .. }
            | Self::Ambiguous { request, .. }
            | Self::Missing { request, .. } => request,
        }
    }
    pub fn slot(&self) -> Option<&Slot> {
        match self {
            Self::Grounded { .. } => None,
            Self::Ambiguous { slot, .. } | Self::Missing { slot, .. } => Some(slot),
        }
    }
    /// Validate before projection. Exactly one bounded slot is asked per report.
    pub fn valid(&self) -> bool {
        super::hex_id(self.request(), 32)
            && match self {
                Self::Grounded { answer, .. } => answer.as_ref().is_none_or(|a| {
                    name(&a.slot_name)
                        && (a.value.as_str().is_some_and(text)
                            || a.value.as_i64().is_some()
                            || a.value.is_boolean())
                }),
                Self::Ambiguous { slot, .. } => slot.valid(true),
                Self::Missing { slot, .. } => slot.valid(false),
            }
    }
    /// A pending slot cannot be silently erased by an ordinary working report.
    /// The pinned producer must explicitly resolve that exact request and slot.
    pub(crate) fn follows(&self, previous: Option<&Self>) -> bool {
        let pending = previous.and_then(Self::slot);
        match self {
            Self::Grounded { answer, .. } => match (pending, answer) {
                (Some(slot), Some(a)) => {
                    previous.is_some_and(|p| p.request() == self.request())
                        && a.slot_name == slot.slot_name
                        && slot.accepts(&a.value)
                        && (slot.candidates.is_empty() || slot.candidates.contains(&a.value))
                }
                (Some(_), None) => false,
                (None, Some(_)) => previous == Some(self),
                (None, None) => true,
            },
            // Repeating a question is harmless; changing it requires a fresh
            // router-selected request rather than guessing through several slots.
            _ => previous.is_none() || previous == Some(self),
        }
    }
    pub fn question(&self) -> Option<String> {
        let slot = self.slot()?;
        let label = slot.slot_name.replace('_', " ");
        Some(if slot.candidates.is_empty() {
            let kind = match slot.expected_type {
                ExpectedType::Text => "text",
                ExpectedType::Integer => "an integer",
                ExpectedType::Boolean => "true or false",
            };
            format!("What is the {label}? Please provide {kind}.")
        } else {
            let choices = slot
                .candidates
                .iter()
                .map(|v| match v {
                    Value::String(s) => format!("\"{s}\""),
                    _ => v.to_string(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("Which {label}: {choices}?")
        })
    }
}
