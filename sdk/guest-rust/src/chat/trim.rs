//! Maps `llm.chat` history onto the `conservative` ladder in `coglet-memory`.
use super::{ContentBlock, Message, Role};
use coglet_memory::context::trim::{
    Rendered, TrimConfig, TrimEntry, stub_line, trim_conservative_after,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Settings for [`super::ChatConfig::trim`].
///
/// A tool result is replaced by a one-line stub when a newer result of the same
/// tool and input repeats or supersedes it. `#<n>` in the stub counts the tool
/// results of that request from 1. Error and success results never replace each
/// other. Only results made of plain text blocks are replaced.
///
/// The view is recomputed for every request, so a newer result can rewrite
/// bytes that an earlier request sent. Set `prefix_cut_bytes` to keep a warm
/// provider prefix unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolResultTrim {
    /// The newest this-many tool results are never trimmed.
    pub keep_recent: usize,
    /// Warm-prefix cut, counted over plain-text tool-result bytes in history
    /// order (not over the whole request). A result starting before it is kept.
    pub prefix_cut_bytes: u64,
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Byte length of a result made only of plain text blocks without cache marks.
fn plain_text_bytes(content: &[ContentBlock]) -> Option<u64> {
    content.iter().try_fold(0u64, |total, block| match block {
        ContentBlock::Text {
            text,
            cache_control: None,
        } => Some(total + text.len() as u64),
        _ => None,
    })
}

/// A copy of `history` with trimmed tool results replaced by stubs. Messages
/// are never dropped or reordered, so tool call and result pairing is kept.
pub(super) fn request_view(setting: ToolResultTrim, history: &[Message]) -> Vec<Message> {
    // Providers may reuse call ids, so pair each result with the latest call.
    let mut calls = BTreeMap::new();
    let mut entries = Vec::new();
    let mut positions = Vec::new();
    for (position, message) in history.iter().enumerate() {
        for block in &message.content {
            if let ContentBlock::ToolUse {
                id, name, input, ..
            } = block
            {
                let args = sha256(input.to_string().as_bytes());
                calls.insert(id.as_str(), (name.as_str(), args));
            }
        }
        if message.role != Role::Tool {
            continue;
        }
        let call = message.tool_call_id.as_deref().and_then(|id| calls.get(id));
        let text_bytes = plain_text_bytes(&message.content);
        let id = entries.len() as u64 + 1;
        entries.push(TrimEntry {
            id,
            tool: call.map_or_else(String::new, |(name, _)| {
                format!("{}:{name}", u8::from(message.is_error))
            }),
            args_sha256: call.map_or_else(|| id.to_string(), |(_, args)| args.clone()),
            output_sha256: sha256(format!("{:?}", message.content).as_bytes()),
            output_bytes: text_bytes.unwrap_or(0),
            seq: id,
            pinned: call.is_none() || text_bytes.is_none(),
            result_ids: Vec::new(),
            trimmed: false,
        });
        positions.push(position);
    }
    let config = TrimConfig {
        keep_recent: setting.keep_recent,
        ..TrimConfig::default()
    };
    let outcome = trim_conservative_after(setting.prefix_cut_bytes, &entries, &config);
    let mut view = history.to_vec();
    for (position, rendered) in positions.into_iter().zip(&outcome.rendered) {
        if *rendered != Rendered::Kept {
            view[position].content = vec![ContentBlock::text(stub_line(rendered))];
        }
    }
    view
}
