//! Provider receipt decoding, cache/thinking cost settlement, and full-payload
//! credential-reflection scrubbing for `llm.chat` (ADR-0055).
use super::{Api, HttpConfig};
use crate::{
    Completion, Result,
    chat::{MAX_SCHEMA_DEPTH, contains_secret, validate_profile_value},
};
use serde_json::{Value, json};

/// Parse an optional unsigned integer usage field fail-closed: only absent/null
/// yields `Ok(None)`; negative, float, string, or overflowing values error out.
pub(crate) fn optional_u64(v: Option<&Value>) -> Result<Option<u64>> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(other) => other
            .as_u64()
            .map(Some)
            .ok_or_else(|| "invalid provider usage".into()),
    }
}

struct UsageBreakdown {
    /// Total input tokens subject to `input_token_bound` (including cached reads/writes).
    total_input: u64,
    /// Uncached input tokens billed at `input_micro_per_token`.
    uncached_input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    reasoning: Option<u64>,
}

struct DecodedChat {
    content: Vec<Value>,
    tool_calls: Vec<Value>,
    text: String,
    stop_reason: &'static str,
    usage: UsageBreakdown,
}

fn settle_cost(config: &HttpConfig, usage: &UsageBreakdown) -> Result<i64> {
    let input_bound = config.input_token_bound();
    if usage.total_input > input_bound || usage.output > u64::from(config.max_output_tokens) {
        return Err("provider exceeded token contract".into());
    }
    let read_rate = if usage.cache_read > 0 {
        match config.api {
            Api::Anthropic => config
                .chat
                .cache_read_micro_per_token
                .ok_or("unsupported cache usage")?,
            _ => config
                .chat
                .cache_read_micro_per_token
                .unwrap_or(config.input_micro_per_token),
        }
    } else {
        0
    };
    let write_rate = if usage.cache_write > 0 {
        config
            .chat
            .cache_write_micro_per_token
            .ok_or("unsupported cache usage")?
    } else {
        0
    };
    let mul = |tokens: u64, rate: i64| -> Result<i64> {
        i64::try_from(tokens)
            .ok()
            .and_then(|n| n.checked_mul(rate))
            .ok_or_else(|| "provider cost overflow".into())
    };
    let c_in = mul(usage.uncached_input, config.input_micro_per_token)?;
    let c_read = mul(usage.cache_read, read_rate)?;
    let c_write = mul(usage.cache_write, write_rate)?;
    let c_out = mul(usage.output, config.output_micro_per_token)?;
    c_in.checked_add(c_read)
        .and_then(|x| x.checked_add(c_write))
        .and_then(|x| x.checked_add(c_out))
        .ok_or_else(|| "provider cost overflow".into())
}

pub(crate) fn decode_chat_receipt(
    config: &HttpConfig,
    id: &str,
    raw: &[u8],
    secret_value: &str,
) -> Result<Completion> {
    let value: Value = serde_json::from_slice(raw).map_err(|_| "invalid provider json")?;
    let DecodedChat {
        content,
        tool_calls,
        text,
        stop_reason,
        usage,
    } = match config.api {
        Api::OpenAi | Api::OpenRouter => decode_openai_chat(&value)?,
        Api::Anthropic => decode_anthropic_chat(&value)?,
        Api::Gemini => decode_gemini_chat(&value)?,
    };
    let cost = settle_cost(config, &usage)?;
    let mut output = json!({
        "text": text,
        "content": content,
        "tool_calls": tool_calls,
        "stop_reason": stop_reason,
        "input_tokens": usage.total_input,
        "output_tokens": usage.output
    });
    if usage.cache_read > 0 {
        output["cached_tokens"] = json!(usage.cache_read);
    }
    if usage.cache_write > 0 {
        output["cache_write_tokens"] = json!(usage.cache_write);
    }
    if let Some(reasoning) = usage.reasoning {
        output["reasoning_tokens"] = json!(reasoning);
    }
    if contains_secret(&output, secret_value) {
        return Err("provider receipt contains credential".into());
    }
    Ok(Completion {
        reply: json!({"request_id": id, "status": "succeeded", "output": output}),
        cost,
    })
}

