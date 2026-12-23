//! What the person selected, points at and clicked on the page they have open.
use super::clip;
use serde_json::{Map, Value, json};

/// What the person selected, points at, clicked and sees in front of the page. The
/// extension's own words stay plain; the page's go under `untrusted_`.
pub(super) fn shown(raw: &Value) -> Option<Value> {
    fn part(raw: &Value, texts: &[(&str, &str, usize)]) -> Option<Value> {
        let mut out = Map::new();
        for key in ["kind", "where"] {
            let word = raw[key]
                .as_str()
                .filter(|w| w.len() <= 24 && w.chars().all(|c| c.is_ascii_lowercase() || c == ' '));
            if let Some(word) = word {
                out.insert(key.into(), json!(word));
            }
        }
        if let Some(reference) = raw["ref"].as_str() {
            out.insert("ref".into(), json!(clip(reference, 16)));
        }
        for key in ["percent", "seconds_ago"] {
            if let Some(number) = raw[key].as_u64() {
                out.insert(key.into(), json!(number));
            }
        }
        if raw["in_cover"] == true {
            out.insert("in_cover".into(), json!(true));
        }
        for (key, shown, bytes) in texts {
            if let Some(text) = raw[*key].as_str().filter(|text| !text.is_empty()) {
                out.insert((*shown).into(), json!(clip(text, *bytes)));
            }
        }
        (!out.is_empty()).then_some(Value::Object(out))
    }
    let name = [("name", "untrusted_name", 160)];
    let text = [("text", "untrusted_text", 1_000)];
    let mut out = Map::new();
    for (key, texts) in [("selection", &text), ("focus", &name), ("mouse", &name)] {
        if let Some(value) = part(&raw[key], texts) {
            out.insert(key.into(), value);
        }
    }
    for (key, texts, most) in [("covers", &text, 3), ("clicks", &name, 8)] {
        let rows = raw[key].as_array().map_or(&[][..], Vec::as_slice);
        let rows: Vec<Value> = rows
            .iter()
            .filter_map(|row| part(row, texts))
            .take(most)
            .collect();
        if !rows.is_empty() {
            out.insert(key.into(), json!(rows));
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}
