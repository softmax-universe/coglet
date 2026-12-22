//! Provider request encoders for `llm.complete` and `llm.chat` across OpenAI,
//! OpenRouter, Anthropic, and Google Gemini (ADR-0055).
use super::{Api, HttpConfig};
use crate::{
    Result,
    chat::{
        CacheControl, ChatRequest, ContentBlock, MediaResolver, ResponseFormat, Role,
        ThinkingConfig, ToolChoice, parse_and_resolve,
    },
};
use serde_json::{Map, Value, json};

pub(crate) fn build_request_body(
    config: &HttpConfig,
    coglet: &str,
    capability: &str,
    input: &Map<String, Value>,
    media: &mut dyn MediaResolver,
) -> Result<Value> {
    match capability {
        "llm.complete" => {
            build_complete_body(config, input).ok_or_else(|| "invalid llm.complete input".into())
        }
        "llm.chat" => {
            let req = parse_and_resolve(
                coglet,
                input,
                config.max_prompt_bytes,
                config.max_output_tokens,
                config.chat.max_media_bytes,
                media,
            )?;
            match config.api {
                Api::OpenAi => encode_openai_chat(config, &req, false),
                Api::OpenRouter => encode_openai_chat(config, &req, true),
                Api::Anthropic => encode_anthropic_chat(config, &req),
                Api::Gemini => encode_gemini_chat(&req),
            }
        }
        _ => Err("unsupported llm capability".into()),
    }
}

pub(crate) fn build_complete_body(
    config: &HttpConfig,
    input: &Map<String, Value>,
) -> Option<Value> {
    let (system, user) = match input.len() {
        1 => (None, input.get("prompt")?.as_str()?),
        2 => (
            Some(input.get("system")?.as_str()?),
            input.get("user")?.as_str()?,
        ),
        _ => return None,
    };
    if system.map_or(0, str::len).saturating_add(user.len()) > config.max_prompt_bytes as usize {
        return None;
    }
    match config.api {
        Api::OpenAi | Api::OpenRouter => {
            let mut messages = vec![];
            if let Some(system) = system {
                messages.push(json!({"role":"system","content":system}));
            }
            messages.push(json!({"role":"user","content":user}));
            let mut body = json!({
                "model": config.model,
                "messages": messages,
                "stream": false,
                "max_completion_tokens": config.max_output_tokens
            });
            // Fast concierge tier is non-reasoning; the slow gpt-5.4 planner keeps
            // its default reasoning behavior.
            let nano =
                config.model.starts_with("gpt-5.4-nano") || config.model.contains("/gpt-5.4-nano");
            if nano {
                body["reasoning_effort"] = json!("none");
            }
            Some(body)
        }
        Api::Anthropic => {
            let mut body = json!({
                "model": config.model,
                "messages": [{"role":"user","content":user}],
                "stream": false,
                "max_tokens": config.max_output_tokens
            });
            if let Some(system) = system {
                body["system"] = json!(system);
            }
            Some(body)
        }
        Api::Gemini => {
            let mut body = json!({
                "contents": [{"role":"user","parts":[{"text":user}]}],
                "generationConfig": {"maxOutputTokens": config.max_output_tokens}
            });
            if let Some(system) = system {
                body["systemInstruction"] = json!({"parts":[{"text":system}]});
            }
            Some(body)
        }
    }
}

fn cache_control_json(cc: Option<CacheControl>) -> Option<Value> {
    cc.map(|CacheControl::Ephemeral| json!({"type": "ephemeral"}))
}

