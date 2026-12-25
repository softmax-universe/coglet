//! Provider speech-session tool validation (ADR-0049 §1, slice S1).
//!
//! Parsing a tool confers no execution authority. ADR-0051 work routing is
//! optional and bound to trusted installed source/executor configuration.
//! Without it every well-formed call remains terminal unavailable; `do` is
//! unavailable even when the finite ask/remember/recall route is configured.
use ciborium::Value;

pub const MAX_ARG_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaceTool {
    /// Ask an app coglet to act: `do(app, request)`.
    Do { app: String, request: String },
    /// Ask the agent fabric a question: `ask(question)`.
    Ask { question: String },
    /// Store a user note: `remember(note)`.
    Remember { note: String },
    /// Query actor-authorized scoped memory, never an administrative read.
    Recall { query: String },
}

fn field(args: &[(Value, Value)], key: &str) -> Option<String> {
    args.iter()
        .find(|(k, _)| k.as_text() == Some(key))
        .and_then(|(_, v)| v.as_text())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= MAX_ARG_BYTES)
        .map(str::to_owned)
}

pub(crate) fn app_name(app: &str) -> bool {
    !app.is_empty()
        && app.len() <= 64
        && app
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
}

/// Normalize a provider tool request. Unknown names, extra keys, missing or
/// oversized fields are rejected (`None`) and are never routed.
pub fn normalize(name: &str, arguments: &Value) -> Option<FaceTool> {
    // Wire operations use dotted names; provider declarations use short names.
    let name = match name {
        "face.do" => "do",
        "face.ask" => "ask",
        "face.remember" => "remember",
        "face.recall" => "recall",
        other => other,
    };
    let args = arguments.as_map()?;
    let allowed: &[&str] = match name {
        "do" => &["app", "request"],
        "ask" => &["question"],
        "remember" => &["note"],
        "recall" => &["query"],
        _ => return None,
    };
    if args.len() != allowed.len()
        || args
            .iter()
            .any(|(k, _)| !k.as_text().is_some_and(|k| allowed.contains(&k)))
    {
        return None;
    }
    Some(match name {
        "do" => {
            // Browser aliases and commands are exact bytes, never normalized.
            let exact = |key: &str| {
                args.iter()
                    .find(|(k, _)| k.as_text() == Some(key))
                    .and_then(|(_, v)| v.as_text())
                    .filter(|s| !s.is_empty() && s.len() <= MAX_ARG_BYTES)
                    .map(str::to_owned)
            };
            let app = exact("app")?;
            if !app_name(&app) {
                return None;
            }
            FaceTool::Do {
                app,
                request: exact("request")?,
            }
        }
        "ask" => FaceTool::Ask {
            question: field(args, "question")?,
        },
        "recall" => FaceTool::Recall {
            query: field(args, "query")?,
        },
        _ => FaceTool::Remember {
            note: field(args, "note")?,
        },
    })
}

fn map(entries: &[(&str, Value)]) -> Value {
    Value::Map(
        entries
            .iter()
            .map(|(k, v)| (Value::Text((*k).into()), v.clone()))
            .collect(),
    )
}

/// Common `error` (spec common.cddl): `{code, message, retryable}`.
pub fn error_value(code: &str) -> Value {
    let (message, retryable) = match code {
        "invalid_argument" => (
            "tool call refused: unknown tool or malformed arguments",
            false,
        ),
        "resource_exhausted" => ("too much work already in flight", true),
        "cancelled" => ("work was cancelled", false),
        "unavailable" => ("no authorized work consumer is installed", false),
        _ => ("work failed", false),
    };
    map(&[
        ("code", Value::Text(code.into())),
        ("message", Value::Text(message.into())),
        ("retryable", Value::Bool(retryable)),
    ])
}
