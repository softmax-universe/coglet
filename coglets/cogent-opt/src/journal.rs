//! Self-observability journal: emits PII-scrubbed `GrowthEntry` JSON via `Cx::log`
//! (appended to `/logs/events.jsonl` by the runtime) and keeps a bounded in-state copy.
use crate::state::{GrowthEntry, State, clamp_str};
use coglet_kinds::step::Cx;

/// Scrubs URLs, email-like strings, and token-like prefixes before logging.
pub fn scrub_summary(raw: &str) -> String {
    let mut words: Vec<&str> = Vec::new();
    for token in raw.split_whitespace() {
        let lower = token.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || token.contains('@')
            || lower.starts_with("sk-")
            || lower.starts_with("ghp_")
            || lower.starts_with("gho_")
            || lower.starts_with("cgr_")
            || token.starts_with("/Users/")
        {
            words.push("[redacted]");
        } else {
            words.push(token);
        }
    }
    clamp_str(&words.join(" "), 240)
}

pub fn record(state: &mut State, cx: &mut Cx, mut entry: GrowthEntry) {
    entry.summary = scrub_summary(&entry.summary);
    if let Ok(json) = serde_json::to_string(&entry) {
        cx.log(json);
    }
    state.push_journal(entry);
}
