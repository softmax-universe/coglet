//! Deterministic split prompts for slow-path planning.
//!
//! Keep this layout fixed for a controller kind. Callers bound all input sizes and
//! validate replies against their own kit; this helper neither grants verbs nor
//! validates a model's output.
use serde::Serialize;
use serde_json::{Map, Value};

/// Stable, caller-supplied context. Kit order is significant and preserved, not sorted.
/// Identity is a standing role/persona, never a per-tick observation or request ID.
#[derive(Debug, Clone, Serialize)]
pub struct StablePrompt<'a> {
    pub identity: &'a str,
    pub instructions: &'a str,
    pub kit: &'a [&'a str],
    /// One fixed schema for all instances of this controller kind.
    pub reply_schema: &'a Value,
}

/// Volatile context, serialized only into the user tail.
#[derive(Debug, Clone, Serialize)]
pub struct PromptTail<'a> {
    pub observations: &'a Value,
    pub events: &'a Value,
    pub goals: &'a Value,
    pub program: &'a Value,
}

impl StablePrompt<'_> {
    /// Build with an explicitly bounded tool transcript in `tail.events`. Existing
    /// `build` remains byte-compatible for controllers with no vision history.
    pub fn build_with_tool_images(
        &self,
        tail: &PromptTail<'_>,
        keep: usize,
    ) -> Result<Map<String, Value>, serde_json::Error> {
        let mut events = tail.events.clone();
        if let Some(messages) = events.as_array_mut() {
            prune_old_tool_images(messages, keep);
        }
        self.build(&PromptTail {
            observations: tail.observations,
            events: &events,
            goals: tail.goals,
            program: tail.program,
        })
    }

    /// Build the gateway's existing `system` / `user` string input shape.
    /// Struct declaration order, JSON escaping and the supplied kit order define
    /// the exact UTF-8 bytes. No clock, random ID, or ambient state is consulted.
    pub fn build(&self, tail: &PromptTail<'_>) -> Result<Map<String, Value>, serde_json::Error> {
        Ok(Map::from_iter([
            ("system".into(), Value::String(serde_json::to_string(self)?)),
            ("user".into(), Value::String(serde_json::to_string(tail)?)),
        ]))
    }
}

/// Remove old image blocks from tool-result messages, retaining the newest `keep`
/// frames across the entire chronological transcript. Text, tool-call IDs, empty
/// results and non-tool images remain untouched. Supports OpenAI image_url and
/// Anthropic image blocks (including nested tool_result content).
///
/// Invoke on the bounded transcript before serialization/provider disclosure;
/// this never mutates a retained recording or the stable system prompt.
pub fn prune_old_tool_images(messages: &mut [Value], keep: usize) -> usize {
    fn prune(blocks: &mut Vec<Value>, remaining: &mut usize, removed: &mut usize) {
        // Retain newest first without replacing text/result envelopes. Nested
        // results and direct frames share the same chronological traversal.
        let mut i = blocks.len();
        while i > 0 {
            i -= 1;
            if blocks[i]["type"] == "tool_result"
                && let Some(content) = blocks[i]["content"].as_array_mut()
            {
                prune(content, remaining, removed);
            }
            if matches!(
                blocks[i]["type"].as_str(),
                Some("image" | "image_url" | "input_image")
            ) {
                if *remaining == 0 {
                    blocks.remove(i);
                    *removed += 1;
                } else {
                    *remaining -= 1;
                }
            }
        }
    }
    let mut remaining = keep;
    let mut removed = 0;
    for message in messages.iter_mut().rev() {
        let tool = message["role"] == "tool";
        if let Some(content) = message["content"].as_array_mut() {
            if tool {
                prune(content, &mut remaining, &mut removed);
            } else {
                for block in content.iter_mut().rev() {
                    if block["type"] == "tool_result"
                        && let Some(nested) = block["content"].as_array_mut()
                    {
                        prune(nested, &mut remaining, &mut removed);
                    }
                }
            }
        }
    }
    removed
}

#[cfg(test)]
mod image_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn keeps_last_n_frames_without_losing_text_or_tool_identity() {
        let mut messages = vec![
            json!({"role":"user","content":[{"type":"image","source":"user"}]}),
            json!({"role":"tool","tool_call_id":"one","content":[{"type":"text","text":"old"},{"type":"image_url","image_url":"a"}]}),
            json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"two","content":[{"type":"image","source":"b"},{"type":"text","text":"new"},{"type":"image","source":"c"}]}]}),
        ];
        assert_eq!(prune_old_tool_images(&mut messages, 1), 2);
        assert_eq!(messages[0]["content"].as_array().unwrap().len(), 1);
        assert_eq!(messages[1]["tool_call_id"], "one");
        assert_eq!(
            messages[1]["content"],
            json!([{"type":"text","text":"old"}])
        );
        assert_eq!(
            messages[2]["content"][0]["content"],
            json!([{"type":"text","text":"new"},{"type":"image","source":"c"}])
        );
        assert_eq!(prune_old_tool_images(&mut messages, 1), 0);
        assert_eq!(prune_old_tool_images(&mut messages, 0), 1);
    }
}