fn encode_openai_chat(config: &HttpConfig, req: &ChatRequest, openrouter: bool) -> Result<Value> {
    let mut messages = Vec::new();
    if !req.system.is_empty() {
        if openrouter && req.system.iter().any(|b| b.cache_control.is_some()) {
            let parts: Vec<Value> = req
                .system
                .iter()
                .map(|b| {
                    let mut p = json!({"type": "text", "text": b.text});
                    if let Some(cc) = cache_control_json(b.cache_control) {
                        p["cache_control"] = cc;
                    }
                    p
                })
                .collect();
            messages.push(json!({"role": "system", "content": parts}));
        } else {
            let joined: String = req
                .system
                .iter()
                .map(|b| b.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            messages.push(json!({"role": "system", "content": joined}));
        }
    }
    for msg in &req.messages {
        match msg.role {
            Role::User => {
                let simple = msg.content.len() == 1
                    && matches!(
                        &msg.content[0],
                        ContentBlock::Text {
                            cache_control: None,
                            ..
                        }
                    );
                if simple {
                    if let ContentBlock::Text { text, .. } = &msg.content[0] {
                        messages.push(json!({"role": "user", "content": text}));
                    }
                } else {
                    let mut parts = Vec::new();
                    for b in &msg.content {
                        match b {
                            ContentBlock::Text {
                                text,
                                cache_control,
                            } => {
                                let mut p = json!({"type": "text", "text": text});
                                if openrouter && let Some(cc) = cache_control_json(*cache_control) {
                                    p["cache_control"] = cc;
                                }
                                parts.push(p);
                            }
                            ContentBlock::FileRef {
                                media_type,
                                resolved_base64: Some(b64),
                                ..
                            } => {
                                if media_type == "application/pdf" {
                                    return Err(
                                        "pdf file_ref unsupported for openai image_url".into()
                                    );
                                }
                                parts.push(json!({
                                    "type": "image_url",
                                    "image_url": {"url": format!("data:{media_type};base64,{b64}")}
                                }));
                            }
                            _ => {}
                        }
                    }
                    messages.push(json!({"role": "user", "content": parts}));
                }
            }
            Role::Assistant => {
                let mut text = String::new();
                let mut tool_calls = Vec::new();
                let mut reasoning_details = Vec::new();
                for block in &msg.content {
                    match block {
                        ContentBlock::Text { text: t, .. } => text.push_str(t),
                        ContentBlock::ToolUse {
                            id, name, input, ..
                        } => {
                            let args = serde_json::to_string(input).unwrap_or_else(|_| "{}".into());
                            tool_calls.push(json!({
                                "id": id,
                                "type": "function",
                                "function": {"name": name, "arguments": args}
                            }));
                        }
                        ContentBlock::Thinking {
                            thinking,
                            signature,
                        } if openrouter => {
                            let mut item = json!({"type": "reasoning.text", "text": thinking});
                            if let Some(sig) = signature {
                                item["signature"] = json!(sig);
                            }
                            reasoning_details.push(item);
                        }
                        ContentBlock::RedactedThinking { data } if openrouter => {
                            reasoning_details.push(json!({
                                "type": "reasoning.encrypted",
                                "data": data
                            }));
                        }
                        _ => {}
                    }
                }
                let mut obj = json!({"role": "assistant"});
                obj["content"] = if text.is_empty() && !tool_calls.is_empty() {
                    Value::Null
                } else {
                    json!(text)
                };
                if !tool_calls.is_empty() {
                    obj["tool_calls"] = Value::Array(tool_calls);
                }
                if openrouter && !reasoning_details.is_empty() {
                    obj["reasoning_details"] = Value::Array(reasoning_details);
                }
                messages.push(obj);
            }
            Role::Tool => {
                if msg
                    .content
                    .iter()
                    .any(|b| matches!(b, ContentBlock::FileRef { .. }))
                {
                    return Err("file_ref in tool message unsupported for provider".into());
                }
                let text: String = msg
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::Text { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": msg.tool_call_id.as_deref().unwrap_or(""),
                    "content": text
                }));
            }
        }
    }
    let mut body = json!({
        "model": config.model,
        "messages": messages,
        "stream": false,
        "max_completion_tokens": req.max_output_tokens
    });
    if !req.tools.is_empty() {
        let tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| {
                let mut obj = json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters
                    }
                });
                if openrouter && let Some(cc) = cache_control_json(t.cache_control) {
                    obj["cache_control"] = cc;
                }
                obj
            })
            .collect();
        body["tools"] = Value::Array(tools);
    }
    if let Some(choice) = &req.tool_choice {
        body["tool_choice"] = match choice {
            ToolChoice::Auto => json!("auto"),
            ToolChoice::None => json!("none"),
            ToolChoice::Required => json!("required"),
            ToolChoice::Tool(name) => json!({"type": "function", "function": {"name": name}}),
        };
    }
    if let Some(fmt) = &req.response_format {
        body["response_format"] = match fmt {
            ResponseFormat::JsonObject => json!({"type": "json_object"}),
            ResponseFormat::JsonSchema {
                name,
                schema,
                strict,
            } => json!({
                "type": "json_schema",
                "json_schema": {"name": name, "schema": schema, "strict": strict}
            }),
        };
    }
    if let Some(temp) = req.temperature_millis {
        body["temperature"] = json!(f64::from(temp) / 1000.0);
    }
    if !req.stop_sequences.is_empty() {
        body["stop"] = json!(req.stop_sequences);
    }
    if openrouter && let Some(thinking) = req.thinking {
        match thinking {
            ThinkingConfig::Disabled => body["reasoning"] = json!({"enabled": false}),
            ThinkingConfig::Enabled { budget_tokens } => {
                body["reasoning"] = json!({"max_tokens": budget_tokens});
            }
        }
    }
    Ok(body)
}

