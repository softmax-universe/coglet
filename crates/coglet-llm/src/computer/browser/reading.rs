//! Paginate the existing bounded article extraction without changing the wire contract.
use super::{MAX_PAGE_BYTES, clip};
use serde_json::{Value, json};

pub const MAX_SOURCE_BYTES: usize = 65_536;
pub const DESCRIPTION: &str = "Read the main text in parts, without refs. Start with text_offset 0, then use each next_text_offset until text_cut is false. Restart at 0 if the text changes. A query is not a whole-page read. source_cut means the extraction limit left an unread remainder.";

pub fn schema() -> Value {
    json!({"type":"object","properties":{
        "tab_id":{"type":"integer"},
        "text_offset":{"type":"integer","minimum":0,"maximum":MAX_SOURCE_BYTES}
    },"required":["tab_id"],"additionalProperties":false})
}

#[derive(Default)]
pub struct Reading {
    offset: Option<usize>,
    previous: std::collections::BTreeMap<u64, String>,
}
impl Reading {
    pub fn request(
        &mut self,
        args: &mut serde_json::Map<String, Value>,
    ) -> Result<bool, &'static str> {
        self.offset = None;
        let Some(offset) = args.remove("text_offset") else {
            return Ok(false);
        };
        let offset = offset
            .as_u64()
            .filter(|n| *n <= MAX_SOURCE_BYTES as u64)
            .ok_or("text_offset must be a whole byte offset from next_text_offset")?
            as usize;
        self.offset = Some(offset);
        args.insert("mode".into(), json!("article"));
        args.insert("max_bytes".into(), json!(MAX_SOURCE_BYTES));
        Ok(true)
    }
    pub fn result(&mut self, raw: &Value) -> Option<Value> {
        let offset = self.offset.take()?;
        let tab = raw["tab_id"].as_u64()?;
        let text = clip(raw["text"].as_str().unwrap_or(""), MAX_SOURCE_BYTES);
        let changed = self.previous.get(&tab).is_some_and(|old| old != text);
        self.previous.insert(tab, text.to_owned());
        if offset > 0 && changed {
            return Some(
                json!({"tab_id":tab,"text_changed":true,"note":"Text changed. Restart chrome_look at text_offset 0 before selecting passages."}),
            );
        }
        if offset > text.len() || !text.is_char_boundary(offset) {
            return Some(
                json!({"error":"invalid_argument","note":"Restart chrome_look at text_offset 0; use its next_text_offset."}),
            );
        }
        let part = clip(&text[offset..], MAX_PAGE_BYTES);
        let end = offset + part.len();
        let cut = end < text.len();
        let mut out = json!({"tab_id":tab,"untrusted_text":part,
            "text_offset":offset,"text_end":end,"text_bytes":text.len(),
            "text_cut":cut,"source_cut":raw["truncated"] == true || raw["text"].as_str().is_some_and(|t| t.len() > text.len())});
        if cut {
            out["next_text_offset"] = json!(end);
        }
        Some(out)
    }
}
