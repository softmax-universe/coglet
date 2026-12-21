//! Deterministic multi-wake tests for `coglet_guest_rust::chat::AgentLoop`.
use coglet_guest_rust::{
    Action, Context, Event, Host, HostError, LlmRequest, Operation, TimerRequest,
    chat::{
        AgentLoop, CAPABILITY, ChatConfig, ContentBlock, LoopOutcome, Message, Role, SystemBlock,
        ThinkingConfig, ToolCall, ToolChoice, ToolChoiceMode, ToolDef, ToolDispatch, json_to_cbor,
    },
};
use coglet_types::Value as Cbor;
use serde_json::json;
use std::collections::BTreeMap;

const COGLET: &str = "coglet:1111111111111111111111111111111111111111111111111111111111111111";
const HUB: &str = "hub:2222222222222222222222222222222222222222222222222222222222222222";
const STATE: &str = "/data/agent_loop.json";

#[derive(Default, Clone)]
struct MockHost {
    files: BTreeMap<String, Vec<u8>>,
    llms: Vec<LlmRequest>,
    actions: Vec<Action>,
    timers: Vec<TimerRequest>,
}

impl Host for MockHost {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        match op {
            Operation::Llm => {
                self.llms.push(
                    coglet_types::decode("llm-request", bytes)
                        .unwrap()
                        .deserialized()
                        .unwrap(),
                );
            }
            Operation::Emit => {
                self.actions.push(
                    coglet_types::decode("action", bytes)
                        .unwrap()
                        .deserialized()
                        .unwrap(),
                );
            }
            Operation::Timer => {
                self.timers.push(
                    coglet_types::decode("timer-request", bytes)
                        .unwrap()
                        .deserialized()
                        .unwrap(),
                );
            }
            Operation::Log => {}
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

fn chat_config() -> ChatConfig {
    let mut cfg = ChatConfig::new("claude-route");
    cfg.system = vec![SystemBlock::ephemeral("You are a careful assistant.")];
    cfg.tools = vec![
        ToolDef {
            name: "read_note".into(),
            description: "Read local /data/note.txt".into(),
            parameters: json!({"type": "object", "properties": {}}),
            cache_control: None,
        },
        ToolDef {
            name: "send_mail".into(),
            description: "Send an email".into(),
            parameters: json!({"type": "object", "properties": {"to": {"type": "string"}}}),
            cache_control: None,
        },
    ];
    cfg.tool_choice = Some(ToolChoice::Mode(ToolChoiceMode::Auto));
    cfg.thinking = Some(ThinkingConfig::Enabled { budget_tokens: 256 });
    cfg.max_turns = 4;
    cfg.llm_timeout_us = 10_000;
    cfg.tool_timeout_us = 5_000;
    cfg
}

fn llm_reply_event(request_id: &str, correlation_id: &str, output: serde_json::Value) -> Event {
    let Cbor::Map(entries) = json_to_cbor(&json!({
        "request_id": request_id,
        "status": "succeeded",
        "output": output
    }))
    .unwrap() else {
        unreachable!()
    };
    let payload = entries
        .into_iter()
        .map(|(k, v)| (k.as_text().unwrap().to_owned(), v))
        .collect();
    Event {
        source: HUB.into(),
        kind: "llm.reply".into(),
        seq: 1,
        logical_time: 100,
        payload,
        correlation_id: correlation_id.into(),
    }
}

fn action_outcome_event(action_id: &str, correlation_id: &str, ok: bool) -> Event {
    let raw = if ok {
        json!({"id": action_id, "status": "succeeded", "result": {"sent": true}, "correlation_id": correlation_id})
    } else {
        json!({"id": action_id, "status": "failed", "error": {"code": "permission_denied", "message": "denied"}, "correlation_id": correlation_id})
    };
    let Cbor::Map(entries) = json_to_cbor(&raw).unwrap() else {
        unreachable!()
    };
    let payload = entries
        .into_iter()
        .map(|(k, v)| (k.as_text().unwrap().to_owned(), v))
        .collect();
    Event {
        source: HUB.into(),
        kind: "action.outcome".into(),
        seq: 2,
        logical_time: 200,
        payload,
        correlation_id: correlation_id.into(),
    }
}

#[test]
fn multi_wake_loop_preserves_thinking_dispatches_local_and_async_tools() {
    let mut host = MockHost::default();
    host.files
        .insert("/data/note.txt".into(), b"Meet at 3pm".to_vec());
    let cfg = chat_config();
    let corr = "a".repeat(32);

    // Wake 1: start user turn with text + /data/photo.png file_ref.
    {
        let mut ctx = Context::new(&mut host, 1, 1000, 42);
        let mut agent = AgentLoop::load(&mut ctx, STATE).unwrap();
        let out = agent
            .start_turn(
                &mut ctx,
                &cfg,
                &corr,
                vec![
                    ContentBlock::text("Read my note and email Alice."),
                    ContentBlock::file_ref("/data/photo.png", "image/png"),
                ],
            )
            .unwrap();
        assert_eq!(out, LoopOutcome::InProgress);
        agent.save(&mut ctx, STATE).unwrap();
    }
    assert_eq!(host.llms.len(), 1);
    assert_eq!(host.llms[0].capability, CAPABILITY);
    assert_eq!(host.timers.len(), 1);
    let req1_id = host.llms[0].id.clone();

    // Wake 2: llm.reply returns thinking + redacted_thinking + 2 tool calls (1 local, 1 async Action).
    let reply1 = llm_reply_event(
        &req1_id,
        &corr,
        json!({
            "text": "",
            "content": [
                {"type": "thinking", "thinking": "Need note first.", "signature": "sig-1"},
                {"type": "redacted_thinking", "data": "opaque-1"},
                {"type": "tool_use", "id": "tc_local", "name": "read_note", "input": {}},
                {"type": "tool_use", "id": "tc_async", "name": "send_mail", "input": {"to": "alice@example.com"}},
                {"type": "tool_use", "id": "tc_bad", "name": "shell_exec", "input": {"cmd": "rm -rf /"}}
            ],
            "tool_calls": [
                {"id": "tc_local", "name": "read_note", "input": {}},
                {"id": "tc_async", "name": "send_mail", "input": {"to": "alice@example.com"}},
                {"id": "tc_bad", "name": "shell_exec", "input": {"cmd": "rm -rf /"}}
            ],
            "stop_reason": "tool_use",
            "input_tokens": 50,
            "output_tokens": 30
        }),
    );
    {
        let mut ctx = Context::new(&mut host, 2, 2000, 42);
        let mut agent = AgentLoop::load(&mut ctx, STATE).unwrap();
        let out = agent
            .on_event(
                &mut ctx,
                &cfg,
                &reply1,
                |ctx, call: &ToolCall, c| match call.name.as_str() {
                    "read_note" => {
                        let bytes = ctx.read_file("/data/note.txt")?.unwrap_or_default();
                        Ok(ToolDispatch::LocalResult {
                            content: vec![ContentBlock::text(String::from_utf8_lossy(&bytes))],
                            is_error: false,
                        })
                    }
                    "send_mail" => {
                        let aid = ctx.next_id()?;
                        Ok(ToolDispatch::Action(Action {
                            id: aid,
                            coglet: COGLET.into(),
                            capability: "mail.send".into(),
                            args: BTreeMap::from([(
                                "to".into(),
                                Cbor::Text("alice@example.com".into()),
                            )]),
                            deadline: ctx.logical_time + 5000,
                            correlation_id: c.into(),
                        }))
                    }
                    _ => Ok(ToolDispatch::Rejected("unknown tool".into())),
                },
            )
            .unwrap();
        assert_eq!(out, LoopOutcome::InProgress);
        agent.save(&mut ctx, STATE).unwrap();
    }
    assert_eq!(host.actions.len(), 1);
    assert_eq!(host.actions[0].capability, "mail.send");
    assert_eq!(host.llms.len(), 1); // still waiting for send_mail action.outcome
    let mail_action_id = host.actions[0].id.clone();

    // Wake 3: action.outcome arrives -> immediately fires turn 2 llm.chat with preserved thinking + 3 tool results.
    let outcome_ev = action_outcome_event(&mail_action_id, &corr, true);
    {
        let mut ctx = Context::new(&mut host, 3, 3000, 42);
        let mut agent = AgentLoop::load(&mut ctx, STATE).unwrap();
        let out = agent
            .on_event(&mut ctx, &cfg, &outcome_ev, |_, _, _| unreachable!())
            .unwrap();
        assert_eq!(out, LoopOutcome::InProgress);
        // Duplicate outcome is ignored cleanly.
        assert_eq!(
            agent
                .on_event(&mut ctx, &cfg, &outcome_ev, |_, _, _| unreachable!())
                .unwrap(),
            LoopOutcome::Ignored
        );
        agent.save(&mut ctx, STATE).unwrap();
    }
    assert_eq!(host.llms.len(), 2);
    let req2_id = host.llms[1].id.clone();

    // Verify persisted history kept thinking + signature + redacted_thinking + 3 tool results.
    let saved: AgentLoop = serde_json::from_slice(&host.files[STATE]).unwrap();
    assert_eq!(saved.history.len(), 5); // user, assistant, 3 tool results
    assert!(matches!(
        &saved.history[1].content[0],
        ContentBlock::Thinking { signature: Some(s), .. } if s == "sig-1"
    ));
    assert!(matches!(
        &saved.history[1].content[1],
        ContentBlock::RedactedThinking { data } if data == "opaque-1"
    ));
    assert_eq!(saved.history[2].role, Role::Tool);
    assert!(!saved.history[2].is_error);
    assert_eq!(saved.history[4].role, Role::Tool);
    assert!(saved.history[4].is_error); // rejected shell_exec

    // Wake 4: final llm.reply completes the run.
    let reply2 = llm_reply_event(
        &req2_id,
        &corr,
        json!({
            "text": "Done! Sent the note to Alice.",
            "content": [{"type": "text", "text": "Done! Sent the note to Alice."}],
            "tool_calls": [],
            "stop_reason": "end_turn",
            "input_tokens": 90,
            "output_tokens": 12
        }),
    );
    {
        let mut ctx = Context::new(&mut host, 4, 4000, 42);
        let mut agent = AgentLoop::load(&mut ctx, STATE).unwrap();
        let out = agent
            .on_event(&mut ctx, &cfg, &reply2, |_, _, _| unreachable!())
            .unwrap();
        assert!(matches!(
            out,
            LoopOutcome::Completed { ref text, turns: 2, .. } if text == "Done! Sent the note to Alice."
        ));
        assert!(agent.is_idle());
        agent.save(&mut ctx, STATE).unwrap();
    }
}

#[test]
fn tool_timeout_and_max_turns_and_history_pruning_are_bounded() {
    let mut host = MockHost::default();
    let mut cfg = chat_config();
    cfg.max_turns = 2;
    cfg.max_history_messages = 3;
    let corr = "b".repeat(32);

    // Pre-populate history so pruning is exercised and never leaves an orphaned Tool at index 0.
    let mut agent = AgentLoop::new();
    agent.history = vec![
        Message::user("old1"),
        Message::assistant(vec![ContentBlock::ToolUse {
            id: "old_tc".into(),
            name: "read_note".into(),
            input: json!({}),
            thought_signature: None,
        }]),
        Message::tool_result("old_tc", vec![ContentBlock::text("res")], false),
        Message::user("keep_me"),
    ];
    let mut ctx = Context::new(&mut host, 1, 100, 9);
    agent
        .start_turn(&mut ctx, &cfg, &corr, vec![ContentBlock::text("new")])
        .unwrap();
    assert_eq!(agent.history[0].role, Role::User);

    let req1 = host.llms[0].id.clone();
    let reply1 = llm_reply_event(
        &req1,
        &corr,
        json!({
            "text": "",
            "content": [{"type": "tool_use", "id": "t1", "name": "send_mail", "input": {"to": "x"}}],
            "tool_calls": [{"id": "t1", "name": "send_mail", "input": {"to": "x"}}],
            "stop_reason": "tool_use",
            "input_tokens": 10,
            "output_tokens": 5
        }),
    );
    let mut ctx = Context::new(&mut host, 2, 200, 9);
    agent
        .on_event(&mut ctx, &cfg, &reply1, |ctx, _, c| {
            Ok(ToolDispatch::Action(Action {
                id: ctx.next_id()?,
                coglet: COGLET.into(),
                capability: "mail.send".into(),
                args: BTreeMap::new(),
                deadline: 1000,
                correlation_id: c.into(),
            }))
        })
        .unwrap();
    let tool_timer_id = host.timers.last().unwrap().id.clone();

    // Fire tool timeout timer -> records timed-out tool result and dispatches turn 2.
    let timer_ev = Event {
        source: COGLET.into(),
        kind: "runtime.timer".into(),
        seq: 1,
        logical_time: 6000,
        payload: BTreeMap::from([
            ("id".into(), Cbor::Text(tool_timer_id)),
            ("at".into(), Cbor::Integer(5200.into())),
        ]),
        correlation_id: corr.clone(),
    };
    let mut ctx = Context::new(&mut host, 3, 6000, 9);
    let out = agent
        .on_event(&mut ctx, &cfg, &timer_ev, |_, _, _| unreachable!())
        .unwrap();
    assert_eq!(out, LoopOutcome::InProgress);
    assert_eq!(host.llms.len(), 2);

    // Turn 2 asks for another tool call -> hits max_turns (2) and fails closed cleanly.
    let req2 = host.llms[1].id.clone();
    let reply2 = llm_reply_event(
        &req2,
        &corr,
        json!({
            "text": "",
            "content": [{"type": "tool_use", "id": "t2", "name": "read_note", "input": {}}],
            "tool_calls": [{"id": "t2", "name": "read_note", "input": {}}],
            "stop_reason": "tool_use",
            "input_tokens": 10,
            "output_tokens": 5
        }),
    );
    let mut ctx = Context::new(&mut host, 4, 7000, 9);
    let out = agent
        .on_event(&mut ctx, &cfg, &reply2, |_, _, _| unreachable!())
        .unwrap();
    assert!(matches!(
        out,
        LoopOutcome::Failed { ref code, .. } if code == "resource_exhausted"
    ));
    assert!(agent.is_idle());
    // Confirm max_turns did not leave an unpaired Assistant(ToolUse) at history end,
    // so a follow-up user turn succeeds cleanly without poisoning provider history.
    assert!(!agent.history.last().is_some_and(|m| {
        m.role == Role::Assistant
            && m.content
                .iter()
                .any(|b| matches!(b, ContentBlock::ToolUse { .. }))
    }));
    let mut ctx = Context::new(&mut host, 5, 8000, 9);
    assert_eq!(
        agent
            .start_turn(
                &mut ctx,
                &cfg,
                "c".repeat(32),
                vec![ContentBlock::text("retry")]
            )
            .unwrap(),
        LoopOutcome::InProgress
    );
}

#[test]
fn action_rejected_unrelated_reply_and_validation_regressions() {
    use coglet_guest_rust::chat::{build_request, parse_reply_event};

    // 1. build_request rejects tool_choice without tools and invalid thinking budget.
    let mut bad_cfg = ChatConfig::new("m");
    bad_cfg.tool_choice = Some(ToolChoice::Mode(ToolChoiceMode::Auto));
    assert!(
        build_request(
            "1".repeat(32),
            "2".repeat(32),
            &bad_cfg,
            &[Message::user("hi")]
        )
        .is_err()
    );
    bad_cfg.tool_choice = None;
    bad_cfg.max_output_tokens = Some(100);
    bad_cfg.thinking = Some(ThinkingConfig::Enabled { budget_tokens: 100 });
    assert!(
        build_request(
            "1".repeat(32),
            "2".repeat(32),
            &bad_cfg,
            &[Message::user("hi")]
        )
        .is_err()
    );

    // 2. Duplicate tool_call IDs in reply are rejected fail-closed.
    let dup_reply = llm_reply_event(
        &"1".repeat(32),
        &"2".repeat(32),
        json!({
            "text": "",
            "content": [
                {"type": "tool_use", "id": "dup", "name": "read_note", "input": {}},
                {"type": "tool_use", "id": "dup", "name": "read_note", "input": {}}
            ],
            "tool_calls": [
                {"id": "dup", "name": "read_note", "input": {}},
                {"id": "dup", "name": "read_note", "input": {}}
            ],
            "stop_reason": "tool_use"
        }),
    );
    assert!(parse_reply_event(&dup_reply).is_err());

    // 3. Unrelated llm.reply is Ignored, and runtime.action_rejected immediately settles AwaitingTools.
    let mut host = MockHost::default();
    let cfg = chat_config();
    let corr = "d".repeat(32);
    let mut agent = AgentLoop::new();
    let mut ctx = Context::new(&mut host, 1, 100, 1);
    agent
        .start_turn(&mut ctx, &cfg, &corr, vec![ContentBlock::text("send mail")])
        .unwrap();
    let req1 = host.llms[0].id.clone();

    // Unrelated reply with non-object output is ignored (not an error).
    let unrelated = Event {
        source: HUB.into(),
        kind: "llm.reply".into(),
        seq: 1,
        logical_time: 150,
        payload: BTreeMap::from([
            ("request_id".into(), Cbor::Text("f".repeat(32))),
            ("status".into(), Cbor::Text("succeeded".into())),
            ("output".into(), Cbor::Text("not-a-chat-object".into())),
        ]),
        correlation_id: "e".repeat(32),
    };
    let mut ctx = Context::new(&mut host, 2, 150, 1);
    assert_eq!(
        agent
            .on_event(&mut ctx, &cfg, &unrelated, |_, _, _| unreachable!())
            .unwrap(),
        LoopOutcome::Ignored
    );

    // Real reply stages an external Action.
    let reply1 = llm_reply_event(
        &req1,
        &corr,
        json!({
            "text": "",
            "content": [{"type": "tool_use", "id": "tc1", "name": "send_mail", "input": {"to": "a"}}],
            "tool_calls": [{"id": "tc1", "name": "send_mail", "input": {"to": "a"}}],
            "stop_reason": "tool_use"
        }),
    );
    let mut ctx = Context::new(&mut host, 3, 200, 1);
    agent
        .on_event(&mut ctx, &cfg, &reply1, |ctx, _, c| {
            Ok(ToolDispatch::Action(Action {
                id: ctx.next_id()?,
                coglet: COGLET.into(),
                capability: "mail.send".into(),
                args: BTreeMap::new(),
                deadline: 1000,
                correlation_id: c.into(),
            }))
        })
        .unwrap();
    let aid = host.actions[0].id.clone();

    // runtime.action_rejected immediately records is_error tool result and dispatches turn 2.
    let Cbor::Map(entries) = json_to_cbor(&json!({
        "id": aid,
        "accepted": false,
        "error": {"code": "permission_denied", "message": "not granted"}
    }))
    .unwrap() else {
        unreachable!()
    };
    let rej_ev = Event {
        source: COGLET.into(),
        kind: "runtime.action_rejected".into(),
        seq: 2,
        logical_time: 250,
        payload: entries
            .into_iter()
            .map(|(k, v)| (k.as_text().unwrap().to_owned(), v))
            .collect(),
        correlation_id: corr.clone(),
    };
    let mut ctx = Context::new(&mut host, 4, 250, 1);
    assert_eq!(
        agent
            .on_event(&mut ctx, &cfg, &rej_ev, |_, _, _| unreachable!())
            .unwrap(),
        LoopOutcome::InProgress
    );
    assert_eq!(host.llms.len(), 2);
    assert_eq!(agent.history.last().unwrap().role, Role::Tool);
    assert!(agent.history.last().unwrap().is_error);
}
