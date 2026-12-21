//! End-to-end multi-wake integration test wiring `coglet_guest_rust::chat::AgentLoop`
//! directly through `coglet_llm::Gateway` + `HttpProvider` (`SnapshotMediaResolver` +
//! `ChatPricing`) across Anthropic, OpenAI, OpenRouter, and Gemini loopback servers.
use coglet_guest_rust::{
    Context, Event, Host, HostError, LlmRequest, Operation,
    chat::{
        AgentLoop, ChatConfig, ContentBlock, LoopOutcome, SystemBlock, ThinkingConfig, ToolDef,
        ToolDispatch,
    },
};
use coglet_llm::{
    Admission, Gateway, Provider, Route,
    chat::SnapshotMediaResolver,
    http::{Api, ChatPricing, HttpConfig, HttpProvider},
};
use coglet_types::Value as Cbor;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    time::Duration,
};

const COGLET: &str = "coglet:1111111111111111111111111111111111111111111111111111111111111111";
const HUB: &str = "hub:2222222222222222222222222222222222222222222222222222222222222222";
const SECRET: &str = "sk-e2e-synthetic-canary";
const STATE: &str = "/data/agent.json";

#[derive(Default)]
struct GuestHost {
    files: BTreeMap<String, Vec<u8>>,
    staged_llms: Vec<LlmRequest>,
}

impl Host for GuestHost {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        if op == Operation::Llm {
            let req: LlmRequest = coglet_types::decode("llm-request", bytes)
                .unwrap()
                .deserialized()
                .unwrap();
            self.staged_llms.push(req);
        }
        0
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).cloned())
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(path.into(), bytes.to_vec());
        Ok(())
    }
}

fn serve_sequence(responses: Vec<Value>) -> (String, mpsc::Receiver<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut queue: VecDeque<Value> = responses.into();
        while let Some(reply) = queue.pop_front() {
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
            let headers = String::from_utf8_lossy(&buf[..header_end]);
            let len: usize = headers
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while buf.len() < header_end + len {
                let n = stream.read(&mut chunk).unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let req: Value =
                serde_json::from_slice(&buf[header_end..header_end + len]).unwrap_or(Value::Null);
            let _ = tx.send(req);
            let body = serde_json::to_vec(&reply).unwrap();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
        }
    });
    (format!("http://{addr}/v1/chat"), rx)
}

fn reply_cbor_to_event(cbor_bytes: &[u8], corr: &str, seq: u64) -> Event {
    let Cbor::Map(entries) = coglet_types::decode("llm-reply", cbor_bytes).unwrap() else {
        unreachable!()
    };
    let payload = entries
        .into_iter()
        .map(|(k, v)| (k.as_text().unwrap().to_owned(), v))
        .collect();
    Event {
        source: HUB.into(),
        kind: "llm.reply".into(),
        seq,
        logical_time: seq * 100,
        payload,
        correlation_id: corr.into(),
    }
}