fn encode_anthropic_chat(config: &HttpConfig, req: &ChatRequest) -> Result<Value> {
    let mut messages: Vec<Value> = Vec::new();
    let mut idx = 0;
    while idx < req.messages.len() {
        let msg = &req.messages[idx];
        match msg.role {
            Role::Tool => {
                // Anthropic requires consecutive tool_result blocks in a single user turn.
                let mut blocks = Vec::new();
                while idx < req.messages.len() && req.messages[idx].role == Role::Tool {
                    let tool_msg = &req.messages[idx];
                    let content_blocks: Vec<Value> = tool_msg
                        .content
                        .iter()
                        .filter_map(encode_anthropic_user_block)
                        .collect();
                    let mut tr = json!({
                        "type": "tool_result",
                        "tool_use_id": tool_msg.tool_call_id.as_deref().unwrap_or(""),
                        "content": content_blocks
                    });
                    if tool_msg.is_error {
                        tr["is_error"] = json!(true);
                    }
                    blocks.push(tr);
                    idx += 1;
                }
                messages.push(json!({"role": "user", "content": blocks}));
            }
            Role::User => {
                let blocks: Vec<Value> = msg
                    .content
                    .iter()
                    .filter_map(encode_anthropic_user_block)
                    .collect();
                messages.push(json!({"role": "user", "content": blocks}));
                idx += 1;
            }
            Role::Assistant => {
                let blocks: Vec<Value> = msg
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::Text {
                            text,
                            cache_control,
                        } => {
                            let mut p = json!({"type": "text", "text": text});
                            if let Some(cc) = cache_control_json(*cache_control) {
                                p["cache_control"] = cc;
                            }
                            Some(p)
                        }
                        ContentBlock::ToolUse {
                            id, name, input, ..
                        } => Some(json!({
                            "type": "tool_use",
                            "id": id,
                            "name": name,
                            "input": input
                        })),
                        ContentBlock::Thinking {
                            thinking,
                            signature,
                        } => {
                            let mut p = json!({"type": "thinking", "thinking": thinking});
                            if let Some(sig) = signature {
                                p["signature"] = json!(sig);
                            }
                            Some(p)
                        }
                        ContentBlock::RedactedThinking { data } => Some(json!({
                            "type": "redacted_thinking",
                            "data": data
                        })),
                        ContentBlock::FileRef { .. } => None,
                    })
                    .collect();
                messages.push(json!({"role": "assistant", "content": blocks}));
                idx += 1;
            }
        }
    }
    let mut body = json!({
        "model": config.model,
        "messages": messages,
        "stream": false,
        "max_tokens": req.max_output_tokens
    });
    if !req.system.is_empty() {
        let blocks: Vec<Value> = req
            .system
            .iter()
            .map(|b| {
                let mut p = json!({"type": "text", "text": b.text});
                if let Some(cc) = cache_control_json(b.cache_control) {
                    p["cache_control"] = cc;
                }
                p
            })
            .collect();
        body["system"] = Value::Array(blocks);
    }
    if !req.tools.is_empty() {
        let tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| {
                let mut obj = json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.parameters
                });
                if let Some(cc) = cache_control_json(t.cache_control) {
                    obj["cache_control"] = cc;
                }
                obj
            })
            .collect();
        body["tools"] = Value::Array(tools);
    }
    if let Some(choice) = &req.tool_choice {
        body["tool_choice"] = match choice {
            ToolChoice::Auto => json!({"type": "auto"}),
            ToolChoice::None => json!({"type": "none"}),
            ToolChoice::Required => json!({"type": "any"}),
            ToolChoice::Tool(name) => json!({"type": "tool", "name": name}),
        };
    }
    if let Some(fmt) = &req.response_format {
        match fmt {
            ResponseFormat::JsonObject => {
                return Err("anthropic requires json_schema response_format".into());
            }
            ResponseFormat::JsonSchema { schema, .. } => {
                body["output_config"] = json!({
                    "format": {"type": "json_schema", "schema": schema}
                });
            }
        }
    }
    if let Some(thinking) = req.thinking {
        if matches!(thinking, ThinkingConfig::Enabled { .. })
            && req.temperature_millis.is_some_and(|t| t != 1000)
        {
            return Err("anthropic thinking requires default temperature".into());
        }
        body["thinking"] = match thinking {
            ThinkingConfig::Disabled => json!({"type": "disabled"}),
            ThinkingConfig::Enabled { budget_tokens } => {
                json!({"type": "enabled", "budget_tokens": budget_tokens})
            }
        };
    }
    if let Some(temp) = req.temperature_millis {
        body["temperature"] = json!(f64::from(temp) / 1000.0);
    }
    if !req.stop_sequences.is_empty() {
        body["stop_sequences"] = json!(req.stop_sequences);
    }
    Ok(body)
}

