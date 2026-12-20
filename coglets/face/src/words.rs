//! Conversation bounds retain counters only, never ephemeral chat text.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MOST_IN_A_ROW: u64 = 2;
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Words {
    in_a_row: u64,
}
impl Words {
    pub fn human_replied(&mut self) {
        self.in_a_row = 0;
    }
    pub fn say(&mut self) -> bool {
        if self.in_a_row >= MOST_IN_A_ROW {
            return false;
        }
        self.in_a_row += 1;
        true
    }
}
/// Missing `keep` remains compatible with older senders; explicit null means
/// ephemeral. A string is a bounded durable-instruction candidate for Factory,
/// never automatically installed policy. Unknown keys/types are rejected.
pub(super) fn reply(payload: &Value) -> Option<(&str, Option<&str>)> {
    let object = payload.as_object()?;
    if object
        .keys()
        .any(|k| !matches!(k.as_str(), "text" | "keep"))
    {
        return None;
    }
    let text = object.get("text")?.as_str()?;
    if text.trim().is_empty() || text.len() > super::MAX_TEXT_BYTES {
        return None;
    }
    let keep = match object.get("keep") {
        None | Some(Value::Null) => None,
        Some(Value::String(s))
            if !s.trim().is_empty() && s.len() <= 600 && !s.chars().any(char::is_control) =>
        {
            Some(s.as_str())
        }
        _ => return None,
    };
    Some((text, keep))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counter_survives_restart_and_only_human_resets() {
        let mut w = Words::default();
        assert!(w.say());
        assert!(w.say());
        assert!(!w.say());
        let mut w: Words = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
        assert!(!w.say());
        w.human_replied();
        assert!(w.say());
    }
    #[test]
    fn explicit_keep_is_separate_from_chat() {
        assert_eq!(
            reply(&serde_json::json!({"text":"hello","keep":null})),
            Some(("hello", None))
        );
        assert_eq!(
            reply(&serde_json::json!({"text":"noted","keep":"Use metric units."})),
            Some(("noted", Some("Use metric units.")))
        );
        for keep in [
            serde_json::json!(false),
            serde_json::json!(""),
            serde_json::json!("a\nb"),
        ] {
            assert!(reply(&serde_json::json!({"text":"hello","keep":keep})).is_none());
        }
    }
}