#[test]
fn guest_agent_loop_end_to_end_across_all_four_providers() {
    let providers_and_replies: [(Api, Vec<Value>); 4] = [
        (
            Api::Anthropic,
            vec![
                json!({
                    "content": [
                        {"type": "thinking", "thinking": "Check secret note.", "signature": "sig-anth"},
                        {"type": "tool_use", "id": "call_1", "name": "lookup", "input": {"key": "status"}}
                    ],
                    "stop_reason": "tool_use",
                    "usage": {"input_tokens": 30, "cache_creation_input_tokens": 10, "output_tokens": 15}
                }),
                json!({
                    "content": [{"type": "text", "text": "Status is green."}],
                    "stop_reason": "end_turn",
                    "usage": {"input_tokens": 20, "cache_read_input_tokens": 10, "output_tokens": 8}
                }),
            ],
        ),
        (
            Api::OpenAi,
            vec![
                json!({
                    "choices": [{"finish_reason": "tool_calls", "message": {
                        "role": "assistant", "content": null,
                        "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "lookup", "arguments": "{\"key\":\"status\"}"}}]
                    }}],
                    "usage": {"prompt_tokens": 30, "completion_tokens": 15}
                }),
                json!({
                    "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "Status is green."}}],
                    "usage": {"prompt_tokens": 45, "completion_tokens": 8}
                }),
            ],
        ),
        (
            Api::OpenRouter,
            vec![
                json!({
                    "choices": [{"finish_reason": "tool_calls", "message": {
                        "role": "assistant", "content": null,
                        "reasoning_details": [{"type": "reasoning.text", "text": "Check", "signature": "or-sig"}],
                        "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "lookup", "arguments": "{\"key\":\"status\"}"}}]
                    }}],
                    "usage": {"prompt_tokens": 30, "completion_tokens": 15, "prompt_tokens_details": {"cached_tokens": 10}}
                }),
                json!({
                    "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "Status is green."}}],
                    "usage": {"prompt_tokens": 45, "completion_tokens": 8}
                }),
            ],
        ),
        (
            Api::Gemini,
            vec![
                json!({
                    "candidates": [{"finishReason": "STOP", "content": {"role": "model", "parts": [
                        {"thought": true, "text": "Look up status", "thoughtSignature": "gem-sig"},
                        {"functionCall": {"name": "lookup", "args": {"key": "status"}}, "thoughtSignature": "gem-fc-sig"}
                    ]}}],
                    "usageMetadata": {"promptTokenCount": 30, "candidatesTokenCount": 10, "thoughtsTokenCount": 5}
                }),
                json!({
                    "candidates": [{"finishReason": "STOP", "content": {"role": "model", "parts": [{"text": "Status is green."}]}}],
                    "usageMetadata": {"promptTokenCount": 45, "candidatesTokenCount": 8}
                }),
            ],
        ),
    ];

    for (idx, (api, responses)) in providers_and_replies.into_iter().enumerate() {
        let (endpoint, rx) = serve_sequence(responses);
        let pricing = ChatPricing {
            cache_write_micro_per_token: Some(4),
            cache_read_micro_per_token: Some(1),
            max_tool_overhead_tokens: 1024,
            max_media_bytes: 4096,
            max_media_tokens: 512,
        };
        let http_cfg = HttpConfig {
            api,
            endpoint,
            model: "fixture-model".into(),
            secret_name: "provider/key".into(),
            max_output_tokens: 512,
            max_prompt_bytes: 16_384,
            input_micro_per_token: 3,
            output_micro_per_token: 10,
            timeout: Duration::from_secs(5),
            chat: pricing,
        };
        let mut media = SnapshotMediaResolver::new();
        media.insert(COGLET, "/data/shot.png", b"\x89PNG\r\n".to_vec());
        let mut provider = HttpProvider::with_media_resolver(
            http_cfg,
            |_: &str| Ok(SECRET.into()),
            Box::new(media),
        )
        .unwrap();

        let dir = std::env::temp_dir().join(format!(
            "coglet-chat-e2e-{idx}-{}",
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
                    provider: api.as_str().into(),
                    ceiling: provider.required_ceiling(),
                },
            )]),
        )
        .unwrap();
        gw.set_budget(COGLET, 10_000_000).unwrap();

        let mut guest_host = GuestHost::default();
        let mut chat_cfg = ChatConfig::new("chat-route");
        chat_cfg.system = vec![SystemBlock::ephemeral("Be concise.")];
        chat_cfg.tools = vec![ToolDef {
            name: "lookup".into(),
            description: "Lookup status key".into(),
            parameters: json!({"type": "object", "properties": {"key": {"type": "string"}}}),
            cache_control: None,
        }];
        chat_cfg.thinking = Some(ThinkingConfig::Enabled { budget_tokens: 128 });
        let corr = format!("{:032x}", idx + 1);

        // Wake 1: guest stages llm.chat turn 1 with multimodal /data/shot.png ref.
        {
            let mut ctx = Context::new(&mut guest_host, 1, 100, 7);
            let mut agent = AgentLoop::load(&mut ctx, STATE).unwrap();
            assert_eq!(
                agent
                    .start_turn(
                        &mut ctx,
                        &chat_cfg,
                        &corr,
                        vec![
                            ContentBlock::text("Check image and status."),
                            ContentBlock::file_ref("/data/shot.png", "image/png"),
                        ],
                    )
                    .unwrap(),
                LoopOutcome::InProgress
            );
            agent.save(&mut ctx, STATE).unwrap();
        }
        let req1_json = serde_json::to_value(&guest_host.staged_llms[0]).unwrap();
        gw.enqueue_at(
            Admission {
                coglet: COGLET,
                llm_complete_granted: false,
                llm_chat_granted: true,
            },
            &req1_json,
            100,
        )
        .unwrap();
        assert!(gw.dispatch_next(|call| provider.complete(call)).unwrap());
        let reply1 = gw.replay(COGLET, &guest_host.staged_llms[0].id).unwrap();
        let _wire_turn1 = rx.recv_timeout(Duration::from_secs(5)).unwrap();

        // Wake 2: guest handles tool_use locally -> immediately stages llm.chat turn 2!
        let ev1 = reply_cbor_to_event(&reply1, &corr, 1);
        {
            let mut ctx = Context::new(&mut guest_host, 2, 200, 7);
            let mut agent = AgentLoop::load(&mut ctx, STATE).unwrap();
            let out = agent
                .on_event(&mut ctx, &chat_cfg, &ev1, |_, call, _| {
                    assert_eq!(call.name, "lookup");
                    Ok(ToolDispatch::LocalResult {
                        content: vec![ContentBlock::text("green")],
                        is_error: false,
                    })
                })
                .unwrap();
            assert_eq!(out, LoopOutcome::InProgress);
            agent.save(&mut ctx, STATE).unwrap();
        }
        assert_eq!(guest_host.staged_llms.len(), 2);
        let req2_json = serde_json::to_value(&guest_host.staged_llms[1]).unwrap();
        gw.enqueue_at(
            Admission {
                coglet: COGLET,
                llm_complete_granted: false,
                llm_chat_granted: true,
            },
            &req2_json,
            200,
        )
        .unwrap();
        assert!(gw.dispatch_next(|call| provider.complete(call)).unwrap());
        let reply2 = gw.replay(COGLET, &guest_host.staged_llms[1].id).unwrap();
        let wire_turn2 = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        if api == Api::Anthropic {
            // Confirm thinking signature round-tripped back to Anthropic on turn 2.
            assert_eq!(
                wire_turn2["messages"][1]["content"][0]["signature"],
                "sig-anth"
            );
        }
        if api == Api::Gemini {
            // Confirm Gemini functionCall thoughtSignature stayed bound to the functionCall part.
            assert_eq!(
                wire_turn2["contents"][1]["parts"][1]["thoughtSignature"],
                "gem-fc-sig"
            );
        }

        // Wake 3: guest completes with final answer and ledger has zero remaining reservation.
        let ev2 = reply_cbor_to_event(&reply2, &corr, 2);
        {
            let mut ctx = Context::new(&mut guest_host, 3, 300, 7);
            let mut agent = AgentLoop::load(&mut ctx, STATE).unwrap();
            let out = agent
                .on_event(&mut ctx, &chat_cfg, &ev2, |_, _, _| unreachable!())
                .unwrap();
            assert!(matches!(
                out,
                LoopOutcome::Completed { ref text, turns: 2, .. } if text == "Status is green."
            ));
        }
        let ledger = gw.ledger(COGLET).unwrap();
        assert_eq!(ledger.reserved, 0);
        assert!(ledger.spent > 0);
    }
}
