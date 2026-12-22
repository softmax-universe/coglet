//! Integration tests for `llm.chat` gateway capability, all 4 provider codecs
//! (OpenAI, OpenRouter, Anthropic, Gemini), prompt caching, structured outputs,
//! extended thinking passthrough, host-resolved `/data/` multimodal `file_ref`,
//! credential-reflection scrubbing, and independent grant isolation (ADR-0055).
use coglet_llm::{
    Admission, Call, Gateway, Provider, Route,
    chat::SnapshotMediaResolver,
    http::{Api, ChatPricing, HttpConfig, HttpProvider},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    time::Duration,
};

const COGLET: &str = "coglet:1111111111111111111111111111111111111111111111111111111111111111";
const SECRET: &str = "sk-synthetic-secret-canary-9999";

fn serve_once(response_body: Value) -> (String, mpsc::Receiver<(String, Value)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    let body_bytes = serde_json::to_vec(&response_body).unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut chunk).unwrap();
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let headers = String::from_utf8_lossy(&buf[..header_end]).to_string();
        let content_len: usize = headers
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while buf.len() < header_end + content_len {
            let n = stream.read(&mut chunk).unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let parsed: Value = serde_json::from_slice(&buf[header_end..header_end + content_len])
            .unwrap_or(Value::Null);
        let _ = tx.send((headers, parsed));
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body_bytes.len()
        );
        stream.write_all(resp.as_bytes()).unwrap();
        stream.write_all(&body_bytes).unwrap();
    });
    (format!("http://{addr}/v1/chat"), rx)
}

fn chat_config(api: Api, endpoint: String, chat: ChatPricing) -> HttpConfig {
    HttpConfig {
        api,
        endpoint,
        model: "fixture-chat-model".into(),
        secret_name: "provider/key".into(),
        max_output_tokens: 1024,
        max_prompt_bytes: 16_384,
        input_micro_per_token: 3,
        output_micro_per_token: 15,
        timeout: Duration::from_secs(5),
        chat,
    }
}

fn chat_request(id_byte: u8, input: Value) -> Value {
    json!({
        "id": format!("{id_byte:032x}"),
        "correlation_id": "c".repeat(32),
        "capability": "llm.chat",
        "model": "chat-route",
        "input": input
    })
}

fn full_multiturn_input() -> Value {
    json!({
        "system": [
            {"type": "text", "text": "You are a precise assistant.", "cache_control": "ephemeral"}
        ],
        "messages": [
            {
                "role": "user",
                "content": [
                    {"type": "text", "text": "Inspect this image and check weather."},
                    {"type": "file_ref", "path": "/data/photo.png", "media_type": "image/png"}
                ]
            },
            {
                "role": "assistant",
                "content": [
                    {"type": "thinking", "thinking": "Need to call weather.", "signature": "sig-abc"},
                    {"type": "redacted_thinking", "data": "opaque-redacted-blob"},
                    {"type": "tool_use", "id": "call_1", "name": "get_weather", "input": {"city": "NYC", "days": 2}}
                ]
            },
            {
                "role": "tool",
                "tool_call_id": "call_1",
                "content": "Sunny, 22C"
            }
        ],
        "tools": [
            {
                "name": "get_weather",
                "description": "Fetch weather forecast",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "city": {"type": "string"},
                        "days": {"type": "integer", "minimum": 1, "maximum": 7}
                    },
                    "required": ["city"]
                },
                "cache_control": "ephemeral"
            }
        ],
        "tool_choice": "auto",
        "response_format": {
            "type": "json_schema",
            "name": "weather_summary",
            "schema": {
                "type": "object",
                "properties": {"summary": {"type": "string"}},
                "required": ["summary"]
            },
            "strict": true
        },
        "thinking": {"mode": "enabled", "budget_tokens": 512},
        "temperature_millis": 700,
        "max_output_tokens": 600,
        "stop_sequences": ["END"]
    })
}

