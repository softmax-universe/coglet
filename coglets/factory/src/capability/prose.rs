//! Bounded anti-hardcoding heuristic, not a JavaScript security boundary.
//! Long literal runs belong in reviewed policy advice, not a live-state script.
use std::collections::BTreeMap;

pub const WINDOW_BYTES: usize = 60;
pub const MAX_WRITTEN_BYTES: usize = 3_000;

fn fingerprint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    })
}

/// Count non-overlapping output bytes also found in source windows. Hash hits
/// are byte-verified, including collisions; overlapping windows count once.
pub fn written_bytes(source: &str, lines: &[String]) -> usize {
    let mut runs: BTreeMap<u64, Vec<&[u8]>> = BTreeMap::new();
    for window in source.as_bytes().windows(WINDOW_BYTES) {
        let hits = runs.entry(fingerprint(window)).or_default();
        if !hits.contains(&window) {
            hits.push(window);
        }
    }
    lines
        .iter()
        .map(|line| {
            let bytes = line.as_bytes();
            let mut end = 0;
            let mut total = 0;
            for (i, window) in bytes.windows(WINDOW_BYTES).enumerate() {
                if runs
                    .get(&fingerprint(window))
                    .is_some_and(|hits| hits.contains(&window))
                {
                    total += (i + WINDOW_BYTES).saturating_sub(end.max(i));
                    end = i + WINDOW_BYTES;
                }
            }
            total
        })
        .sum()
}

/// Extract literal text for pre-trial admission. This deliberately conservative
/// lexer also treats template substitutions as text. It is not a JS parser;
/// the runtime trial remains responsible for syntax and live-state behavior.
/// Escaped quotes, backslashes and whitespace are decoded before matching.
fn literals(source: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '/' && chars.peek() == Some(&'/') {
            for c in chars.by_ref() {
                if c == '\n' {
                    break;
                }
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            while let Some(c) = chars.next() {
                if c == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    break;
                }
            }
        } else if matches!(c, '\'' | '"' | '`') {
            let mut text = String::new();
            while let Some(next) = chars.next() {
                if next == c {
                    break;
                }
                if next == '\\' {
                    if let Some(escaped) = chars.next() {
                        text.push(match escaped {
                            'n' => '\n',
                            'r' => '\r',
                            't' => '\t',
                            other => other,
                        });
                    }
                } else {
                    text.push(next);
                }
            }
            result.push(text);
        }
    }
    result
}

pub(super) fn check(source: &str) -> Result<(), &'static str> {
    let lines = literals(source);
    // Match against decoded literals as well, so JS escaping cannot hide prose.
    let decoded = lines.join("\n");
    if written_bytes(&decoded, &lines) > MAX_WRITTEN_BYTES {
        Err(
            "script embeds over 3000 bytes of literal runs of at least 60 bytes; read live observations and move lasting prose to For Logos advice",
        )
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_are_verified_and_overlap_is_not_double_counted() {
        let text = "a".repeat(100);
        assert_eq!(written_bytes(&text, std::slice::from_ref(&text)), 100);
        assert_eq!(written_bytes(&text, &["b".repeat(100)]), 0);
        assert_eq!(written_bytes(&text, &["a".repeat(59)]), 0);
    }
    #[test]
    fn live_read_passes_and_large_literal_prose_is_rejected() {
        assert!(check("function run(state) { return state.observation; }").is_ok());
        assert!(check(&format!("return {:?};", "a".repeat(3000))).is_ok());
        assert!(check(&format!("return {:?};", "a".repeat(3001))).is_err());
        assert!(check(&format!("// {}\nreturn state.text;", "a".repeat(4000))).is_ok());
        assert!(check(&format!("return '{}';", "a\\'".repeat(1600))).is_err());
        assert!(check(&format!("return '{}';", "a\\'".repeat(1200))).is_ok());
    }
}
