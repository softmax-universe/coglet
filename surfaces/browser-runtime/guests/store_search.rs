//! Narrow direct-user search grammar. Never infer a target or a request from history.
use crate::attached_stores::Store;

/// Reserve explicit attachment searches even when malformed, so model output cannot
/// turn a rejected direct request into a differently targeted helper call.
pub fn candidate(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    text.starts_with("search the attached ") || text.starts_with("search attached ")
}

/// A filename lookup, optionally with a simple content question and answer format.
/// Quoted instructions, multiple targets, paths, and compound actions do not parse.
pub fn request<'a>(text: &str, stores: &'a [Store]) -> Option<&'a str> {
    if text.len() > 1024 || text.chars().any(char::is_control) {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("search the attached ")
        .or_else(|| lower.strip_prefix("search attached "))?;
    let (name, rest) = rest.split_once(" store for ")?;
    // Matching is case-insensitive, including the optional response instruction.
    let rest = rest
        .strip_suffix(" answer only yes, no or unavailable.")
        .unwrap_or(rest);
    let (file, question) = match rest.split_once(". does it mention ") {
        Some((file, question)) => (file, Some(question.strip_suffix('?')?)),
        None => (rest.strip_suffix('.').unwrap_or(rest), None),
    };
    if file.is_empty()
        || file.len() > 128
        || !file.contains('.')
        || file.starts_with('.')
        || file.contains("..")
        || !file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return None;
    }
    if let Some(topic) = question
        && (topic.is_empty()
            || topic.len() > 128
            || !topic
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b' '))
    {
        return None;
    }
    let mut matches = stores.iter().filter(|s| s.name.eq_ignore_ascii_case(name));
    let store = matches.next()?;
    matches.next().is_none().then_some(store.path.as_str())
}