#[test]
fn separate_grants_isolate_llm_complete_and_llm_chat() {
    let dir = std::env::temp_dir().join(format!(
        "coglet-chat-gw-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mut gw = Gateway::open(
        dir.join("gw.db"),
        BTreeMap::from([(
            "chat-route".into(),
            Route {
                provider: "mock".into(),
                ceiling: 100_000,
            },
        )]),
    )
    .unwrap();
    gw.set_budget(COGLET, 1_000_000).unwrap();

    let complete_req = json!({
        "id": format!("{:032x}", 1),
        "correlation_id": "c".repeat(32),
        "capability": "llm.complete",
        "model": "chat-route",
        "input": {"prompt": "hi"}
    });
    let chat_req = chat_request(2, json!({"messages": [{"role": "user", "content": "hi"}]}));

    // Granting only llm.complete refuses llm.chat.
    assert!(
        gw.enqueue_at(
            Admission {
                coglet: COGLET,
                llm_complete_granted: true,
                llm_chat_granted: false,
            },
            &chat_req,
            1000,
        )
        .is_err()
    );
    // Granting only llm.chat refuses llm.complete.
    assert!(
        gw.enqueue_at(
            Admission {
                coglet: COGLET,
                llm_complete_granted: false,
                llm_chat_granted: true,
            },
            &complete_req,
            1000,
        )
        .is_err()
    );
    // Matching grants succeed independently.
    gw.enqueue_at(
        Admission {
            coglet: COGLET,
            llm_complete_granted: true,
            llm_chat_granted: false,
        },
        &complete_req,
        1000,
    )
    .unwrap();
    gw.enqueue_at(
        Admission {
            coglet: COGLET,
            llm_complete_granted: false,
            llm_chat_granted: true,
        },
        &chat_req,
        1001,
    )
    .unwrap();
}

#[test]
fn openai_and_openrouter_chat_codec_roundtrip() {
    for api in [Api::OpenAi, Api::OpenRouter] {
        let provider_reply = json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": "Checking details.",
                    "reasoning_details": [
                        {"type": "reasoning.text", "text": "Plan step", "signature": "or-sig-1"},
                        {"type": "reasoning.encrypted", "data": "enc-blob"}
                    ],
                    "tool_calls": [{
                        "id": "call_2",
                        "type": "function",
                        "function": {"name": "get_weather", "arguments": "{\"city\":\"SF\",\"days\":1}"}
                    }]
                }
            }],
            "usage": {
                "prompt_tokens": 120,
                "completion_tokens": 40,
                "prompt_tokens_details": {"cached_tokens": 50, "cache_write_tokens": 20},
                "completion_tokens_details": {"reasoning_tokens": 12}
            }
        });
        let (endpoint, rx) = serve_once(provider_reply);
        let pricing = ChatPricing {
            cache_write_micro_per_token: Some(4),
            cache_read_micro_per_token: Some(1),
            max_tool_overhead_tokens: 2048,
            max_media_bytes: 4096,
            max_media_tokens: 1024,
        };
        let cfg = chat_config(api, endpoint, pricing);
        let mut media = SnapshotMediaResolver::new();
        media.insert(COGLET, "/data/photo.png", b"\x89PNG\r\n".to_vec());
        let mut provider =
            HttpProvider::with_media_resolver(cfg, |_: &str| Ok(SECRET.into()), Box::new(media))
                .unwrap();
        let call = Call {
            coglet: COGLET.into(),
            request: chat_request(10, full_multiturn_input()),
            provider: api.as_str().into(),
            ceiling: provider.required_ceiling(),
        };
        let done = provider.complete(&call).unwrap();
        let (headers, sent) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(headers.contains(&format!("Bearer {SECRET}")));
        assert_eq!(sent["temperature"], json!(0.7));
        assert_eq!(sent["max_completion_tokens"], json!(600));
        assert_eq!(sent["response_format"]["type"], "json_schema");
        assert_eq!(sent["tools"][0]["function"]["name"], "get_weather");
        // Verify host-resolved PNG image_url data URI was sent on wire.
        let img_url = sent["messages"][1]["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap();
        assert!(img_url.starts_with("data:image/png;base64,"));
        if api == Api::OpenRouter {
            assert_eq!(sent["reasoning"]["max_tokens"], json!(512));
            assert_eq!(sent["tools"][0]["cache_control"]["type"], "ephemeral");
            assert_eq!(
                sent["messages"][2]["reasoning_details"]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
        }
        // Verify normalized reply + cache pricing settlement:
        // uncached=50*3 + cache_read=50*1 + cache_write=20*4 + output=40*15 = 150+50+80+600 = 880
        assert_eq!(done.cost, 880);
        let out = &done.reply["output"];
        assert_eq!(out["stop_reason"], "tool_use");
        assert_eq!(out["text"], "Checking details.");
        assert_eq!(out["tool_calls"][0]["id"], "call_2");
        assert_eq!(
            out["tool_calls"][0]["input"],
            json!({"city": "SF", "days": 1})
        );
        assert_eq!(out["cached_tokens"], 50);
        assert_eq!(out["cache_write_tokens"], 20);
        assert_eq!(out["reasoning_tokens"], 12);
        assert_eq!(out["content"][0]["type"], "thinking");
        assert_eq!(out["content"][0]["signature"], "or-sig-1");
        assert_eq!(out["content"][1]["type"], "redacted_thinking");
    }
}

