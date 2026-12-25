//! Release-pinned schema selection. Peer-provided URIs are compared, never fetched.
use crate::{ContractProfile, Result};
use serde_json::Value;
use std::sync::OnceLock;

fn operations() -> &'static Value {
    static CATALOG: OnceLock<Value> = OnceLock::new();
    &CATALOG.get_or_init(|| {
        serde_json::from_str(include_str!("../../../spec/capabilities/bindings.json"))
            .expect("built-in catalog JSON")
    })["operations"]
}
/// Reserved private-store ingress namespaces. Catalog pinning authenticates the
/// schema, not privacy: these can never fall back to public event admission.
pub fn private_store_kind(kind: &str) -> bool {
    [
        "mail.",
        "health.",
        "location.",
        "person.",
        "media.",
        "people.",
        "messaging.",
    ]
    .iter()
    .any(|prefix| kind.starts_with(prefix))
}

pub fn private_kind(kind: &str) -> bool {
    kind.starts_with("speech.") || private_store_kind(kind)
}

/// True for a built-in adapter operation, in any direction.
pub fn is_operation(name: &str) -> bool {
    operations().get(name).is_some()
}

pub fn operation(name: &str, direction: &str) -> Result<&'static Value> {
    let op = operations().get(name).ok_or("unsupported operation")?;
    if op["direction"] != direction {
        return Err("operation direction mismatch".into());
    }
    Ok(op)
}

/// ADR-0014: immutable trusted fixture selection, never inferred from peer data.
pub fn operation_with_echo(
    echo_fixture: bool,
    name: &str,
    direction: &str,
) -> Result<&'static Value> {
    if echo_fixture && name == "test.echo" {
        static EVENT: OnceLock<Value> = OnceLock::new();
        static ACTION: OnceLock<Value> = OnceLock::new();
        return match direction {
            "event" => Ok(EVENT.get_or_init(|| serde_json::json!({
                "entry":"test.echo", "direction":"event", "input":"common:profile-map", "output":null
            }))),
            "action" => Ok(ACTION.get_or_init(|| serde_json::json!({
                "entry":"test.echo", "direction":"action", "input":"common:profile-map", "output":"surface:empty-map"
            }))),
            _ => Err("fixture operation direction mismatch".into()),
        };
    }
    operation(name, direction)
}
pub fn check(rule: &Value, value: &Value) -> Result<()> {
    // Binding rules are never retained historical roots: current codec only.
    ContractProfile::Surface01.validate_current(
        &rule
            .as_str()
            .ok_or("missing catalog rule")?
            .replacen(':', "::", 1),
        value,
    )
}
pub fn uri(rule: &Value) -> Result<String> {
    let (family, name) = rule
        .as_str()
        .ok_or("missing catalog rule")?
        .split_once(':')
        .ok_or("invalid catalog rule")?;
    Ok(format!(
        "https://coglet.dev/spec/messages/{family}.schema.json#/$defs/{name}"
    ))
}
pub fn resources(name: &str) -> &'static [&'static str] {
    match name {
        "expression.set_expression" => &["display.face"],
        "speech.speak_chunk" | "speech.stop" | "speech.backchannel" | "speech.position"
        | "speech.heard" => &["audio.speaker"],
        "speech.start" | "speech.partial" | "speech.end" => &["audio.mic"],
        "speech.barge_in"
        | "speech.session_open"
        | "speech.session_close"
        | "speech.tool_call"
        | "speech.tool_result" => &["audio.mic", "audio.speaker"],
        "speech.work_intent" | "speech.work_done" | "speech.work_result" | "speech.work_state" => {
            &["audio.mic", "audio.speaker"]
        }
        _ => &[],
    }
}