fn encode_anthropic_user_block(block: &ContentBlock) -> Option<Value> {
    match block {
        ContentBlock::Text {
            text,
            cache_control,
        } => {
            let mut p = json!({"type": "text", "text": text});
            if let Some(cc) = cache_control_json(*cache_control) {
                p["cache_control"] = cc;
            }
            Some(p)
        }
        ContentBlock::FileRef {
            media_type,
            resolved_base64: Some(b64),
            ..
        } => {
            let kind = if media_type == "application/pdf" {
                "document"
            } else {
                "image"
            };
            Some(json!({
                "type": kind,
                "source": {"type": "base64", "media_type": media_type, "data": b64}
            }))
        }
        _ => None,
    }
}

fn encode_gemini_chat(req: &ChatRequest) -> Result<Value> {
    // Scope tool-call ID -> name resolution to the immediately preceding assistant
    // turn so repeated fallback IDs (e.g. `gemini_call_1` across multiple turns)
    // never overwrite earlier turns' function names.
    let mut last_assistant_tools = std::collections::BTreeMap::new();
    let mut contents = Vec::new();
    let mut idx = 0;
    while idx < req.messages.len() {
        let msg = &req.messages[idx];
        match msg.role {
            Role::Tool => {
                let mut parts = Vec::new();
                while idx < req.messages.len() && req.messages[idx].role == Role::Tool {
                    let tool_msg = &req.messages[idx];
                    if tool_msg
                        .content
                        .iter()
                        .any(|b| matches!(b, ContentBlock::FileRef { .. }))
                    {
                        return Err("file_ref in tool message unsupported for provider".into());
                    }
                    let call_id = tool_msg.tool_call_id.as_deref().unwrap_or("");
                    let name = last_assistant_tools
                        .get(call_id)
                        .copied()
                        .unwrap_or(call_id);
                    let text: String = tool_msg
                        .content
                        .iter()
                        .filter_map(|b| match b {
                            ContentBlock::Text { text, .. } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    let mut resp = json!({"content": text});
                    if tool_msg.is_error {
                        resp["is_error"] = json!(true);
                    }
                    parts.push(json!({
                        "functionResponse": {"id": call_id, "name": name, "response": resp}
                    }));
                    idx += 1;
                }
                contents.push(json!({"role": "user", "parts": parts}));
            }
            Role::User => {
                let parts: Vec<Value> = msg
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::Text { text, .. } => Some(json!({"text": text})),
                        ContentBlock::FileRef {
                            media_type,
                            resolved_base64: Some(b64),
                            ..
                        } => Some(json!({"inlineData": {"mimeType": media_type, "data": b64}})),
                        _ => None,
                    })
                    .collect();
                contents.push(json!({"role": "user", "parts": parts}));
                idx += 1;
            }
            Role::Assistant => {
                last_assistant_tools.clear();
                let parts: Vec<Value> = msg
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::Text { text, .. } => Some(json!({"text": text})),
                        ContentBlock::Thinking {
                            thinking,
                            signature,
                        } => {
                            let mut p = json!({"thought": true, "text": thinking});
                            if let Some(sig) = signature {
                                p["thoughtSignature"] = json!(sig);
                            }
                            Some(p)
                        }
                        ContentBlock::ToolUse {
                            id,
                            name,
                            input,
                            thought_signature,
                        } => {
                            last_assistant_tools.insert(id.as_str(), name.as_str());
                            let mut p = json!({
                                "functionCall": {"id": id, "name": name, "args": input}
                            });
                            if let Some(sig) = thought_signature {
                                p["thoughtSignature"] = json!(sig);
                            }
                            Some(p)
                        }
                        _ => None,
                    })
                    .collect();
                if parts.is_empty() {
                    return Err("assistant message has no gemini-representable parts".into());
                }
                contents.push(json!({"role": "model", "parts": parts}));
                idx += 1;
            }
        }
    }
    let mut gen_cfg = json!({"maxOutputTokens": req.max_output_tokens});
    if let Some(temp) = req.temperature_millis {
        gen_cfg["temperature"] = json!(f64::from(temp) / 1000.0);
    }
    if !req.stop_sequences.is_empty() {
        gen_cfg["stopSequences"] = json!(req.stop_sequences);
    }
    if let Some(fmt) = &req.response_format {
        gen_cfg["responseMimeType"] = json!("application/json");
        if let ResponseFormat::JsonSchema { schema, .. } = fmt {
            gen_cfg["responseJsonSchema"] = schema.clone();
        }
    }
    if let Some(thinking) = req.thinking {
        gen_cfg["thinkingConfig"] = match thinking {
            ThinkingConfig::Disabled => json!({"thinkingBudget": 0}),
            ThinkingConfig::Enabled { budget_tokens } => {
                json!({"thinkingBudget": budget_tokens, "includeThoughts": true})
            }
        };
    }
    let mut body = json!({"contents": contents, "generationConfig": gen_cfg});
    if !req.system.is_empty() {
        let parts: Vec<Value> = req.system.iter().map(|b| json!({"text": b.text})).collect();
        body["systemInstruction"] = json!({"parts": parts});
    }
    if !req.tools.is_empty() {
        let decls: Vec<Value> = req
            .tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters
                })
            })
            .collect();
        body["tools"] = json!([{"functionDeclarations": decls}]);
    }
    if let Some(choice) = &req.tool_choice {
        body["toolConfig"] = match choice {
            ToolChoice::Auto => json!({"functionCallingConfig": {"mode": "AUTO"}}),
            ToolChoice::None => json!({"functionCallingConfig": {"mode": "NONE"}}),
            ToolChoice::Required => json!({"functionCallingConfig": {"mode": "ANY"}}),
            ToolChoice::Tool(name) => json!({
                "functionCallingConfig": {"mode": "ANY", "allowedFunctionNames": [name]}
            }),
        };
    }
    Ok(body)
}