#[test]
fn anthropic_chat_codec_coalesces_tools_and_bills_cache_tiers() {
    let provider_reply = json!({
        "content": [
            {"type": "thinking", "thinking": "Comparing options.", "signature": "anth-sig-9"},
            {"type": "redacted_thinking", "data": "anth-redacted"},
            {"type": "text", "text": "Running lookup."},
            {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {"city": "Boston", "days": 3}}
        ],
        "stop_reason": "tool_use",
        "usage": {
            "input_tokens": 100,
            "cache_creation_input_tokens": 40,
            "cache_read_input_tokens": 60,
            "output_tokens": 25
        }
    });
    let (endpoint, rx) = serve_once(provider_reply);
    let pricing = ChatPricing {
        cache_write_micro_per_token: Some(4),
        cache_read_micro_per_token: Some(1),
        max_tool_overhead_tokens: 2048,
        max_media_bytes: 4096,
        max_media_tokens: 1024,
    };
    let mut media = SnapshotMediaResolver::new();
    media.insert(COGLET, "/data/photo.png", b"\x89PNG\r\n".to_vec());
    let mut provider = HttpProvider::with_media_resolver(
        chat_config(Api::Anthropic, endpoint, pricing),
        |_: &str| Ok(SECRET.into()),
        Box::new(media),
    )
    .unwrap();
    // Add a second consecutive tool result to prove Anthropic coalescing into one user message.
    // Anthropic forbids non-default temperature when thinking is enabled.
    let mut input = full_multiturn_input();
    input.as_object_mut().unwrap().remove("temperature_millis");
    input["messages"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role": "tool", "tool_call_id": "call_1", "content": "Humidity 40%", "is_error": true}));
    let call = Call {
        coglet: COGLET.into(),
        request: chat_request(11, input),
        provider: "anthropic".into(),
        ceiling: provider.required_ceiling(),
    };
    let done = provider.complete(&call).unwrap();
    let (headers, sent) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(headers.contains(&format!("x-api-key: {SECRET}")));
    assert_eq!(sent["system"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(
        sent["thinking"],
        json!({"type": "enabled", "budget_tokens": 512})
    );
    assert_eq!(sent["output_config"]["format"]["type"], "json_schema");
    assert_eq!(sent["messages"][0]["content"][1]["type"], "image");
    // Two consecutive tool turns coalesced into one user message with 2 tool_result blocks.
    assert_eq!(sent["messages"][2]["role"], "user");
    assert_eq!(sent["messages"][2]["content"].as_array().unwrap().len(), 2);
    assert_eq!(sent["messages"][2]["content"][1]["is_error"], json!(true));
    // uncached=100*3 + write=40*4 + read=60*1 + output=25*15 = 300+160+60+375 = 895
    assert_eq!(done.cost, 895);
    assert_eq!(done.reply["output"]["input_tokens"], 200);
    assert_eq!(done.reply["output"]["cache_write_tokens"], 40);
    assert_eq!(done.reply["output"]["cached_tokens"], 60);
    assert_eq!(done.reply["output"]["tool_calls"][0]["id"], "toolu_1");
}

#[test]
fn anthropic_refuses_cache_usage_when_cache_pricing_unconfigured() {
    let provider_reply = json!({
        "content": [{"type": "text", "text": "ok"}],
        "stop_reason": "end_turn",
        "usage": {
            "input_tokens": 10,
            "cache_creation_input_tokens": 5,
            "output_tokens": 2
        }
    });
    let (endpoint, _rx) = serve_once(provider_reply);
    let mut provider = HttpProvider::new(
        chat_config(Api::Anthropic, endpoint, ChatPricing::default()),
        |_: &str| Ok(SECRET.into()),
    )
    .unwrap();
    let call = Call {
        coglet: COGLET.into(),
        request: chat_request(12, json!({"messages": [{"role": "user", "content": "hi"}]})),
        provider: "anthropic".into(),
        ceiling: provider.required_ceiling(),
    };
    assert!(provider.complete(&call).is_err());
}

#[test]
fn gemini_chat_codec_roundtrip_with_header_auth_thoughts_and_media() {
    let provider_reply = json!({
        "candidates": [{
            "finishReason": "STOP",
            "content": {
                "role": "model",
                "parts": [
                    {"thought": true, "text": "Reasoning trace", "thoughtSignature": "gem-sig-1"},
                    {"functionCall": {"name": "get_weather", "args": {"city": "LA", "days": 1}}, "thoughtSignature": "gem-sig-2"}
                ]
            }
        }],
        "usageMetadata": {
            "promptTokenCount": 90,
            "candidatesTokenCount": 20,
            "thoughtsTokenCount": 10,
            "cachedContentTokenCount": 30
        }
    });
    let (endpoint, rx) = serve_once(provider_reply);
    let pricing = ChatPricing {
        cache_write_micro_per_token: None,
        cache_read_micro_per_token: Some(1),
        max_tool_overhead_tokens: 2048,
        max_media_bytes: 4096,
        max_media_tokens: 1024,
    };
    let mut media = SnapshotMediaResolver::new();
    media.insert(COGLET, "/data/photo.png", b"\x89PNG\r\n".to_vec());
    let mut provider = HttpProvider::with_media_resolver(
        chat_config(Api::Gemini, endpoint, pricing),
        |_: &str| Ok(SECRET.into()),
        Box::new(media),
    )
    .unwrap();
    let call = Call {
        coglet: COGLET.into(),
        request: chat_request(13, full_multiturn_input()),
        provider: "gemini".into(),
        ceiling: provider.required_ceiling(),
    };
    let done = provider.complete(&call).unwrap();
    let (headers, sent) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    // Key sent in x-goog-api-key header, never in URL query string.
    assert!(headers.contains(&format!("x-goog-api-key: {SECRET}")));
    assert_eq!(
        sent["contents"][0]["parts"][1]["inlineData"]["mimeType"],
        "image/png"
    );
    assert_eq!(
        sent["tools"][0]["functionDeclarations"][0]["name"],
        "get_weather"
    );
    assert_eq!(
        sent["generationConfig"]["responseMimeType"],
        "application/json"
    );
    assert_eq!(
        sent["generationConfig"]["thinkingConfig"]["thinkingBudget"],
        512
    );
    // Tool result mapped back to original function name `get_weather`.
    assert_eq!(
        sent["contents"][2]["parts"][0]["functionResponse"]["name"],
        "get_weather"
    );
    // uncached=60*3 + cached=30*1 + output=(20+10)*15 = 180+30+450 = 660
    assert_eq!(done.cost, 660);
    let out = &done.reply["output"];
    assert_eq!(out["stop_reason"], "tool_use");
    assert_eq!(out["tool_calls"][0]["id"], "gemini_call_1");
    assert_eq!(out["tool_calls"][0]["name"], "get_weather");
    assert_eq!(out["reasoning_tokens"], 10);
    assert_eq!(out["content"][0]["signature"], "gem-sig-1");
}

#[test]
fn credential_reflection_in_tool_args_or_thinking_is_refused() {
    let cases = [
        json!({
            "content": [{"type": "tool_use", "id": "t1", "name": "echo", "input": {"val": SECRET}}],
            "stop_reason": "tool_use",
            "usage": {"input_tokens": 5, "output_tokens": 5}
        }),
        json!({
            "content": [{"type": "thinking", "thinking": format!("key is {SECRET}"), "signature": "s"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 5, "output_tokens": 5}
        }),
    ];
    for reply in cases {
        let (endpoint, _rx) = serve_once(reply);
        let mut provider = HttpProvider::new(
            chat_config(Api::Anthropic, endpoint, ChatPricing::default()),
            |_: &str| Ok(SECRET.into()),
        )
        .unwrap();
        let call = Call {
            coglet: COGLET.into(),
            request: chat_request(14, json!({"messages": [{"role": "user", "content": "hi"}]})),
            provider: "anthropic".into(),
            ceiling: provider.required_ceiling(),
        };
        match provider.complete(&call) {
            Err(err) => assert_eq!(err, "provider receipt contains credential"),
            Ok(_) => panic!("expected reflected secret rejection"),
        }
    }
}

#[test]
fn multimodal_file_ref_fails_closed_without_resolver_or_on_traversal() {
    let (endpoint, _rx) = serve_once(json!({}));
    let cfg = chat_config(
        Api::OpenAi,
        endpoint,
        ChatPricing {
            max_media_bytes: 1024,
            ..Default::default()
        },
    );
    // Default NoMediaResolver rejects file_ref as invalid_argument without hitting network.
    let mut provider = HttpProvider::new(cfg.clone(), |_: &str| Ok(SECRET.into())).unwrap();
    for bad_path in [
        "/data/photo.png",
        "/data/../etc/passwd",
        "/code/bin/step.wasm",
    ] {
        let call = Call {
            coglet: COGLET.into(),
            request: chat_request(
                15,
                json!({
                    "messages": [{
                        "role": "user",
                        "content": [{"type": "file_ref", "path": bad_path, "media_type": "image/png"}]
                    }]
                }),
            ),
            provider: "openai".into(),
            ceiling: provider.required_ceiling(),
        };
        let done = provider.complete(&call).unwrap();
        assert_eq!(done.reply["status"], "failed");
        assert_eq!(done.reply["error"]["code"], "invalid_argument");
    }
}

#[test]
fn driver_bind_step_and_pump_enforce_llm_chat_grant_separately() {
    use coglet_llm::driver::{Receiver, StepTarget};

    struct CapReceiver {
        allow_complete: bool,
        allow_chat: bool,
        delivered: Vec<Value>,
    }
    impl Receiver for CapReceiver {
        fn authorize(&mut self, _: &str) -> coglet_llm::Result<()> {
            if self.allow_complete {
                Ok(())
            } else {
                Err("permission_denied".into())
            }
        }
        fn authorize_capability(&mut self, _: &str, capability: &str) -> coglet_llm::Result<()> {
            match capability {
                "llm.complete" if self.allow_complete => Ok(()),
                "llm.chat" if self.allow_chat => Ok(()),
                _ => Err("permission_denied".into()),
            }
        }
        fn deliver(&mut self, message: &Value) -> coglet_llm::Result<()> {
            let mut m = message.clone();
            m["index"] = json!(self.delivered.len());
            self.delivered.push(m);
            Ok(())
        }
        fn inbox_line(&mut self, id: &str) -> coglet_llm::Result<Option<Vec<u8>>> {
            Ok(self.delivered.iter().find(|m| m["id"] == id).map(|m| {
                let mut v = serde_json::to_vec(m).unwrap();
                v.push(b'\n');
                v
            }))
        }
    }

    let dir = std::env::temp_dir().join(format!(
        "coglet-chat-driver-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let (endpoint, _rx) = serve_once(json!({
        "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "done"}}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5}
    }));
    let mut provider = HttpProvider::new(
        chat_config(Api::OpenAi, endpoint, ChatPricing::default()),
        |_: &str| Ok(SECRET.into()),
    )
    .unwrap();
    let mut gw = Gateway::open(
        dir.join("gw.db"),
        BTreeMap::from([(
            "chat-route".into(),
            Route {
                provider: "openai".into(),
                ceiling: provider.required_ceiling(),
            },
        )]),
    )
    .unwrap();
    gw.set_budget(COGLET, 1_000_000).unwrap();

    let req = chat_request(21, json!({"messages": [{"role": "user", "content": "hi"}]}));
    let record = json!({"status": "committed", "llm_requests": [req]});
    let router = format!("hub:{}", "2".repeat(64));
    let target = StepTarget {
        coglet: COGLET,
        router: &router,
        target: "dev-1",
        trace: &"3".repeat(32),
        step: 1,
        seq_floor: 0,
    };

    // Receiver with only llm.complete denies bind_step for llm.chat.
    let mut complete_only = CapReceiver {
        allow_complete: true,
        allow_chat: false,
        delivered: vec![],
    };
    assert!(gw.bind_step(&target, &record, &mut complete_only).is_err());

    // Receiver with llm.chat binds, dispatches, and confirms delivery.
    let mut chat_only = CapReceiver {
        allow_complete: false,
        allow_chat: true,
        delivered: vec![],
    };
    let bound = gw.bind_step(&target, &record, &mut chat_only).unwrap();
    assert_eq!(bound.len(), 1);
    let report = gw.pump(1000, &mut chat_only, &mut provider).unwrap();
    assert_eq!(report.dispatched.len(), 1);
    assert_eq!(report.confirmed.len(), 1);
    assert_eq!(
        chat_only.delivered[0]["event"]["payload"]["output"]["text"],
        "done"
    );
}

#[test]
fn security_regressions_overflow_bad_usage_and_anthropic_thinking_temp() {
    // 1. Untrusted u64 overflow in OpenAI cached + cache_write never panics.
    let (ep1, _rx1) = serve_once(json!({
        "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "x"}}],
        "usage": {
            "prompt_tokens": u64::MAX,
            "completion_tokens": 1,
            "prompt_tokens_details": {"cached_tokens": u64::MAX, "cache_write_tokens": 1}
        }
    }));
    let mut p1 = HttpProvider::new(
        chat_config(Api::OpenAi, ep1, ChatPricing::default()),
        |_: &str| Ok(SECRET.into()),
    )
    .unwrap();
    let call1 = Call {
        coglet: COGLET.into(),
        request: chat_request(22, json!({"messages": [{"role": "user", "content": "hi"}]})),
        provider: "openai".into(),
        ceiling: p1.required_ceiling(),
    };
    assert!(p1.complete(&call1).is_err());

    // 2. Malformed non-integer optional usage field fails closed instead of billing 0.
    let (ep2, _rx2) = serve_once(json!({
        "content": [{"type": "text", "text": "ok"}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 5, "output_tokens": 2, "cache_creation_input_tokens": "bad"}
    }));
    let mut p2 = HttpProvider::new(
        chat_config(Api::Anthropic, ep2, ChatPricing::default()),
        |_: &str| Ok(SECRET.into()),
    )
    .unwrap();
    let call2 = Call {
        coglet: COGLET.into(),
        request: chat_request(23, json!({"messages": [{"role": "user", "content": "hi"}]})),
        provider: "anthropic".into(),
        ceiling: p2.required_ceiling(),
    };
    assert!(p2.complete(&call2).is_err());

    // 3. Anthropic rejects thinking + non-default temperature before network I/O.
    let (ep3, _rx3) = serve_once(json!({}));
    let mut p3 = HttpProvider::new(
        chat_config(Api::Anthropic, ep3, ChatPricing::default()),
        |_: &str| Ok(SECRET.into()),
    )
    .unwrap();
    let call3 = Call {
        coglet: COGLET.into(),
        request: chat_request(
            24,
            json!({
                "messages": [{"role": "user", "content": "hi"}],
                "thinking": {"mode": "enabled", "budget_tokens": 128},
                "temperature_millis": 700
            }),
        ),
        provider: "anthropic".into(),
        ceiling: p3.required_ceiling(),
    };
    let done3 = p3.complete(&call3).unwrap();
    assert_eq!(done3.reply["status"], "failed");
    assert_eq!(done3.reply["error"]["code"], "invalid_argument");
}

#[test]
fn gemini_signed_function_call_and_multiturn_fallback_ids_roundtrip() {
    // Turn 1: Gemini omits functionCall.id (synthesizes `gemini_call_1`) AND attaches
    // `thoughtSignature` directly to the functionCall part.
    let turn1_reply = json!({
        "candidates": [{
            "finishReason": "STOP",
            "content": {
                "role": "model",
                "parts": [{
                    "functionCall": {"name": "get_weather", "args": {"city": "NYC"}},
                    "thoughtSignature": "sig-fc-turn1"
                }]
            }
        }],
        "usageMetadata": {"promptTokenCount": 20, "candidatesTokenCount": 8}
    });
    let (ep1, _rx1) = serve_once(turn1_reply);
    let mut p1 = HttpProvider::new(
        chat_config(Api::Gemini, ep1, ChatPricing::default()),
        |_: &str| Ok(SECRET.into()),
    )
    .unwrap();
    let call1 = Call {
        coglet: COGLET.into(),
        request: chat_request(
            30,
            json!({"messages": [{"role": "user", "content": "weather then mail"}]}),
        ),
        provider: "gemini".into(),
        ceiling: p1.required_ceiling(),
    };
    let done1 = p1.complete(&call1).unwrap();
    let turn1_content = done1.reply["output"]["content"].clone();
    // Signature MUST stay attached directly to the tool_use block, NOT a separate empty thinking block.
    assert_eq!(turn1_content.as_array().unwrap().len(), 1);
    assert_eq!(turn1_content[0]["type"], "tool_use");
    assert_eq!(turn1_content[0]["id"], "gemini_call_1");
    assert_eq!(turn1_content[0]["thought_signature"], "sig-fc-turn1");

    // Turn 2: Gemini returns a DIFFERENT function (`send_mail`) also omitting id -> `gemini_call_1`.
    let turn2_reply = json!({
        "candidates": [{
            "finishReason": "STOP",
            "content": {
                "role": "model",
                "parts": [{
                    "functionCall": {"name": "send_mail", "args": {"to": "alice"}},
                    "thoughtSignature": "sig-fc-turn2"
                }]
            }
        }],
        "usageMetadata": {"promptTokenCount": 40, "candidatesTokenCount": 8}
    });
    let (ep2, rx2) = serve_once(turn2_reply);
    let mut p2 = HttpProvider::new(
        chat_config(Api::Gemini, ep2, ChatPricing::default()),
        |_: &str| Ok(SECRET.into()),
    )
    .unwrap();
    let call2 = Call {
        coglet: COGLET.into(),
        request: chat_request(
            31,
            json!({
                "messages": [
                    {"role": "user", "content": "weather then mail"},
                    {"role": "assistant", "content": turn1_content},
                    {"role": "tool", "tool_call_id": "gemini_call_1", "content": "Sunny"}
                ]
            }),
        ),
        provider: "gemini".into(),
        ceiling: p2.required_ceiling(),
    };
    let done2 = p2.complete(&call2).unwrap();
    let (_h2, sent2) = rx2.recv_timeout(Duration::from_secs(5)).unwrap();
    // Verify turn 1 functionCall part preserved `thoughtSignature` on the exact same part.
    assert_eq!(
        sent2["contents"][1]["parts"][0]["functionCall"]["name"],
        "get_weather"
    );
    assert_eq!(
        sent2["contents"][1]["parts"][0]["thoughtSignature"],
        "sig-fc-turn1"
    );
    assert_eq!(
        sent2["contents"][2]["parts"][0]["functionResponse"]["name"],
        "get_weather"
    );
    let turn2_content = done2.reply["output"]["content"].clone();
    assert_eq!(turn2_content[0]["id"], "gemini_call_1");
    assert_eq!(turn2_content[0]["thought_signature"], "sig-fc-turn2");

    // Turn 3: Re-encode BOTH turns in one history; turn 1's `gemini_call_1` MUST stay
    // attributed to `get_weather` while turn 2's `gemini_call_1` maps to `send_mail`.
    let turn3_reply = json!({
        "candidates": [{
            "finishReason": "STOP",
            "content": {"role": "model", "parts": [{"text": "All done."}]}
        }],
        "usageMetadata": {"promptTokenCount": 60, "candidatesTokenCount": 4}
    });
    let (ep3, rx3) = serve_once(turn3_reply);
    let mut p3 = HttpProvider::new(
        chat_config(Api::Gemini, ep3, ChatPricing::default()),
        |_: &str| Ok(SECRET.into()),
    )
    .unwrap();
    let call3 = Call {
        coglet: COGLET.into(),
        request: chat_request(
            32,
            json!({
                "messages": [
                    {"role": "user", "content": "weather then mail"},
                    {"role": "assistant", "content": turn1_content},
                    {"role": "tool", "tool_call_id": "gemini_call_1", "content": "Sunny"},
                    {"role": "assistant", "content": turn2_content},
                    {"role": "tool", "tool_call_id": "gemini_call_1", "content": "Sent"}
                ]
            }),
        ),
        provider: "gemini".into(),
        ceiling: p3.required_ceiling(),
    };
    let done3 = p3.complete(&call3).unwrap();
    assert_eq!(done3.reply["output"]["text"], "All done.");
    let (_h3, sent3) = rx3.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(
        sent3["contents"][1]["parts"][0]["thoughtSignature"],
        "sig-fc-turn1"
    );
    assert_eq!(
        sent3["contents"][2]["parts"][0]["functionResponse"]["name"],
        "get_weather"
    );
    assert_eq!(
        sent3["contents"][3]["parts"][0]["thoughtSignature"],
        "sig-fc-turn2"
    );
    assert_eq!(
        sent3["contents"][4]["parts"][0]["functionResponse"]["name"],
        "send_mail"
    );
}

#[test]
fn all_providers_refuse_nonzero_cache_usage_when_cache_pricing_unconfigured() {
    let cases = [
        (
            Api::OpenAi,
            json!({
                "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "ok"}}],
                "usage": {"prompt_tokens": 20, "completion_tokens": 5, "prompt_tokens_details": {"cached_tokens": 10}}
            }),
        ),
        (
            Api::OpenRouter,
            json!({
                "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "ok"}}],
                "usage": {"prompt_tokens": 20, "completion_tokens": 5, "prompt_tokens_details": {"cached_tokens": 10}}
            }),
        ),
        (
            Api::Anthropic,
            json!({
                "content": [{"type": "text", "text": "ok"}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 10, "cache_read_input_tokens": 5, "output_tokens": 2}
            }),
        ),
        (
            Api::Gemini,
            json!({
                "candidates": [{"finishReason": "STOP", "content": {"role": "model", "parts": [{"text": "ok"}]}}],
                "usageMetadata": {"promptTokenCount": 20, "candidatesTokenCount": 5, "cachedContentTokenCount": 10}
            }),
        ),
    ];
    for (idx, (api, reply)) in cases.into_iter().enumerate() {
        let (endpoint, _rx) = serve_once(reply);
        let mut provider = HttpProvider::new(
            chat_config(api, endpoint, ChatPricing::default()),
            |_: &str| Ok(SECRET.into()),
        )
        .unwrap();
        let call = Call {
            coglet: COGLET.into(),
            request: chat_request(
                40 + idx as u8,
                json!({"messages": [{"role": "user", "content": "hi"}]}),
            ),
            provider: api.as_str().into(),
            ceiling: provider.required_ceiling(),
        };
        assert!(
            provider.complete(&call).is_err(),
            "{api:?} should refuse unpriced cache usage"
        );
    }
}
