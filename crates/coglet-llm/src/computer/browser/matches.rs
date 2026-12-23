//! How the matches of a page query are shown to the model.
use super::{MAX_PAGE_BYTES, clip};
use serde_json::{Value, json};

/// One line per match: a JSON row, or a tag with its attributes and text,
/// indented by its depth in the outline.
pub(super) fn render(rows: &[Value], columns: bool) -> (String, bool) {
    // Names go in as they are only if they can't be taken for anything else.
    fn name(text: &str) -> String {
        let plain = |c: char| c.is_alphanumeric() || "-_:.@".contains(c);
        if text.chars().all(plain) {
            text.to_owned()
        } else {
            json!(text).to_string()
        }
    }
    let mut out = String::new();
    for row in rows {
        let mut line = if columns {
            row.to_string()
        } else {
            let depth = row["depth"].as_u64().unwrap_or(0).min(8) as usize;
            let mut line = "  ".repeat(depth);
            if let Some(at) = row["ref"].as_str() {
                line += &format!("[{at}] ");
            }
            line += &format!("<{}", name(row["tag"].as_str().unwrap_or("")));
            for (key, value) in row["attrs"].as_object().into_iter().flatten() {
                line += &format!(" {}", name(key));
                if value != "" {
                    line += &format!("={value}");
                }
            }
            line.push('>');
            if row["text"] != "" {
                line += &format!(" {}", row["text"]);
            }
            if let Some(more) = row["more"].as_u64() {
                line += &format!(" (and {more} more like this)");
            }
            line
        };
        line.push('\n');
        if out.len() + line.len() > MAX_PAGE_BYTES {
            if out.is_empty() {
                out = clip(&line, MAX_PAGE_BYTES).to_owned();
            }
            return (out, true);
        }
        out += &line;
    }
    (out, false)
}
