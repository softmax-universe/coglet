//! Provider speech-session tool routing (ADR-0049 §1, slice S1).
//!
//! A provider (OpenAI Realtime / Gemini Live) proposes `do`, `ask` or
//! `remember`. The adapter normalizes it into `speech.tool_call`; neither the
//! name nor the arguments confer authority. The Face only turns an allowlisted,
//! well-formed call into ONE ordinary `intent.request` action (router policy
//! decides). On the plain `speech.tool_call` path it answers the provider at
//! once with `{status: "started"}` so the voice never blocks on slow work; on
//! the `speech.work` path (ADR-0010) the matching `intent.report` becomes the
//! single `speech.work_result`, which the adapter injects into the live
//! session. It never claims an outcome that a report did not contain.
use ciborium::Value;
use std::collections::BTreeMap;

pub const MAX_ARG_BYTES: usize = 4096;
pub const MAX_PENDING: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaceTool {
    /// Ask an app coglet to act: `do(app, request)`.
    Do { app: String, request: String },
    /// Ask the agent fabric a question: `ask(question)`.
    Ask { question: String },
    /// Store a user note: `remember(note)`.
    Remember { note: String },
}

impl FaceTool {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Do { .. } => "do",
            Self::Ask { .. } => "ask",
            Self::Remember { .. } => "remember",
        }
    }
    /// Arguments of the routed `intent.request` action.
    pub fn intent_args(&self, call: &str) -> BTreeMap<String, Value> {
        let mut args = BTreeMap::from([
            ("kind".to_owned(), Value::Text(self.name().into())),
            ("call".to_owned(), Value::Text(call.into())),
        ]);
        let text = match self {
            Self::Do { app, request } => {
                args.insert("app".into(), Value::Text(app.clone()));
                request
            }
            Self::Ask { question } => question,
            Self::Remember { note } => note,
        };
        args.insert("text".into(), Value::Text(text.clone()));
        args
    }
}

fn field(args: &[(Value, Value)], key: &str) -> Option<String> {
    args.iter()
        .find(|(k, _)| k.as_text() == Some(key))
        .and_then(|(_, v)| v.as_text())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= MAX_ARG_BYTES)
        .map(str::to_owned)
}

fn app_name(app: &str) -> bool {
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
        other => other,
    };
    let args = arguments.as_map()?;
    let allowed: &[&str] = match name {
        "do" => &["app", "request"],
        "ask" => &["question"],
        "remember" => &["note"],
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
            let app = field(args, "app")?.to_ascii_lowercase();
            if !app_name(&app) {
                return None;
            }
            FaceTool::Do {
                app,
                request: field(args, "request")?,
            }
        }
        "ask" => FaceTool::Ask {
            question: field(args, "question")?,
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

/// Profile-map result for an instant acknowledgement. `started` is not an
/// outcome claim; the provider is told to wait for the report.
pub fn started_value(tool: &FaceTool) -> Value {
    // Keys in core-deterministic (length-first, then bytewise) order.
    map(&[
        ("tool", Value::Text(tool.name().into())),
        ("status", Value::Text("started".into())),
    ])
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
        "unavailable" => ("work needs the user", true),
        _ => ("work failed", false),
    };
    map(&[
        ("code", Value::Text(code.into())),
        ("message", Value::Text(message.into())),
        ("retryable", Value::Bool(retryable)),
    ])
}

/// Map an `intent.report` to a `speech.work_result` `(status, value)`. Only a
/// `succeeded` report yields a success value; anything else is a failure whose
/// error message is the report's own summary (never narrated as success).
pub fn report_value(status: &str, summary: Option<&str>) -> (&'static str, Value) {
    let summary = summary.map(str::trim).filter(|s| !s.is_empty());
    if status == "succeeded" {
        let mut entries = vec![("status", Value::Text("succeeded".into()))];
        if let Some(summary) = summary {
            entries.push(("summary", Value::Text(summary.into())));
        }
        return ("succeeded", map(&entries));
    }
    let code = match status {
        "cancelled" => "cancelled",
        "needs_help" => "unavailable",
        _ => "internal",
    };
    let mut error = error_value(code);
    if let (Some(summary), Value::Map(entries)) = (summary, &mut error) {
        for (k, v) in entries.iter_mut() {
            if k.as_text() == Some("message") {
                *v = Value::Text(summary.into());
            }
        }
    }
    ("failed", error)
}

/// Report statuses an `intent.report` may carry; anything else is dropped.
pub fn report_status(status: &str) -> Option<&'static str> {
    Some(match status {
        "succeeded" => "succeeded",
        "failed" => "failed",
        "cancelled" => "cancelled",
        "needs_help" => "needs_help",
        _ => return None,
    })
}
