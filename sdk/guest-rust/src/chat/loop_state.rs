//! Persisted multi-wake `AgentLoop` state machine for `llm.chat` (ADR-0055).
use super::{
    ChatConfig, ContentBlock, Message, ReplyEvent, Role, ToolCall, build_request, cbor_to_json,
    parse_reply_event,
};
use crate::{Action, Context, Event, Host, HostError};
use coglet_types::Value as Cbor;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// How the coglet chooses to handle a single model-requested [`ToolCall`].
/// Tool declarations never grant execution authority: the coglet validates every
/// call and explicitly maps it to a local computation, a host-gated [`Action`],
/// or a refusal.
#[derive(Clone, Debug)]
pub enum ToolDispatch {
    /// Tool resolved synchronously within this wake (e.g. pure `/data/` lookup).
    LocalResult {
        content: Vec<ContentBlock>,
        is_error: bool,
    },
    /// External capability-gated action to stage via `Context::emit`.
    Action(Action),
    /// Rejected/unknown tool call turned into an `is_error: true` tool result.
    Rejected(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct PendingTool {
    tool_call_id: String,
    name: String,
    action_id: Option<String>,
    result_content: Option<Vec<ContentBlock>>,
    is_error: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
enum RunPhase {
    Idle,
    AwaitingLlm {
        request_id: String,
        correlation_id: String,
        turn: u32,
        timer_id: Option<String>,
    },
    AwaitingTools {
        correlation_id: String,
        turn: u32,
        pending: Vec<PendingTool>,
        timer_id: Option<String>,
    },
}

/// Result returned to the coglet after processing a turn start or event.
#[derive(Clone, Debug, PartialEq)]
pub enum LoopOutcome {
    /// Staged `llm.chat` or external tool `Action`s; sleep until the next wake.
    InProgress,
    /// Model finished without further tool calls.
    Completed {
        correlation_id: String,
        text: String,
        content: Vec<ContentBlock>,
        stop_reason: String,
        turns: u32,
    },
    /// Run terminated due to LLM failure, timeout, or turn-budget exhaustion.
    Failed {
        correlation_id: String,
        code: String,
        message: String,
    },
    /// Event did not match the active run (e.g. duplicate, unrelated call, or stale timer).
    Ignored,
}

/// Persisted multi-wake tool-calling conversation loop stored under `/data/...`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentLoop {
    pub history: Vec<Message>,
    phase: RunPhase,
}

impl Default for AgentLoop {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentLoop {
    pub fn new() -> Self {
        Self {
            history: Vec::new(),
            phase: RunPhase::Idle,
        }
    }

    pub fn is_idle(&self) -> bool {
        matches!(self.phase, RunPhase::Idle)
    }

    /// Load persisted loop state from `/data/...` (or initialize empty if absent).
    pub fn load<H: Host>(ctx: &mut Context<'_, H>, path: &str) -> Result<Self, HostError> {
        match ctx.read_file(path)? {
            None => Ok(Self::new()),
            Some(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| HostError::Encoding(e.to_string()))
            }
        }
    }

    /// Persist loop state deterministically to `/data/...`.
    pub fn save<H: Host>(&self, ctx: &mut Context<'_, H>, path: &str) -> Result<(), HostError> {
        let bytes = serde_json::to_vec(self).map_err(|e| HostError::Encoding(e.to_string()))?;
        ctx.write_file(path, &bytes)
    }

    /// Start a new user turn with one or more content blocks (text and/or `/data/` `file_ref`).
    /// Returns [`HostError::Conflict`] if a previous run is still active.
    pub fn start_turn<H: Host>(
        &mut self,
        ctx: &mut Context<'_, H>,
        config: &ChatConfig,
        correlation_id: impl Into<String>,
        user_blocks: Vec<ContentBlock>,
    ) -> Result<LoopOutcome, HostError> {
        if !self.is_idle() {
            return Err(HostError::Conflict);
        }
        if user_blocks.is_empty() || config.max_turns == 0 {
            return Err(HostError::InvalidArgument);
        }
        let mut next_history = self.history.clone();
        next_history.push(Message::user_blocks(user_blocks));
        prune_history(&mut next_history, config.max_history_messages);
        self.dispatch_llm_with_history(ctx, config, correlation_id.into(), 1, next_history)
    }

    /// Advance the loop on an incoming `llm.reply`, `action.outcome`,
    /// `runtime.action_rejected`, or `runtime.timer` event.
    pub fn on_event<H: Host, F>(
        &mut self,
        ctx: &mut Context<'_, H>,
        config: &ChatConfig,
        event: &Event,
        mut dispatch_tool: F,
    ) -> Result<LoopOutcome, HostError>
    where
        F: FnMut(&mut Context<'_, H>, &ToolCall, &str) -> Result<ToolDispatch, HostError>,
    {
        match event.kind.as_str() {
            "llm.reply" => self.handle_llm_reply(ctx, config, event, &mut dispatch_tool),
            "action.outcome" => self.handle_action_outcome(ctx, config, event, false),
            "runtime.action_rejected" => self.handle_action_outcome(ctx, config, event, true),
            "runtime.timer" => self.handle_timer(ctx, config, event),
            _ => Ok(LoopOutcome::Ignored),
        }
    }

    /// Validate request & timeout arithmetic before staging any host effect, and
    /// commit `self.history` + `self.phase` immediately upon `ctx.llm` success.
    fn dispatch_llm_with_history<H: Host>(
        &mut self,
        ctx: &mut Context<'_, H>,
        config: &ChatConfig,
        correlation_id: String,
        turn: u32,
        next_history: Vec<Message>,
    ) -> Result<LoopOutcome, HostError> {
        let timer_at = if config.llm_timeout_us > 0 {
            Some(
                ctx.logical_time
                    .checked_add(config.llm_timeout_us)
                    .ok_or(HostError::ResourceExhausted)?,
            )
        } else {
            None
        };
        let request_id = ctx.next_id()?;
        // Trimming changes only what is sent; `self.history` keeps every output.
        #[cfg(feature = "trim")]
        let view = config
            .trim
            .map(|setting| super::trim::request_view(setting, &next_history));
        #[cfg(feature = "trim")]
        let messages = view.as_deref().unwrap_or(&next_history);
        #[cfg(not(feature = "trim"))]
        let messages = &next_history;
        let req = build_request(&request_id, &correlation_id, config, messages)?;
        let timer_id = if timer_at.is_some() {
            Some(ctx.next_id()?)
        } else {
            None
        };
        ctx.llm(&req)?;
        let staged_timer = match (timer_id, timer_at) {
            (Some(tid), Some(at)) => {
                if ctx.timer(&tid, at).is_ok() {
                    Some(tid)
                } else {
                    None
                }
            }
            _ => None,
        };
        self.history = next_history;
        self.phase = RunPhase::AwaitingLlm {
            request_id,
            correlation_id,
            turn,
            timer_id: staged_timer,
        };
        Ok(LoopOutcome::InProgress)
    }

    fn handle_llm_reply<H: Host, F>(
        &mut self,
        ctx: &mut Context<'_, H>,
        config: &ChatConfig,
        event: &Event,
        dispatch_tool: &mut F,
    ) -> Result<LoopOutcome, HostError>
    where
        F: FnMut(&mut Context<'_, H>, &ToolCall, &str) -> Result<ToolDispatch, HostError>,
    {
        let RunPhase::AwaitingLlm {
            request_id,
            correlation_id,
            turn,
            ..
        } = self.phase.clone()
        else {
            return Ok(LoopOutcome::Ignored);
        };
        // Match request_id before strict ChatReply decoding so sibling llm.complete
        // replies or stale events are cleanly ignored rather than failing the wake.
        if event.payload.get("request_id").and_then(Cbor::as_text) != Some(request_id.as_str()) {
            return Ok(LoopOutcome::Ignored);
        }
        match parse_reply_event(event)? {
            ReplyEvent::Failed { code, message, .. } => {
                self.phase = RunPhase::Idle;
                Ok(LoopOutcome::Failed {
                    correlation_id,
                    code,
                    message,
                })
            }
            ReplyEvent::Succeeded(reply) => {
                if reply.tool_calls.is_empty() {
                    if !reply.content.is_empty() {
                        self.history.push(Message::assistant(reply.content.clone()));
                        prune_history(&mut self.history, config.max_history_messages);
                    }
                    self.phase = RunPhase::Idle;
                    return Ok(LoopOutcome::Completed {
                        correlation_id,
                        text: reply.text,
                        content: reply.content,
                        stop_reason: reply.stop_reason,
                        turns: turn,
                    });
                }
                // Check max_turns BEFORE mutating history so we never leave an
                // unpaired assistant tool_use turn that would poison future turns.
                if turn >= config.max_turns {
                    self.phase = RunPhase::Idle;
                    return Ok(LoopOutcome::Failed {
                        correlation_id,
                        code: "resource_exhausted".into(),
                        message: "max tool turns exceeded".into(),
                    });
                }
                // Pre-check tool timeout arithmetic before running callbacks/staging actions.
                let tool_timer_at = if config.tool_timeout_us > 0 {
                    Some(
                        ctx.logical_time
                            .checked_add(config.tool_timeout_us)
                            .ok_or(HostError::ResourceExhausted)?,
                    )
                } else {
                    None
                };
                // Collect tool dispatches before staging any host Actions so a callback
                // error never leaves half-staged effects with stale phase.
                let mut dispatches = Vec::with_capacity(reply.tool_calls.len());
                for call in &reply.tool_calls {
                    dispatches.push((call, dispatch_tool(ctx, call, &correlation_id)?));
                }
                let mut next_history = self.history.clone();
                if !reply.content.is_empty() {
                    next_history.push(Message::assistant(reply.content.clone()));
                }
                let mut pending = Vec::with_capacity(dispatches.len());
                let mut awaiting_async = false;
                for (call, disp) in dispatches {
                    match disp {
                        ToolDispatch::LocalResult { content, is_error } => {
                            let content = if content.is_empty() {
                                vec![ContentBlock::text("")]
                            } else {
                                content
                            };
                            pending.push(PendingTool {
                                tool_call_id: call.id.clone(),
                                name: call.name.clone(),
                                action_id: None,
                                result_content: Some(content),
                                is_error,
                            });
                        }
                        ToolDispatch::Rejected(reason) => {
                            pending.push(PendingTool {
                                tool_call_id: call.id.clone(),
                                name: call.name.clone(),
                                action_id: None,
                                result_content: Some(vec![ContentBlock::text(reason)]),
                                is_error: true,
                            });
                        }
                        ToolDispatch::Action(action) => {
                            let action_id = action.id.clone();
                            ctx.emit(&action)?;
                            awaiting_async = true;
                            pending.push(PendingTool {
                                tool_call_id: call.id.clone(),
                                name: call.name.clone(),
                                action_id: Some(action_id),
                                result_content: None,
                                is_error: false,
                            });
                        }
                    }
                }
                if !awaiting_async {
                    append_tool_results(&mut next_history, pending, config.max_history_messages);
                    return self.dispatch_llm_with_history(
                        ctx,
                        config,
                        correlation_id,
                        turn + 1,
                        next_history,
                    );
                }
                prune_history(&mut next_history, config.max_history_messages);
                let timer_id = match tool_timer_at {
                    Some(at) => {
                        let tid = ctx.next_id()?;
                        if ctx.timer(&tid, at).is_ok() {
                            Some(tid)
                        } else {
                            None
                        }
                    }
                    None => None,
                };
                self.history = next_history;
                self.phase = RunPhase::AwaitingTools {
                    correlation_id,
                    turn,
                    pending,
                    timer_id,
                };
                Ok(LoopOutcome::InProgress)
            }
        }
    }

    fn handle_action_outcome<H: Host>(
        &mut self,
        ctx: &mut Context<'_, H>,
        config: &ChatConfig,
        event: &Event,
        rejected_by_runtime: bool,
    ) -> Result<LoopOutcome, HostError> {
        let RunPhase::AwaitingTools {
            correlation_id,
            turn,
            mut pending,
            timer_id,
        } = self.phase.clone()
        else {
            return Ok(LoopOutcome::Ignored);
        };
        let Some(action_id) = event.payload.get("id").and_then(Cbor::as_text) else {
            return Ok(LoopOutcome::Ignored);
        };
        let Some(slot) = pending
            .iter_mut()
            .find(|p| p.action_id.as_deref() == Some(action_id) && p.result_content.is_none())
        else {
            return Ok(LoopOutcome::Ignored);
        };
        let (text, is_error) = if !rejected_by_runtime
            && event.payload.get("status").and_then(Cbor::as_text) == Some("succeeded")
        {
            let res = event
                .payload
                .get("result")
                .map(cbor_to_json)
                .transpose()?
                .unwrap_or_else(|| json!({}));
            (
                serde_json::to_string(&res).unwrap_or_else(|_| "{}".into()),
                false,
            )
        } else {
            let err = event
                .payload
                .get("error")
                .map(cbor_to_json)
                .transpose()?
                .unwrap_or_else(|| json!({"code": "failed", "message": "action rejected"}));
            (
                serde_json::to_string(&err).unwrap_or_else(|_| "action failed".into()),
                true,
            )
        };
        slot.result_content = Some(vec![ContentBlock::text(text)]);
        slot.is_error = is_error;
        if pending.iter().all(|p| p.result_content.is_some()) {
            let mut next_history = self.history.clone();
            append_tool_results(&mut next_history, pending, config.max_history_messages);
            self.dispatch_llm_with_history(ctx, config, correlation_id, turn + 1, next_history)
        } else {
            self.phase = RunPhase::AwaitingTools {
                correlation_id,
                turn,
                pending,
                timer_id,
            };
            Ok(LoopOutcome::InProgress)
        }
    }

    fn handle_timer<H: Host>(
        &mut self,
        ctx: &mut Context<'_, H>,
        config: &ChatConfig,
        event: &Event,
    ) -> Result<LoopOutcome, HostError> {
        let Some(id) = event.payload.get("id").and_then(Cbor::as_text) else {
            return Ok(LoopOutcome::Ignored);
        };
        match self.phase.clone() {
            RunPhase::AwaitingLlm {
                correlation_id,
                timer_id,
                ..
            } if timer_id.as_deref() == Some(id) => {
                self.phase = RunPhase::Idle;
                Ok(LoopOutcome::Failed {
                    correlation_id,
                    code: "deadline_exceeded".into(),
                    message: "llm.chat timed out".into(),
                })
            }
            RunPhase::AwaitingTools {
                correlation_id,
                turn,
                mut pending,
                timer_id,
            } if timer_id.as_deref() == Some(id) => {
                for slot in &mut pending {
                    if slot.result_content.is_none() {
                        slot.result_content =
                            Some(vec![ContentBlock::text("tool action timed out".to_owned())]);
                        slot.is_error = true;
                    }
                }
                let mut next_history = self.history.clone();
                append_tool_results(&mut next_history, pending, config.max_history_messages);
                self.dispatch_llm_with_history(ctx, config, correlation_id, turn + 1, next_history)
            }
            _ => Ok(LoopOutcome::Ignored),
        }
    }
}

fn append_tool_results(history: &mut Vec<Message>, pending: Vec<PendingTool>, max_history: usize) {
    for slot in pending {
        let content = slot
            .result_content
            .unwrap_or_else(|| vec![ContentBlock::text("")]);
        history.push(Message::tool_result(
            slot.tool_call_id,
            content,
            slot.is_error,
        ));
    }
    prune_history(history, max_history);
}

fn prune_history(history: &mut Vec<Message>, max_history: usize) {
    if max_history == 0 || history.len() <= max_history {
        return;
    }
    let target = history.len() - max_history;
    // Prefer dropping at the first User turn at or after `target`; if `target`
    // lands inside the active turn, fall back to the nearest earlier User turn
    // so stale older turns are still pruned without splitting the active turn.
    let drop_at = (target..history.len())
        .find(|&i| history[i].role == Role::User)
        .or_else(|| (1..target).rev().find(|&i| history[i].role == Role::User));
    if let Some(pos) = drop_at
        && pos > 0
    {
        history.drain(0..pos);
    }
}