fn decode_openai_chat(value: &Value) -> Result<DecodedChat> {
    let choices = value["choices"]
        .as_array()
        .ok_or("missing provider choices")?;
    if choices.len() != 1 {
        return Err("unsupported provider choices".into());
    }
    let choice = &choices[0];
    let message = choice["message"]
        .as_object()
        .ok_or("missing provider message")?;
    let mut content = Vec::new();
    let mut tool_calls = Vec::new();
    let mut text = String::new();
    if let Some(details) = message.get("reasoning_details").and_then(Value::as_array) {
        for item in details {
            match item["type"].as_str() {
                Some("reasoning.text") => {
                    if let Some(t) = item["text"].as_str() {
                        let mut block = json!({"type": "thinking", "thinking": t});
                        if let Some(sig) = item["signature"].as_str().filter(|s| !s.is_empty()) {
                            block["signature"] = json!(sig);
                        }
                        content.push(block);
                    }
                }
                Some("reasoning.encrypted") => {
                    if let Some(data) = item["data"].as_str().filter(|s| !s.is_empty()) {
                        content.push(json!({"type": "redacted_thinking", "data": data}));
                    }
                }
                _ => {}
            }
        }
    } else if let Some(reasoning) = message
        .get("reasoning_content")
        .or_else(|| message.get("reasoning"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        content.push(json!({"type": "thinking", "thinking": reasoning}));
    }
    if let Some(t) = message.get("content").and_then(Value::as_str)
        && !t.is_empty()
    {
        text.push_str(t);
        content.push(json!({"type": "text", "text": t}));
    }
    if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
        for call in calls {
            let cid = call["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("missing tool_call id")?;
            let name = call["function"]["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("missing tool_call name")?;
            let args_raw = call["function"]["arguments"]
                .as_str()
                .ok_or("missing tool_call arguments")?;
            let args: Value =
                serde_json::from_str(args_raw).map_err(|_| "invalid tool_call arguments json")?;
            if !args.is_object() {
                return Err("tool_call arguments must be object".into());
            }
            validate_profile_value(&args, 0, MAX_SCHEMA_DEPTH)?;
            content.push(json!({"type": "tool_use", "id": cid, "name": name, "input": args}));
            tool_calls.push(json!({"id": cid, "name": name, "input": args}));
        }
    }
    let stop_reason = match choice["finish_reason"].as_str() {
        Some("tool_calls") | Some("function_call") => "tool_use",
        Some("length") => "max_tokens",
        Some("content_filter") => "content_filter",
        Some("stop") | None if !tool_calls.is_empty() => "tool_use",
        _ => "end_turn",
    };
    let prompt_tokens = value["usage"]["prompt_tokens"]
        .as_u64()
        .ok_or("missing provider usage")?;
    let completion_tokens = value["usage"]["completion_tokens"]
        .as_u64()
        .ok_or("missing provider usage")?;
    let cached = optional_u64(
        value["usage"]
            .get("prompt_tokens_details")
            .and_then(|d| d.get("cached_tokens")),
    )?
    .unwrap_or(0);
    let cache_write = optional_u64(
        value["usage"]
            .get("prompt_tokens_details")
            .and_then(|d| d.get("cache_write_tokens")),
    )?
    .unwrap_or(0);
    let uncached_input = cached
        .checked_add(cache_write)
        .and_then(|sum| prompt_tokens.checked_sub(sum))
        .ok_or("invalid cache usage")?;
    let reasoning = optional_u64(
        value["usage"]
            .get("completion_tokens_details")
            .and_then(|d| d.get("reasoning_tokens")),
    )?;
    Ok(DecodedChat {
        content,
        tool_calls,
        text,
        stop_reason,
        usage: UsageBreakdown {
            total_input: prompt_tokens,
            uncached_input,
            cache_read: cached,
            cache_write,
            output: completion_tokens,
            reasoning,
        },
    })
}

fn decode_anthropic_chat(value: &Value) -> Result<DecodedChat> {
    let blocks = value["content"]
        .as_array()
        .ok_or("missing provider content")?;
    let mut content = Vec::new();
    let mut tool_calls = Vec::new();
    let mut text = String::new();
    for block in blocks {
        match block["type"].as_str() {
            Some("text") => {
                let t = block["text"].as_str().ok_or("missing provider text")?;
                text.push_str(t);
                content.push(json!({"type": "text", "text": t}));
            }
            Some("tool_use") => {
                let cid = block["id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("missing tool_use id")?;
                let name = block["name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("missing tool_use name")?;
                let input = &block["input"];
                if !input.is_object() {
                    return Err("tool_use input must be object".into());
                }
                validate_profile_value(input, 0, MAX_SCHEMA_DEPTH)?;
                content.push(json!({"type": "tool_use", "id": cid, "name": name, "input": input}));
                tool_calls.push(json!({"id": cid, "name": name, "input": input}));
            }
            Some("thinking") => {
                let t = block["thinking"].as_str().ok_or("missing thinking text")?;
                let mut item = json!({"type": "thinking", "thinking": t});
                if let Some(sig) = block["signature"].as_str().filter(|s| !s.is_empty()) {
                    item["signature"] = json!(sig);
                }
                content.push(item);
            }
            Some("redacted_thinking") => {
                let data = block["data"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("missing redacted_thinking data")?;
                content.push(json!({"type": "redacted_thinking", "data": data}));
            }
            _ => return Err("unsupported provider content".into()),
        }
    }
    let stop_reason = match value["stop_reason"].as_str() {
        Some("tool_use") => "tool_use",
        Some("max_tokens") => "max_tokens",
        Some("stop_sequence") => "stop_sequence",
        Some("refusal") => "content_filter",
        _ => "end_turn",
    };
    let uncached = value["usage"]["input_tokens"]
        .as_u64()
        .ok_or("missing provider usage")?;
    let output = value["usage"]["output_tokens"]
        .as_u64()
        .ok_or("missing provider usage")?;
    let cache_write = optional_u64(value["usage"].get("cache_creation_input_tokens"))?.unwrap_or(0);
    let cache_read = optional_u64(value["usage"].get("cache_read_input_tokens"))?.unwrap_or(0);
    let total_input = uncached
        .checked_add(cache_write)
        .and_then(|x| x.checked_add(cache_read))
        .ok_or("provider usage overflow")?;
    Ok(DecodedChat {
        content,
        tool_calls,
        text,
        stop_reason,
        usage: UsageBreakdown {
            total_input,
            uncached_input: uncached,
            cache_read,
            cache_write,
            output,
            reasoning: None,
        },
    })
}

fn decode_gemini_chat(value: &Value) -> Result<DecodedChat> {
    let candidates = value["candidates"]
        .as_array()
        .ok_or("missing provider candidates")?;
    if candidates.len() != 1 {
        return Err("unsupported provider candidates".into());
    }
    let candidate = &candidates[0];
    let parts = candidate["content"]["parts"]
        .as_array()
        .ok_or("missing provider parts")?;
    let mut content = Vec::new();
    let mut tool_calls = Vec::new();
    let mut text = String::new();
    let mut synth_idx: usize = 0;
    for part in parts {
        if part.get("thought").and_then(Value::as_bool) == Some(true) {
            let t = part["text"].as_str().unwrap_or("");
            let mut item = json!({"type": "thinking", "thinking": t});
            if let Some(sig) = part["thoughtSignature"].as_str().filter(|s| !s.is_empty()) {
                item["signature"] = json!(sig);
            }
            content.push(item);
        } else if let Some(fc) = part.get("functionCall").and_then(Value::as_object) {
            if let Some(sig) = part["thoughtSignature"].as_str().filter(|s| !s.is_empty()) {
                content.push(json!({"type": "thinking", "thinking": "", "signature": sig}));
            }
            let name = fc
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or("missing functionCall name")?;
            let cid = fc
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    synth_idx += 1;
                    format!("gemini_call_{synth_idx}")
                });
            let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
            if !args.is_object() {
                return Err("functionCall args must be object".into());
            }
            validate_profile_value(&args, 0, MAX_SCHEMA_DEPTH)?;
            content.push(json!({"type": "tool_use", "id": cid, "name": name, "input": args}));
            tool_calls.push(json!({"id": cid, "name": name, "input": args}));
        } else if let Some(t) = part.get("text").and_then(Value::as_str) {
            text.push_str(t);
            content.push(json!({"type": "text", "text": t}));
        } else {
            return Err("unsupported provider content".into());
        }
    }
    let stop_reason = match candidate["finishReason"].as_str() {
        Some("MAX_TOKENS") => "max_tokens",
        Some("SAFETY") | Some("RECITATION") | Some("BLOCKLIST") => "content_filter",
        _ if !tool_calls.is_empty() => "tool_use",
        _ => "end_turn",
    };
    let meta = &value["usageMetadata"];
    let prompt_tokens = meta["promptTokenCount"]
        .as_u64()
        .ok_or("missing provider usage")?;
    let candidates_tokens = meta["candidatesTokenCount"]
        .as_u64()
        .ok_or("missing provider usage")?;
    let thoughts = optional_u64(meta.get("thoughtsTokenCount"))?;
    let cached = optional_u64(meta.get("cachedContentTokenCount"))?.unwrap_or(0);
    let uncached_input = prompt_tokens
        .checked_sub(cached)
        .ok_or("invalid cache usage")?;
    let total_output = candidates_tokens
        .checked_add(thoughts.unwrap_or(0))
        .ok_or("provider usage overflow")?;
    Ok(DecodedChat {
        content,
        tool_calls,
        text,
        stop_reason,
        usage: UsageBreakdown {
            total_input: prompt_tokens,
            uncached_input,
            cache_read: cached,
            cache_write: 0,
            output: total_output,
            reasoning: thoughts,
        },
    })
}
