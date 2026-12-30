//! Version 1 of the shared user-inbox contract; see `spec/user-inbox.md`.
use crate::contract::Outcome;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Messages use the same request/closing envelope as the other leaf contracts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body")]
pub enum Inbox {
    #[serde(rename = "inbox.ask")]
    Ask { id: String, query: InboxQuery },
    #[serde(rename = "inbox.answer")]
    Answer {
        id: String,
        result: Outcome<InboxReply>,
    },
}

/// An item id is local to the inbox, not the enclosing request id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InboxEntry {
    pub id: String,
    pub content: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

/// Owner-defined policy data, replaceable while the coglet runs.
/// Empty rules preserve the implementation's existing behavior.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InboxRules {
    #[serde(default = "empty_rules")]
    pub content: Value,
}
fn empty_rules() -> Value {
    serde_json::json!({})
}
impl Default for InboxRules {
    fn default() -> Self {
        Self {
            content: empty_rules(),
        }
    }
}
fn default_limit() -> u32 {
    100
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum InboxQuery {
    /// Insert or replace one entry; returns the committed entry.
    Put {
        entry: InboxEntry,
    },
    Get {
        entry_id: String,
    },
    /// Ascending entry-id order, exclusive `after`; limit must be 1..=100.
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
        #[serde(default = "default_limit")]
        limit: u32,
    },
    Remove {
        entry_id: String,
    },
    GetRules,
    /// Validate and atomically replace rules; invalid rules leave old rules intact.
    SetRules {
        rules: InboxRules,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InboxReply {
    Entry { entry: Option<InboxEntry> },
    Entries { entries: Vec<InboxEntry> },
    Removed { existed: bool },
    Rules { rules: InboxRules },
}

/// Supplementary dispatcher checks; the language-neutral wire suite lives in
/// `conformance/inbox/` (see `spec/user-inbox.md` for bridge setup).
/// Run against an isolated empty
/// inbox using its normal message dispatcher. The dispatcher must return the
/// closing answer; transport errors should fail the caller's test.
///
/// This checks the common data operations, duplicate request handling and default
/// rules round trip. Owners must additionally test their rule language and restart
/// persistence. It intentionally requires no runtime or consumer dependency.
pub mod conformance {
    use super::*;

    /// Check a live update using a valid, owner-supplied nondefault rule value.
    /// Call after the common suite, with fresh request ids reserved by this helper.
    pub fn check_rules(
        mut exchange: impl FnMut(Inbox) -> Inbox,
        rules: InboxRules,
    ) -> Result<(), String> {
        for (id, query) in [
            (
                "live-set-rules",
                InboxQuery::SetRules {
                    rules: rules.clone(),
                },
            ),
            ("live-get-rules", InboxQuery::GetRules),
        ] {
            let expected = Inbox::Answer {
                id: id.into(),
                result: Outcome::Ok(InboxReply::Rules {
                    rules: rules.clone(),
                }),
            };
            if exchange(Inbox::Ask {
                id: id.into(),
                query,
            }) != expected
            {
                return Err(format!("inbox contract case {id} failed"));
            }
        }
        Ok(())
    }

    pub fn check(mut exchange: impl FnMut(Inbox) -> Inbox) -> Result<(), String> {
        let entry = InboxEntry {
            id: "contract-item".into(),
            content: serde_json::json!({"text": "example"}),
            labels: vec![],
        };
        let cases = [
            (
                "put",
                InboxQuery::Put {
                    entry: entry.clone(),
                },
                InboxReply::Entry {
                    entry: Some(entry.clone()),
                },
            ),
            (
                "put",
                InboxQuery::Put {
                    entry: entry.clone(),
                },
                InboxReply::Entry {
                    entry: Some(entry.clone()),
                },
            ),
            (
                "get",
                InboxQuery::Get {
                    entry_id: entry.id.clone(),
                },
                InboxReply::Entry {
                    entry: Some(entry.clone()),
                },
            ),
            (
                "list",
                InboxQuery::List {
                    after: None,
                    limit: 100,
                },
                InboxReply::Entries {
                    entries: vec![entry.clone()],
                },
            ),
            (
                "set-rules",
                InboxQuery::SetRules {
                    rules: InboxRules::default(),
                },
                InboxReply::Rules {
                    rules: InboxRules::default(),
                },
            ),
            (
                "get-rules",
                InboxQuery::GetRules,
                InboxReply::Rules {
                    rules: InboxRules::default(),
                },
            ),
            (
                "remove",
                InboxQuery::Remove {
                    entry_id: entry.id.clone(),
                },
                InboxReply::Removed { existed: true },
            ),
            (
                "remove-again",
                InboxQuery::Remove {
                    entry_id: entry.id.clone(),
                },
                InboxReply::Removed { existed: false },
            ),
            (
                "missing",
                InboxQuery::Get { entry_id: entry.id },
                InboxReply::Entry { entry: None },
            ),
        ];
        for (id, query, reply) in cases {
            let expected = Inbox::Answer {
                id: id.into(),
                result: Outcome::Ok(reply),
            };
            if exchange(Inbox::Ask {
                id: id.into(),
                query,
            }) != expected
            {
                return Err(format!("inbox contract case {id} failed"));
            }
        }
        Ok(())
    }
}
