//! Typed `llm.chat` builders and persisted multi-wake `AgentLoop` state machine
//! for deterministic Wasm coglets (ADR-0055).
//!
//! Each coglet wake executes one short deterministic step and then discards its
//! instance. [`AgentLoop`] persists conversation history (including `thinking` /
//! `redacted_thinking` and `tool_use` blocks) and pending LLM/tool correlation
//! state in `/data/...`, bridging multi-turn tool calling across wakes without
//! violating Coglet's capability boundaries: tool declarations are advisory only,
//! and external tool execution always goes through explicit host-gated [`Action`]s.
use crate::{Event, HostError, LlmRequest};
use coglet_types::Value as Cbor;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};

pub const CAPABILITY: &str = "llm.chat";
const MAX_STOP_SEQUENCES: usize = 8;
const MAX_TEMPERATURE_MILLIS: u32 = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheControl {
    Ephemeral,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemBlock {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,
}

impl SystemBlock {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            cache_control: None,
        }
    }
    pub fn ephemeral(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            cache_control: Some(CacheControl::Ephemeral),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
    Tool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    ToolUse {
        id: String,
        name: String,
        input: Json,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thought_signature: Option<String>,
    },
    Thinking {
        thinking: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    RedactedThinking {
        data: String,
    },
    FileRef {
        path: String,
        media_type: String,
    },
}

impl ContentBlock {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            cache_control: None,
        }
    }
    pub fn file_ref(path: impl Into<String>, media_type: impl Into<String>) -> Self {
        Self::FileRef {
            path: path.into(),
            media_type: media_type.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentBlock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_error: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Message {
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: vec![ContentBlock::text(text)],
            tool_call_id: None,
            is_error: false,
        }
    }
    pub fn user_blocks(content: Vec<ContentBlock>) -> Self {
        Self {
            role: Role::User,
            content,
            tool_call_id: None,
            is_error: false,
        }
    }
    pub fn assistant(content: Vec<ContentBlock>) -> Self {
        Self {
            role: Role::Assistant,
            content,
            tool_call_id: None,
            is_error: false,
        }
    }
    pub fn tool_result(
        tool_call_id: impl Into<String>,
        content: Vec<ContentBlock>,
        is_error: bool,
    ) -> Self {
        Self {
            role: Role::Tool,
            content,
            tool_call_id: Some(tool_call_id.into()),
            is_error,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub parameters: Json,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ToolChoice {
    Mode(ToolChoiceMode),
    Tool { tool: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolChoiceMode {
    Auto,
    None,
    Required,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ResponseFormat {
    JsonObject,
    JsonSchema {
        name: String,
        schema: Json,
        strict: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ThinkingConfig {
    Disabled,
    Enabled { budget_tokens: u32 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatConfig {
    pub model: String,
    #[serde(default)]
    pub system: Vec<SystemBlock>,
    #[serde(default)]
    pub tools: Vec<ToolDef>,
    #[serde(default)]
    pub tool_choice: Option<ToolChoice>,
    #[serde(default)]
    pub response_format: Option<ResponseFormat>,
    #[serde(default)]
    pub thinking: Option<ThinkingConfig>,
    #[serde(default)]
    pub temperature_millis: Option<u32>,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub stop_sequences: Vec<String>,
    /// Maximum LLM turns per user turn (default 8; must be >= 1).
    pub max_turns: u32,
    /// Maximum messages retained in history after pruning (default 64; 0 = unlimited).
    pub max_history_messages: usize,
    /// Optional logical-time timeout (microseconds) for an in-flight LLM call.
    pub llm_timeout_us: u64,
    /// Optional logical-time timeout (microseconds) for pending external tool actions.
    pub tool_timeout_us: u64,
    /// Opt-in trimming of repeated and superseded tool results in the requests
    /// [`AgentLoop`] stages. `None` (the default) leaves requests unchanged.
    #[cfg(feature = "trim")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trim: Option<ToolResultTrim>,
}

impl ChatConfig {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            system: Vec::new(),
            tools: Vec::new(),
            tool_choice: None,
            response_format: None,
            thinking: None,
            temperature_millis: None,
            max_output_tokens: None,
            stop_sequences: Vec::new(),
            max_turns: 8,
            max_history_messages: 64,
            llm_timeout_us: 0,
            tool_timeout_us: 0,
            #[cfg(feature = "trim")]
            trim: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub input: Json,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatReply {
    pub request_id: String,
    pub text: String,
    pub content: Vec<ContentBlock>,
    pub tool_calls: Vec<ToolCall>,
    pub stop_reason: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

/// Convert a deterministic integer-only JSON value into a canonical CBOR profile value.
pub fn json_to_cbor(value: &Json) -> Result<Cbor, HostError> {
    match value {
        Json::Null => Ok(Cbor::Null),
        Json::Bool(b) => Ok(Cbor::Bool(*b)),
        Json::String(s) => Ok(Cbor::Text(s.clone())),
        Json::Number(n) => {
            if let Some(u) = n.as_u64() {
                Ok(Cbor::Integer(u.into()))
            } else if let Some(i) = n.as_i64() {
                Ok(Cbor::Integer(i.into()))
            } else {
                Err(HostError::Encoding("float forbidden in profile-map".into()))
            }
        }
        Json::Array(items) => Ok(Cbor::Array(
            items
                .iter()
                .map(json_to_cbor)
                .collect::<Result<Vec<_>, _>>()?,
        )),
        Json::Object(map) => Ok(Cbor::Map(
            map.iter()
                .map(|(k, v)| Ok((Cbor::Text(k.clone()), json_to_cbor(v)?)))
                .collect::<Result<Vec<_>, HostError>>()?,
        )),
    }
}

/// Convert a canonical CBOR profile value into a JSON value.
pub fn cbor_to_json(value: &Cbor) -> Result<Json, HostError> {
    match value {
        Cbor::Null => Ok(Json::Null),
        Cbor::Bool(b) => Ok(Json::Bool(*b)),
        Cbor::Text(s) => Ok(Json::String(s.clone())),
        Cbor::Integer(n) => {
            let v = i128::from(*n);
            if let Ok(u) = u64::try_from(v) {
                Ok(json!(u))
            } else if let Ok(i) = i64::try_from(v) {
                Ok(json!(i))
            } else {
                Err(HostError::Encoding("integer out of range".into()))
            }
        }
        Cbor::Array(items) => Ok(Json::Array(
            items
                .iter()
                .map(cbor_to_json)
                .collect::<Result<Vec<_>, _>>()?,
        )),
        Cbor::Map(entries) => {
            let mut map = Map::new();
            for (k, v) in entries {
                let Cbor::Text(key) = k else {
                    return Err(HostError::Encoding("non-text map key".into()));
                };
                map.insert(key.clone(), cbor_to_json(v)?);
            }
            Ok(Json::Object(map))
        }
        _ => Err(HostError::Encoding("non-profile cbor value".into())),
    }
}

/// Convert a JSON object into a profile-map suitable for `LlmRequest.input`.
pub fn json_object_to_profile_map(obj: &Json) -> Result<BTreeMap<String, Cbor>, HostError> {
    let Some(map) = obj.as_object() else {
        return Err(HostError::InvalidArgument);
    };
    let mut out = BTreeMap::new();
    for (k, v) in map {
        out.insert(k.clone(), json_to_cbor(v)?);
    }
    Ok(out)
}

/// Validate config + messages against the ADR-0055 `llm.chat` gateway contract
/// and build an ABI `LlmRequest` with `capability = "llm.chat"`.
pub fn build_request(
    id: impl Into<String>,
    correlation_id: impl Into<String>,
    config: &ChatConfig,
    messages: &[Message],
) -> Result<LlmRequest, HostError> {
    if config.model.is_empty()
        || messages.is_empty()
        || messages.iter().any(|m| m.content.is_empty())
    {
        return Err(HostError::InvalidArgument);
    }
    if config.max_output_tokens == Some(0)
        || config
            .temperature_millis
            .is_some_and(|t| t > MAX_TEMPERATURE_MILLIS)
        || config.stop_sequences.len() > MAX_STOP_SEQUENCES
        || config.stop_sequences.iter().any(|s| s.is_empty())
    {
        return Err(HostError::InvalidArgument);
    }
    if let Some(choice) = &config.tool_choice {
        if config.tools.is_empty() {
            return Err(HostError::InvalidArgument);
        }
        if let ToolChoice::Tool { tool } = choice
            && !config.tools.iter().any(|t| t.name == *tool)
        {
            return Err(HostError::InvalidArgument);
        }
    }
    if let Some(ThinkingConfig::Enabled { budget_tokens }) = config.thinking
        && (budget_tokens == 0
            || config
                .max_output_tokens
                .is_some_and(|max_out| budget_tokens >= max_out))
    {
        return Err(HostError::InvalidArgument);
    }
    let mut input = Map::new();
    if !config.system.is_empty() {
        let blocks: Vec<Json> = config
            .system
            .iter()
            .map(|b| {
                let mut m = json!({"type": "text", "text": b.text});
                if let Some(CacheControl::Ephemeral) = b.cache_control {
                    m["cache_control"] = json!("ephemeral");
                }
                m
            })
            .collect();
        input.insert("system".into(), Json::Array(blocks));
    }
    let msgs = serde_json::to_value(messages).map_err(|e| HostError::Encoding(e.to_string()))?;
    input.insert("messages".into(), msgs);
    if !config.tools.is_empty() {
        let tools =
            serde_json::to_value(&config.tools).map_err(|e| HostError::Encoding(e.to_string()))?;
        input.insert("tools".into(), tools);
    }
    if let Some(choice) = &config.tool_choice {
        let v = serde_json::to_value(choice).map_err(|e| HostError::Encoding(e.to_string()))?;
        input.insert("tool_choice".into(), v);
    }
    if let Some(fmt) = &config.response_format {
        let v = serde_json::to_value(fmt).map_err(|e| HostError::Encoding(e.to_string()))?;
        input.insert("response_format".into(), v);
    }
    if let Some(thinking) = &config.thinking {
        let v = serde_json::to_value(thinking).map_err(|e| HostError::Encoding(e.to_string()))?;
        input.insert("thinking".into(), v);
    }
    if let Some(temp) = config.temperature_millis {
        input.insert("temperature_millis".into(), json!(temp));
    }
    if let Some(max_out) = config.max_output_tokens {
        input.insert("max_output_tokens".into(), json!(max_out));
    }
    if !config.stop_sequences.is_empty() {
        input.insert("stop_sequences".into(), json!(config.stop_sequences));
    }
    Ok(LlmRequest {
        id: id.into(),
        correlation_id: correlation_id.into(),
        capability: CAPABILITY.into(),
        model: config.model.clone(),
        input: json_object_to_profile_map(&Json::Object(input))?,
    })
}

/// Outcome of parsing an `llm.reply` event payload.
#[derive(Clone, Debug, PartialEq)]
pub enum ReplyEvent {
    Succeeded(ChatReply),
    Failed {
        request_id: String,
        code: String,
        message: String,
    },
}

/// Parse and validate an `llm.reply` [`Event`] into a typed [`ReplyEvent`].
pub fn parse_reply_event(event: &Event) -> Result<ReplyEvent, HostError> {
    if event.kind != "llm.reply" {
        return Err(HostError::InvalidArgument);
    }
    let request_id = event
        .payload
        .get("request_id")
        .and_then(Cbor::as_text)
        .ok_or(HostError::InvalidArgument)?
        .to_owned();
    let status = event
        .payload
        .get("status")
        .and_then(Cbor::as_text)
        .ok_or(HostError::InvalidArgument)?;
    match status {
        "failed" => {
            let err = event
                .payload
                .get("error")
                .map(cbor_to_json)
                .transpose()?
                .unwrap_or_else(|| json!({}));
            Ok(ReplyEvent::Failed {
                request_id,
                code: err["code"].as_str().unwrap_or("unknown").to_owned(),
                message: err["message"].as_str().unwrap_or("llm failed").to_owned(),
            })
        }
        "succeeded" => {
            let output_cbor = event
                .payload
                .get("output")
                .ok_or(HostError::InvalidArgument)?;
            let out = cbor_to_json(output_cbor)?;
            if !out.is_object() {
                return Err(HostError::InvalidArgument);
            }
            let text = out["text"].as_str().unwrap_or("").to_owned();
            let mut content: Vec<ContentBlock> = match out.get("content") {
                Some(v) => serde_json::from_value(v.clone())
                    .map_err(|e| HostError::Encoding(e.to_string()))?,
                None => Vec::new(),
            };
            if content
                .iter()
                .any(|b| matches!(b, ContentBlock::FileRef { .. }))
            {
                return Err(HostError::InvalidArgument);
            }
            let tool_calls: Vec<ToolCall> = match out.get("tool_calls") {
                Some(v) => serde_json::from_value(v.clone())
                    .map_err(|e| HostError::Encoding(e.to_string()))?,
                None => Vec::new(),
            };
            let mut seen_call_ids = BTreeSet::new();
            for call in &tool_calls {
                if call.id.is_empty()
                    || call.id.len() > 128
                    || call.name.is_empty()
                    || call.name.len() > 64
                    || !call.input.is_object()
                    || !seen_call_ids.insert(call.id.as_str())
                {
                    return Err(HostError::InvalidArgument);
                }
            }
            // Keep assistant content blocks strictly synchronized with tool_calls so
            // multi-turn history never contains dangling or unpaired ToolUse blocks.
            let mut content_tool_ids = BTreeSet::new();
            for block in &content {
                if let ContentBlock::ToolUse { id, .. } = block
                    && (!seen_call_ids.contains(id.as_str())
                        || !content_tool_ids.insert(id.clone()))
                {
                    return Err(HostError::InvalidArgument);
                }
            }
            if content.is_empty() && !text.is_empty() {
                content.push(ContentBlock::text(text.clone()));
            }
            for call in &tool_calls {
                if !content_tool_ids.contains(&call.id) {
                    content.push(ContentBlock::ToolUse {
                        id: call.id.clone(),
                        name: call.name.clone(),
                        input: call.input.clone(),
                        thought_signature: None,
                    });
                }
            }
            let stop_reason = out["stop_reason"].as_str().unwrap_or("end_turn").to_owned();
            let input_tokens = out["input_tokens"].as_u64().unwrap_or(0);
            let output_tokens = out["output_tokens"].as_u64().unwrap_or(0);
            Ok(ReplyEvent::Succeeded(ChatReply {
                request_id,
                text,
                content,
                tool_calls,
                stop_reason,
                input_tokens,
                output_tokens,
                cached_tokens: out["cached_tokens"].as_u64(),
                cache_write_tokens: out["cache_write_tokens"].as_u64(),
                reasoning_tokens: out["reasoning_tokens"].as_u64(),
            }))
        }
        _ => Err(HostError::InvalidArgument),
    }
}

mod loop_state;
#[cfg(feature = "trim")]
mod trim;
pub use loop_state::{AgentLoop, LoopOutcome, ToolDispatch};
#[cfg(feature = "trim")]
pub use trim::ToolResultTrim;
