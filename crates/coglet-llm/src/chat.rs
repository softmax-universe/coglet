//! Canonical `llm.chat` request validation, multimodal `/data/` media resolution,
//! and credential-reflection scrubbing (ADR-0055).
//!
//! All values crossing the Wasm ABI use deterministic integer-only `profile-map`
//! encoding (no IEEE floats). Media bytes stay outside the WAL and are resolved
//! only through an explicit host-supplied [`MediaResolver`].
use crate::Result;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub const MAX_MESSAGES: usize = 256;
pub const MAX_CONTENT_BLOCKS: usize = 64;
pub const MAX_TOOLS: usize = 64;
pub const MAX_STOP_SEQUENCES: usize = 8;
pub const MAX_SCHEMA_DEPTH: usize = 16;
pub const MAX_TEMPERATURE_MILLIS: u32 = 2000;
pub const ALLOWED_MEDIA_TYPES: [&str; 5] = [
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "application/pdf",
];

/// Host-only resolver for canonical `/data/...` multimodal `file_ref` blocks.
/// Implementations MUST read only from the coglet's committed `/data/` snapshot
/// and MUST enforce `max_bytes`; never open arbitrary host filesystem paths.
pub trait MediaResolver: Send {
    fn resolve(
        &mut self,
        coglet: &str,
        path: &str,
        media_type: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>>;
}

/// Fail-closed default resolver: refuses all `file_ref` blocks unless the host
/// explicitly supplies a snapshot-backed resolver.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoMediaResolver;

impl MediaResolver for NoMediaResolver {
    fn resolve(&mut self, _: &str, _: &str, _: &str, _: usize) -> Result<Vec<u8>> {
        Err("media resolver not configured".into())
    }
}

/// Snapshot-backed resolver for committed `/data/...` files keyed by coglet ID.
#[derive(Clone, Debug, Default)]
pub struct SnapshotMediaResolver {
    files: BTreeMap<(String, String), Vec<u8>>,
}

impl SnapshotMediaResolver {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn insert(&mut self, coglet: impl Into<String>, path: impl Into<String>, bytes: Vec<u8>) {
        self.files.insert((coglet.into(), path.into()), bytes);
    }
}

impl MediaResolver for SnapshotMediaResolver {
    fn resolve(
        &mut self,
        coglet: &str,
        path: &str,
        media_type: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>> {
        validate_data_path(path)?;
        validate_media_type(media_type)?;
        let bytes = self
            .files
            .get(&(coglet.to_owned(), path.to_owned()))
            .ok_or("missing media file_ref")?;
        if bytes.is_empty() || bytes.len() > max_bytes {
            return Err("media file_ref exceeds size limit".into());
        }
        Ok(bytes.clone())
    }
}

/// Validate a canonical `/data/...` virtual path (no traversal, no empty segments).
pub fn validate_data_path(path: &str) -> Result<()> {
    if !path.starts_with("/data/") || path.len() > 512 || path.contains('\0') {
        return Err("invalid media file_ref path".into());
    }
    let rest = &path["/data/".len()..];
    if rest.is_empty() || rest.ends_with('/') {
        return Err("invalid media file_ref path".into());
    }
    for segment in rest.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err("invalid media file_ref path".into());
        }
    }
    Ok(())
}

