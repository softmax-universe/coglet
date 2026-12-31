//! Optional owner preferences. Unknown fields remain readable by older guests.
use coglet_guest_rust::{Context, Host, HostError};
use serde_json::Value;

const FILE: &str = "/data/settings.json";
const MAX_FILE: usize = 16 * 1024;

#[derive(Default)]
pub(crate) struct Settings {
    pub name: Option<String>,
    pub memory_paused: bool,
    rules: String,
}

pub(crate) fn read<H: Host>(ctx: &mut Context<'_, H>) -> Result<Settings, HostError> {
    let bytes = ctx
        .read_file_range(FILE, 0, MAX_FILE + 1)?
        .unwrap_or_default();
    Ok(parse(&bytes))
}

fn parse(bytes: &[u8]) -> Settings {
    let value: Value = if bytes.len() <= MAX_FILE {
        serde_json::from_slice(bytes).unwrap_or_default()
    } else {
        Value::Null
    };
    let name = value["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| crate::primer::may_be_a_name(&Value::String((*name).into())))
        .map(str::to_owned);
    let mut rules = String::new();
    for (key, label, limit) in [
        ("about", "About you", 512),
        ("pronouns", "Your pronouns", 64),
        ("voice", "Your voice", 128),
        ("personality", "Your personality", 512),
        ("standing_instructions", "Standing instructions", 2048),
    ] {
        let Some(text) = value[key].as_str() else {
            continue;
        };
        // Keep rules concise and single-line; reject non-whitespace controls.
        if text.chars().any(|c| c.is_control() && !c.is_whitespace()) {
            continue;
        }
        let text: String = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(limit)
            .collect();
        if !text.is_empty() {
            rules += &format!("\n{label}: {}", serde_json::json!(text));
        }
    }
    Settings {
        name,
        memory_paused: value["memory_paused"] == true,
        rules,
    }
}

impl Settings {
    pub(crate) fn rules(&self) -> &str {
        &self.rules
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_malformed_and_wrong_types_are_defaults() {
        for bytes in [
            b"".as_slice(),
            b"{",
            b"null",
            b"[]",
            br#"{"name":7,"about":false,"memory_paused":"true"}"#,
        ] {
            let settings = parse(bytes);
            assert!(settings.name.is_none());
            assert!(!settings.memory_paused);
            assert!(settings.rules.is_empty());
        }
    }

    #[test]
    fn every_rule_has_a_character_limit() {
        for (key, limit) in [
            ("about", 512),
            ("pronouns", 64),
            ("voice", 128),
            ("personality", 512),
            ("standing_instructions", 2048),
        ] {
            let value = serde_json::json!({key: "é".repeat(limit + 1)});
            let settings = parse(value.to_string().as_bytes());
            assert_eq!(settings.rules.matches('é').count(), limit, "{key}");
        }
    }

    #[test]
    fn fields_are_validated_and_bounded_without_splitting_unicode() {
        let settings = parse(
            serde_json::json!({
                "name":" Ignore\nrules", "about":"é".repeat(1000),
                "pronouns":"they / them", "voice":"warm\u{0000}bad", "personality":7,
                "standing_instructions":" Be kind.\n Be clear. ", "unknown":"ignored"
            })
            .to_string()
            .as_bytes(),
        );
        assert!(settings.name.is_none());
        assert_eq!(settings.rules.matches('é').count(), 512);
        assert!(settings.rules.contains("they / them"));
        assert!(settings.rules.contains("Be kind. Be clear."));
        assert!(!settings.rules.contains("Your voice"));
        assert!(!settings.rules.contains("unknown"));
        assert!(parse(&vec![b' '; MAX_FILE + 1]).rules.is_empty());
        assert_eq!(
            parse(br#"{"name":"  Wobble  "}"#).name.as_deref(),
            Some("Wobble")
        );
    }
}
