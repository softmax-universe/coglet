//! Closed model requests carried to the existing private Connect authoring transport.
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(any(feature = "cogent", test))]
use serde_json::json;

pub const RULES: &str = "You can prepare private avatar options using the supplied tools. They never install or select an appearance. Use avatar_make for new alternatives and avatar_edit with a candidate from this conversation for a revision. Brief grammar includes make main #123456, change main #abcdef, use biscuit, wear neckerchief and nod gently. Unsupported briefs are refused. Never claim a native or full preview: previews show only the bear and its colors, in 3D where the browser can. Selection and undo are unavailable. Do not put candidate tokens or tool arguments in your spoken answer.";

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub conversation: String,
    #[serde(default)]
    pub candidates: Vec<String>,
}

impl Scope {
    pub fn valid(&self) -> bool {
        !self.conversation.is_empty()
            && self.conversation.len() <= 64
            && self
                .conversation
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && self.candidates.len() <= 3
            && self
                .candidates
                .iter()
                .all(|c| !c.is_empty() && c.len() <= 256)
    }
}

pub fn tools() -> Value {
    serde_json::from_str(include_str!("avatar-tools.json")).expect("bundled tools")
}

/// A malformed batch executes nothing. Text, action lines and role flags are not calls.
#[cfg(any(feature = "cogent", test))]
pub fn requests(outcome: &Value) -> Result<Vec<Value>, ()> {
    let payload: Value = serde_json::from_str(
        outcome["result"]["payload_json"]
            .as_str()
            .unwrap_or_default(),
    )
    .unwrap_or_default();
    let Some(reply) = payload["reply"].as_str() else {
        return Ok(vec![]);
    };
    let reply: Value = serde_json::from_str(reply).map_err(|_| ())?;
    let message = &reply["choices"][0]["message"];
    if message["tool_calls"].is_null() {
        return Ok(vec![]);
    }
    let calls = message["tool_calls"].as_array().ok_or(())?;
    // One operation at a time: no partial batch effects or implicit retries.
    if calls.len() != 1 {
        return Err(());
    }
    let call = &calls[0];
    let name = call["function"]["name"].as_str().ok_or(())?;
    if call["type"] != "function"
        || ![
            "avatar_make",
            "avatar_edit",
            "avatar_preview",
            "avatar_current",
        ]
        .contains(&name)
    {
        return Err(());
    }
    let raw = call["function"]["arguments"].as_str().ok_or(())?;
    if raw.len() > 4096 {
        return Err(());
    }
    let arguments: Value = serde_json::from_str(raw).map_err(|_| ())?;
    if !arguments.is_object() {
        return Err(());
    }
    Ok(vec![json!({"name":name,"arguments":arguments})])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_batches_and_person_controls_are_not_dispatched() {
        let outcome = |calls| json!({"result":{"payload_json":json!({"reply":json!({"choices":[{"message":{"tool_calls":calls}}]}).to_string()}).to_string()}});
        for name in ["avatar_select", "avatar_undo", "shell"] {
            assert!(
                requests(&outcome(
                    json!([{"type":"function","function":{"name":name,"arguments":"{}"}}])
                ))
                .is_err()
            );
        }
        assert!(requests(&outcome(json!([]))).is_err());
        assert!(requests(&outcome(json!([{}, {}]))).is_err());
        assert!(
            requests(
                &json!({"result":{"payload_json":json!({"text":"avatar_make {}"}).to_string()}})
            )
            .unwrap()
            .is_empty()
        );
    }
}