pub fn validate_media_type(media_type: &str) -> Result<()> {
    if ALLOWED_MEDIA_TYPES.contains(&media_type) {
        Ok(())
    } else {
        Err("unsupported media_type".into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheControl {
    Ephemeral,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemBlock {
    pub text: String,
    pub cache_control: Option<CacheControl>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    Tool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ContentBlock {
    Text {
        text: String,
        cache_control: Option<CacheControl>,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
        /// Optional provider-supplied thought signature bound to this function call (e.g. Gemini).
        thought_signature: Option<String>,
    },
    Thinking {
        thinking: String,
        signature: Option<String>,
    },
    RedactedThinking {
        data: String,
    },
    FileRef {
        path: String,
        media_type: String,
        /// Populated only by the trusted host via `MediaResolver` before send.
        resolved_base64: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentBlock>,
    pub tool_call_id: Option<String>,
    pub is_error: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    pub cache_control: Option<CacheControl>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolChoice {
    Auto,
    None,
    Required,
    Tool(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ResponseFormat {
    JsonObject,
    JsonSchema {
        name: String,
        schema: Value,
        strict: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThinkingConfig {
    Disabled,
    Enabled { budget_tokens: u32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatRequest {
    pub system: Vec<SystemBlock>,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDef>,
    pub tool_choice: Option<ToolChoice>,
    pub response_format: Option<ResponseFormat>,
    pub thinking: Option<ThinkingConfig>,
    pub temperature_millis: Option<u32>,
    pub max_output_tokens: u32,
    pub stop_sequences: Vec<String>,
}

fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

fn parse_cache_control(v: Option<&Value>) -> Result<Option<CacheControl>> {
    let Some(v) = v else {
        return Ok(None);
    };
    match v.as_str() {
        Some("ephemeral") => Ok(Some(CacheControl::Ephemeral)),
        _ => Err("invalid cache_control".into()),
    }
}

/// Validate that a JSON value uses only deterministic integer-only profile types
/// within `max_depth` (rejecting floats and excessive nesting).
pub fn validate_profile_value(value: &Value, depth: usize, max_depth: usize) -> Result<()> {
    if depth > max_depth {
        return Err("nesting too deep".into());
    }
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => Ok(()),
        Value::Number(n) => {
            if n.as_i64().is_some() || n.as_u64().is_some() {
                Ok(())
            } else {
                Err("non-profile number".into())
            }
        }
        Value::Array(items) => {
            for item in items {
                validate_profile_value(item, depth + 1, max_depth)?;
            }
            Ok(())
        }
        Value::Object(map) => {
            for v in map.values() {
                validate_profile_value(v, depth + 1, max_depth)?;
            }
            Ok(())
        }
    }
}

fn parse_system(value: &Value) -> Result<Vec<SystemBlock>> {
    if let Some(text) = value.as_str() {
        return Ok(vec![SystemBlock {
            text: text.to_owned(),
            cache_control: None,
        }]);
    }
    let arr = value.as_array().ok_or("invalid system")?;
    if arr.is_empty() || arr.len() > MAX_CONTENT_BLOCKS {
        return Err("invalid system blocks".into());
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item.as_object().ok_or("invalid system block")?;
        for k in obj.keys() {
            if !matches!(k.as_str(), "type" | "text" | "cache_control") {
                return Err("unknown system block field".into());
            }
        }
        if obj.get("type").and_then(Value::as_str) != Some("text") {
            return Err("invalid system block type".into());
        }
        let text = obj
            .get("text")
            .and_then(Value::as_str)
            .ok_or("missing system block text")?;
        out.push(SystemBlock {
            text: text.to_owned(),
            cache_control: parse_cache_control(obj.get("cache_control"))?,
        });
    }
    Ok(out)
}

fn parse_block(role: Role, value: &Value) -> Result<ContentBlock> {
    let obj = value.as_object().ok_or("invalid content block")?;
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or("missing content block type")?;
    match kind {
        "text" => {
            for k in obj.keys() {
                if !matches!(k.as_str(), "type" | "text" | "cache_control") {
                    return Err("unknown text block field".into());
                }
            }
            let text = obj
                .get("text")
                .and_then(Value::as_str)
                .ok_or("missing text")?;
            Ok(ContentBlock::Text {
                text: text.to_owned(),
                cache_control: parse_cache_control(obj.get("cache_control"))?,
            })
        }
        "tool_use" => {
            if role != Role::Assistant {
                return Err("tool_use allowed only in assistant messages".into());
            }
            for k in obj.keys() {
                if !matches!(
                    k.as_str(),
                    "type" | "id" | "name" | "input" | "thought_signature"
                ) {
                    return Err("unknown tool_use field".into());
                }
            }
            let id = obj
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty() && s.len() <= 128)
                .ok_or("invalid tool_use id")?;
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| valid_tool_name(s))
                .ok_or("invalid tool_use name")?;
            let input = obj.get("input").ok_or("missing tool_use input")?;
            if !input.is_object() {
                return Err("tool_use input must be object".into());
            }
            validate_profile_value(input, 0, MAX_SCHEMA_DEPTH)?;
            let thought_signature = match obj.get("thought_signature") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or("invalid tool_use thought_signature")?
                        .to_owned(),
                ),
            };
            Ok(ContentBlock::ToolUse {
                id: id.to_owned(),
                name: name.to_owned(),
                input: input.clone(),
                thought_signature,
            })
        }
        "thinking" => {
            if role != Role::Assistant {
                return Err("thinking allowed only in assistant messages".into());
            }
            for k in obj.keys() {
                if !matches!(k.as_str(), "type" | "thinking" | "signature") {
                    return Err("unknown thinking field".into());
                }
            }
            let thinking = obj
                .get("thinking")
                .and_then(Value::as_str)
                .ok_or("missing thinking text")?;
            let signature = match obj.get("signature") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or("invalid thinking signature")?
                        .to_owned(),
                ),
            };
            Ok(ContentBlock::Thinking {
                thinking: thinking.to_owned(),
                signature,
            })
        }
        "redacted_thinking" => {
            if role != Role::Assistant {
                return Err("redacted_thinking allowed only in assistant messages".into());
            }
            for k in obj.keys() {
                if !matches!(k.as_str(), "type" | "data") {
                    return Err("unknown redacted_thinking field".into());
                }
            }
            let data = obj
                .get("data")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or("missing redacted_thinking data")?;
            Ok(ContentBlock::RedactedThinking {
                data: data.to_owned(),
            })
        }
        "file_ref" => {
            if role == Role::Assistant {
                return Err("file_ref not allowed in assistant messages".into());
            }
            for k in obj.keys() {
                if !matches!(k.as_str(), "type" | "path" | "media_type") {
                    return Err("unknown file_ref field".into());
                }
            }
            let path = obj
                .get("path")
                .and_then(Value::as_str)
                .ok_or("missing file_ref path")?;
            let media_type = obj
                .get("media_type")
                .and_then(Value::as_str)
                .ok_or("missing file_ref media_type")?;
            validate_data_path(path)?;
            validate_media_type(media_type)?;
            Ok(ContentBlock::FileRef {
                path: path.to_owned(),
                media_type: media_type.to_owned(),
                resolved_base64: None,
            })
        }
        _ => Err("unsupported content block type".into()),
    }
}

fn parse_message(value: &Value) -> Result<Message> {
    let obj = value.as_object().ok_or("invalid message")?;
    for k in obj.keys() {
        if !matches!(k.as_str(), "role" | "content" | "tool_call_id" | "is_error") {
            return Err("unknown message field".into());
        }
    }
    let role = match obj.get("role").and_then(Value::as_str) {
        Some("user") => Role::User,
        Some("assistant") => Role::Assistant,
        Some("tool") => Role::Tool,
        _ => return Err("invalid message role".into()),
    };
    let tool_call_id = match obj.get("tool_call_id") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .filter(|s| !s.is_empty() && s.len() <= 128)
                .ok_or("invalid tool_call_id")?
                .to_owned(),
        ),
    };
    let is_error = match obj.get("is_error") {
        None => false,
        Some(v) => v.as_bool().ok_or("invalid is_error")?,
    };
    if role == Role::Tool {
        if tool_call_id.is_none() {
            return Err("tool message requires tool_call_id".into());
        }
    } else if tool_call_id.is_some() || obj.contains_key("is_error") {
        return Err("tool fields allowed only on tool messages".into());
    }
    let raw_content = obj.get("content").ok_or("missing message content")?;
    let content = if let Some(text) = raw_content.as_str() {
        vec![ContentBlock::Text {
            text: text.to_owned(),
            cache_control: None,
        }]
    } else if let Some(arr) = raw_content.as_array() {
        if arr.is_empty() || arr.len() > MAX_CONTENT_BLOCKS {
            return Err("invalid content block count".into());
        }
        arr.iter()
            .map(|b| parse_block(role, b))
            .collect::<Result<Vec<_>>>()?
    } else {
        return Err("invalid message content".into());
    };
    Ok(Message {
        role,
        content,
        tool_call_id,
        is_error,
    })
}

fn parse_tools(value: &Value) -> Result<Vec<ToolDef>> {
    let arr = value.as_array().ok_or("invalid tools")?;
    if arr.len() > MAX_TOOLS {
        return Err("too many tools".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item.as_object().ok_or("invalid tool")?;
        for k in obj.keys() {
            if !matches!(
                k.as_str(),
                "name" | "description" | "parameters" | "cache_control"
            ) {
                return Err("unknown tool field".into());
            }
        }
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| valid_tool_name(s))
            .ok_or("invalid tool name")?;
        if !seen.insert(name.to_owned()) {
            return Err("duplicate tool name".into());
        }
        let description = obj
            .get("description")
            .and_then(Value::as_str)
            .ok_or("missing tool description")?;
        let parameters = obj.get("parameters").ok_or("missing tool parameters")?;
        if !parameters.is_object() {
            return Err("tool parameters must be object".into());
        }
        validate_profile_value(parameters, 0, MAX_SCHEMA_DEPTH)?;
        out.push(ToolDef {
            name: name.to_owned(),
            description: description.to_owned(),
            parameters: parameters.clone(),
            cache_control: parse_cache_control(obj.get("cache_control"))?,
        });
    }
    Ok(out)
}

fn parse_tool_choice(value: &Value, tools: &[ToolDef]) -> Result<ToolChoice> {
    if tools.is_empty() {
        return Err("tool_choice requires non-empty tools".into());
    }
    if let Some(s) = value.as_str() {
        return match s {
            "auto" => Ok(ToolChoice::Auto),
            "none" => Ok(ToolChoice::None),
            "required" => Ok(ToolChoice::Required),
            _ => Err("invalid tool_choice".into()),
        };
    }
    let obj = value.as_object().ok_or("invalid tool_choice")?;
    if obj.len() != 1 {
        return Err("invalid tool_choice".into());
    }
    let name = obj
        .get("tool")
        .and_then(Value::as_str)
        .filter(|s| valid_tool_name(s))
        .ok_or("invalid tool_choice tool")?;
    if !tools.iter().any(|t| t.name == name) {
        return Err("tool_choice references undeclared tool".into());
    }
    Ok(ToolChoice::Tool(name.to_owned()))
}

fn parse_response_format(value: &Value) -> Result<ResponseFormat> {
    let obj = value.as_object().ok_or("invalid response_format")?;
    match obj.get("type").and_then(Value::as_str) {
        Some("json_object") => {
            if obj.len() != 1 {
                return Err("unknown response_format field".into());
            }
            Ok(ResponseFormat::JsonObject)
        }
        Some("json_schema") => {
            for k in obj.keys() {
                if !matches!(k.as_str(), "type" | "name" | "schema" | "strict") {
                    return Err("unknown response_format field".into());
                }
            }
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| valid_tool_name(s))
                .ok_or("invalid response_format name")?;
            let schema = obj.get("schema").ok_or("missing response_format schema")?;
            if !schema.is_object() {
                return Err("response_format schema must be object".into());
            }
            validate_profile_value(schema, 0, MAX_SCHEMA_DEPTH)?;
            let strict = match obj.get("strict") {
                None => true,
                Some(v) => v.as_bool().ok_or("invalid response_format strict")?,
            };
            Ok(ResponseFormat::JsonSchema {
                name: name.to_owned(),
                schema: schema.clone(),
                strict,
            })
        }
        _ => Err("invalid response_format type".into()),
    }
}

fn parse_thinking(value: &Value, max_output_tokens: u32) -> Result<ThinkingConfig> {
    let obj = value.as_object().ok_or("invalid thinking")?;
    match obj.get("mode").and_then(Value::as_str) {
        Some("disabled") => {
            if obj.len() != 1 {
                return Err("unknown thinking field".into());
            }
            Ok(ThinkingConfig::Disabled)
        }
        Some("enabled") => {
            for k in obj.keys() {
                if !matches!(k.as_str(), "mode" | "budget_tokens") {
                    return Err("unknown thinking field".into());
                }
            }
            let budget = obj
                .get("budget_tokens")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| n > 0 && n < max_output_tokens)
                .ok_or("invalid thinking budget_tokens")?;
            Ok(ThinkingConfig::Enabled {
                budget_tokens: budget,
            })
        }
        _ => Err("invalid thinking mode".into()),
    }
}

/// Parse, validate, and size-check an `llm.chat` request input map.
/// Also resolves any `/data/...` `file_ref` blocks through `media` under the
/// cumulative `max_media_bytes` cap.
pub fn parse_and_resolve(
    coglet: &str,
    input: &Map<String, Value>,
    max_prompt_bytes: u32,
    max_output_tokens: u32,
    max_media_bytes: u32,
    media: &mut dyn MediaResolver,
) -> Result<ChatRequest> {
    for k in input.keys() {
        if !matches!(
            k.as_str(),
            "system"
                | "messages"
                | "tools"
                | "tool_choice"
                | "response_format"
                | "thinking"
                | "temperature_millis"
                | "max_output_tokens"
                | "stop_sequences"
        ) {
            return Err("unknown llm.chat input field".into());
        }
    }
    let serialized = serde_json::to_vec(input).map_err(|_| "invalid llm.chat input")?;
    if serialized.len() > max_prompt_bytes as usize {
        return Err("llm.chat input exceeds max_prompt_bytes".into());
    }
    let system = match input.get("system") {
        None => Vec::new(),
        Some(v) => parse_system(v)?,
    };
    let raw_messages = input
        .get("messages")
        .and_then(Value::as_array)
        .ok_or("missing llm.chat messages")?;
    if raw_messages.is_empty() || raw_messages.len() > MAX_MESSAGES {
        return Err("invalid llm.chat message count".into());
    }
    let mut messages = raw_messages
        .iter()
        .map(parse_message)
        .collect::<Result<Vec<_>>>()?;
    let tools = match input.get("tools") {
        None => Vec::new(),
        Some(v) => parse_tools(v)?,
    };
    let tool_choice = match input.get("tool_choice") {
        None => None,
        Some(v) => Some(parse_tool_choice(v, &tools)?),
    };
    let response_format = match input.get("response_format") {
        None => None,
        Some(v) => Some(parse_response_format(v)?),
    };
    let effective_max_output = match input.get("max_output_tokens") {
        None => max_output_tokens,
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n > 0 && n <= max_output_tokens)
            .ok_or("invalid max_output_tokens")?,
    };
    let thinking = match input.get("thinking") {
        None => None,
        Some(v) => Some(parse_thinking(v, effective_max_output)?),
    };
    let temperature_millis = match input.get("temperature_millis") {
        None => None,
        Some(v) => Some(
            v.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| n <= MAX_TEMPERATURE_MILLIS)
                .ok_or("invalid temperature_millis")?,
        ),
    };
    let stop_sequences = match input.get("stop_sequences") {
        None => Vec::new(),
        Some(v) => {
            let arr = v.as_array().ok_or("invalid stop_sequences")?;
            if arr.len() > MAX_STOP_SEQUENCES {
                return Err("too many stop_sequences".into());
            }
            arr.iter()
                .map(|s| {
                    s.as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 128)
                        .map(str::to_owned)
                        .ok_or_else(|| "invalid stop sequence".into())
                })
                .collect::<Result<Vec<_>>>()?
        }
    };

    // Resolve any `/data/...` file_ref blocks via host-supplied MediaResolver.
    let mut media_used: usize = 0;
    let media_cap = max_media_bytes as usize;
    for msg in &mut messages {
        for block in &mut msg.content {
            if let ContentBlock::FileRef {
                path,
                media_type,
                resolved_base64,
            } = block
            {
                let remaining = media_cap.saturating_sub(media_used);
                if remaining == 0 {
                    return Err("media file_ref budget exhausted".into());
                }
                let bytes = media.resolve(coglet, path, media_type, remaining)?;
                if bytes.is_empty() || bytes.len() > remaining {
                    return Err("media file_ref exceeds size limit".into());
                }
                media_used = media_used.saturating_add(bytes.len());
                *resolved_base64 = Some(base64_encode(&bytes));
            }
        }
    }

    Ok(ChatRequest {
        system,
        messages,
        tools,
        tool_choice,
        response_format,
        thinking,
        temperature_millis,
        max_output_tokens: effective_max_output,
        stop_sequences,
    })
}

/// Recursively scan every string key and value inside a JSON payload for a
/// reflected provider credential.
pub fn contains_secret(value: &Value, secret: &str) -> bool {
    if secret.is_empty() {
        return false;
    }
    match value {
        Value::String(s) => s.contains(secret),
        Value::Array(items) => items.iter().any(|v| contains_secret(v, secret)),
        Value::Object(map) => map
            .iter()
            .any(|(k, v)| k.contains(secret) || contains_secret(v, secret)),
        _ => false,
    }
}

/// Zero-dependency RFC 4648 standard base64 encoder.
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map_or(0, u32::from);
        let b2 = chunk.get(2).copied().map_or(0, u32::from);
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
