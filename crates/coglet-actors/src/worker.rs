//! Level 1.1 — `Worker`, `WorkerDriver`, and 3-stage prefix-preserving `ContextCompactor`.

use std::collections::BTreeMap;
use std::marker::PhantomData;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::actor::{
    Actor, ActorException, Effects, Event, EventPayload, LineageCtx, SessionId, StepContext, Usage,
};

pub type JobId = String;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    pub max_tokens: u64,
    pub max_micro_usd: Option<u64>,
    pub max_turns: u32,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            max_tokens: 250_000,
            max_micro_usd: Some(5_000_000),
            max_turns: 64,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CancelReason {
    OperatorCancel,
    StalePremise,
    BudgetExhausted,
    SupervisorDrain,
    Custom(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RejectReason {
    InvalidRequest(String),
    BudgetTooLow(String),
    Busy(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidJob<Req> {
    pub req: Req,
    pub budget: Budget,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawDelivery<Delivery> {
    pub delivery: Delivery,
    pub proof_valid: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum JobIn<Req, PeerIn = ()> {
    Submit {
        job_id: JobId,
        lineage: LineageCtx,
        req: Req,
        budget: Budget,
    },
    Steer {
        job_id: JobId,
        directive: String,
    },
    Cancel {
        job_id: JobId,
        reason: CancelReason,
    },
    Peer(PeerIn),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum JobOut<Delivery, Wait = String, Ckpt = String, PeerOut = ()> {
    Accepted {
        job_id: JobId,
        session_id: SessionId,
    },
    Rejected {
        job_id: JobId,
        reason: RejectReason,
    },
    Progress {
        job_id: JobId,
        usage_delta: Usage,
    },
    Parked {
        job_id: JobId,
        wait: Wait,
        wip_checkpoint: Option<Ckpt>,
        usage: Usage,
    },
    Delivered {
        job_id: JobId,
        delivery: Delivery,
        total_usage: Usage,
    },
    Failed {
        job_id: JobId,
        fault: Fault,
        wip_checkpoint: Option<Ckpt>,
        total_usage: Usage,
    },
    Peer(PeerOut),
}

/// Level-1 steerable multi-turn job actor with pure `receive()` ingress and `ship()` egress gates.
pub trait Worker<Req, Delivery, Wait = String, Ckpt = String, PeerIn = (), PeerOut = ()>:
    Actor<In = JobIn<Req, PeerIn>, Out = JobOut<Delivery, Wait, Ckpt, PeerOut>>
{
    fn receive(&self, req: Req, budget: Budget) -> Result<ValidJob<Req>, RejectReason>;

    fn step_job(
        &mut self,
        events: &[Event<EventPayload<JobIn<Req, PeerIn>>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<JobOut<Delivery, Wait, Ckpt, PeerOut>>, ActorException>;

    fn ship(&self, raw: RawDelivery<Delivery>, usage: Usage) -> Result<(Delivery, Usage), Fault>;
}

/// Generic `Actor` wrapper driving a `Worker::step_job` loop so implementations avoid boilerplate.
#[derive(Clone, Debug)]
pub struct WorkerDriver<W, Req, Delivery, Wait = String, Ckpt = String, PeerIn = (), PeerOut = ()> {
    pub inner: W,
    #[allow(clippy::type_complexity)] // only pins the unused type parameters
    _marker: PhantomData<fn() -> (Req, Delivery, Wait, Ckpt, PeerIn, PeerOut)>,
}

impl<W, Req, Delivery, Wait, Ckpt, PeerIn, PeerOut>
    WorkerDriver<W, Req, Delivery, Wait, Ckpt, PeerIn, PeerOut>
{
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            _marker: PhantomData,
        }
    }
}

impl<W, Req, Delivery, Wait, Ckpt, PeerIn, PeerOut> Actor
    for WorkerDriver<W, Req, Delivery, Wait, Ckpt, PeerIn, PeerOut>
where
    W: Worker<Req, Delivery, Wait, Ckpt, PeerIn, PeerOut>,
{
    type In = JobIn<Req, PeerIn>;
    type Out = JobOut<Delivery, Wait, Ckpt, PeerOut>;

    fn handle(
        &mut self,
        events: &[Event<EventPayload<Self::In>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<Self::Out>, ActorException> {
        self.inner.step_job(events, ctx)
    }
}

/// Policy configuring the 3-stage prefix-preserving `ContextCompactor`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompactionPolicy {
    /// Stage 1a: tool outputs exceeding this length spill immediately to `blob://sha256/...` at ingestion time.
    pub max_tool_result_chars: usize,
    /// Stage 1b: medium tool outputs older than `protected_tail_turns` elided only on quantized checkpoints.
    pub medium_tool_elide_chars: usize,
    /// Stage 1b: quantized turn interval (`>= 12`) between retroactive elisions so intermediate prefixes stay byte-identical.
    pub checkpoint_interval_turns: u32,
    /// Stage 2: maximum context window size in characters before `summary_trigger_ratio` triggers middle batch summary.
    pub max_context_chars: usize,
    /// Stage 2: high-water ratio (e.g. `0.80`) triggering a single middle-span summary.
    pub summary_trigger_ratio: f32,
    /// Stage 3: recent tail turns protected from retroactive elision and middle batch summaries.
    pub protected_tail_turns: u32,
}

impl Default for CompactionPolicy {
    fn default() -> Self {
        Self {
            max_tool_result_chars: 16_384,
            medium_tool_elide_chars: 2_048,
            checkpoint_interval_turns: 12,
            max_context_chars: 200_000,
            summary_trigger_ratio: 0.80,
            protected_tail_turns: 6,
        }
    }
}

impl CompactionPolicy {
    pub fn effective_checkpoint_interval(&self) -> u32 {
        self.checkpoint_interval_turns.max(12)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PinPolicy {
    FrozenHead,
    Normal,
    ProtectedFromCompaction,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TranscriptTurn {
    SystemHead {
        text: String,
    },
    Assistant {
        text: String,
    },
    ToolUse {
        call_id: String,
        tool: String,
        args_json: String,
    },
    ToolResult {
        call_id: String,
        content: String,
        blob_ref: Option<String>,
    },
    Steer {
        directive: String,
    },
    MiddleSummary {
        summarized_entries: usize,
        summary: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptEntry {
    pub turn_no: u32,
    pub pin: PinPolicy,
    pub turn: TranscriptTurn,
}

impl TranscriptEntry {
    pub fn rendered(&self) -> String {
        match &self.turn {
            TranscriptTurn::SystemHead { text } => format!("[SYSTEM] {text}"),
            TranscriptTurn::Assistant { text } => format!("[ASSISTANT] {text}"),
            TranscriptTurn::ToolUse {
                call_id,
                tool,
                args_json,
            } => format!("[TOOL_USE id={call_id} tool={tool}] {args_json}"),
            TranscriptTurn::ToolResult {
                call_id, content, ..
            } => format!("[TOOL_RESULT id={call_id}] {content}"),
            TranscriptTurn::Steer { directive } => format!("[STEER] {directive}"),
            TranscriptTurn::MiddleSummary {
                summarized_entries,
                summary,
            } => format!("[BATCH_SUMMARY count={summarized_entries}] {summary}"),
        }
    }
}

/// 3-stage prefix-preserving multi-turn context compactor.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContextCompactor {
    policy: CompactionPolicy,
    entries: Vec<TranscriptEntry>,
    blobs: BTreeMap<String, String>,
    turn_counter: u32,
}

impl ContextCompactor {
    pub fn new(policy: CompactionPolicy, system_head: impl Into<String>) -> Self {
        let head = TranscriptEntry {
            turn_no: 0,
            pin: PinPolicy::FrozenHead,
            turn: TranscriptTurn::SystemHead {
                text: system_head.into(),
            },
        };
        Self {
            policy,
            entries: vec![head],
            blobs: BTreeMap::new(),
            turn_counter: 0,
        }
    }

    pub fn entries(&self) -> &[TranscriptEntry] {
        &self.entries
    }

    pub fn blobs(&self) -> &BTreeMap<String, String> {
        &self.blobs
    }

    pub fn turn_counter(&self) -> u32 {
        self.turn_counter
    }

    pub fn render_prompt(&self) -> String {
        self.entries
            .iter()
            .map(TranscriptEntry::rendered)
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn total_chars(&self) -> usize {
        self.entries.iter().map(|e| e.rendered().len()).sum()
    }

    pub fn append_assistant(&mut self, text: impl Into<String>) {
        self.turn_counter = self.turn_counter.saturating_add(1);
        self.entries.push(TranscriptEntry {
            turn_no: self.turn_counter,
            pin: PinPolicy::Normal,
            turn: TranscriptTurn::Assistant { text: text.into() },
        });
        self.maybe_compact();
    }

    /// Appends a `ToolUse` without incrementing `turn_counter` until its paired `ToolResult` arrives,
    /// or pairs cleanly across adjacent entries.
    pub fn append_tool_use(
        &mut self,
        call_id: impl Into<String>,
        tool: impl Into<String>,
        args_json: impl Into<String>,
    ) {
        let next_turn = self.turn_counter.saturating_add(1);
        self.entries.push(TranscriptEntry {
            turn_no: next_turn,
            pin: PinPolicy::Normal,
            turn: TranscriptTurn::ToolUse {
                call_id: call_id.into(),
                tool: tool.into(),
                args_json: args_json.into(),
            },
        });
    }

    /// Stage 1a: spills oversized tool outputs immediately to `blob://sha256/{hex64}` at ingestion time.
    pub fn ingest_tool_result(
        &mut self,
        call_id: impl Into<String>,
        raw_output: impl Into<String>,
    ) {
        self.turn_counter = self.turn_counter.saturating_add(1);
        let call_id = call_id.into();
        let full = raw_output.into();
        let char_count = full.chars().count();
        let (content, blob_ref) = if char_count > self.policy.max_tool_result_chars {
            let uri = self.store_blob(&full);
            let preview_len = self.policy.max_tool_result_chars.min(256);
            let preview: String = full.chars().take(preview_len).collect();
            (
                format!("{preview}… [spilled {char_count} chars -> {uri}]"),
                Some(uri),
            )
        } else {
            (full, None)
        };
        self.entries.push(TranscriptEntry {
            turn_no: self.turn_counter,
            pin: PinPolicy::Normal,
            turn: TranscriptTurn::ToolResult {
                call_id,
                content,
                blob_ref,
            },
        });
        self.maybe_compact();
    }

    /// Stage 3: appends operator `Steer` directive at the current tail tagged `ProtectedFromCompaction`
    /// so arrival causes zero prefix-cache invalidation.
    pub fn append_steer(&mut self, directive: impl Into<String>) {
        self.entries.push(TranscriptEntry {
            turn_no: self.turn_counter,
            pin: PinPolicy::ProtectedFromCompaction,
            turn: TranscriptTurn::Steer {
                directive: directive.into(),
            },
        });
    }

    /// Verifies that every `ToolUse` has a matching `ToolResult` and vice versa (`0` split pairs).
    pub fn has_intact_tool_pairs(&self) -> bool {
        let mut open_uses = Vec::new();
        for entry in &self.entries {
            match &entry.turn {
                TranscriptTurn::ToolUse { call_id, .. } => open_uses.push(call_id.as_str()),
                TranscriptTurn::ToolResult { call_id, .. } => {
                    if let Some(pos) = open_uses.iter().position(|id| *id == call_id.as_str()) {
                        open_uses.remove(pos);
                    } else {
                        return false;
                    }
                }
                _ => {}
            }
        }
        open_uses.is_empty()
    }

    fn store_blob(&mut self, content: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(content.as_bytes());
        let uri = format!("blob://sha256/{}", hex::encode(hasher.finalize()));
        self.blobs.insert(uri.clone(), content.to_owned());
        uri
    }

    fn maybe_compact(&mut self) {
        let interval = self.policy.effective_checkpoint_interval();
        let high_water = (self.policy.max_context_chars as f32) * self.policy.summary_trigger_ratio;
        let over_threshold = (self.total_chars() as f32) >= high_water;

        if self.turn_counter > 0 && (self.turn_counter.is_multiple_of(interval) || over_threshold) {
            self.run_quantized_elision();
        }
        if (self.total_chars() as f32) >= high_water {
            self.run_middle_batch_summary();
        }
    }

    /// Stage 1b: quantized retroactive elision of older medium tool results outside `protected_tail_turns`.
    fn run_quantized_elision(&mut self) {
        let min_protected_turn = self
            .turn_counter
            .saturating_sub(self.policy.protected_tail_turns);
        let mut to_store = Vec::new();
        for (idx, entry) in self.entries.iter().enumerate() {
            if entry.pin != PinPolicy::Normal || entry.turn_no > min_protected_turn {
                continue;
            }
            if let TranscriptTurn::ToolResult {
                content,
                blob_ref: None,
                ..
            } = &entry.turn
                && content.chars().count() > self.policy.medium_tool_elide_chars
            {
                to_store.push((idx, content.clone()));
            }
        }
        for (idx, raw) in to_store {
            let uri = self.store_blob(&raw);
            if let TranscriptTurn::ToolResult {
                content, blob_ref, ..
            } = &mut self.entries[idx].turn
            {
                *content = format!("[elided at checkpoint -> {uri}]");
                *blob_ref = Some(uri);
            }
        }
    }

    /// Stage 2 & Stage 3: summarizes a contiguous middle span while preserving `FrozenHead`,
    /// `ProtectedFromCompaction` steers, and paired `(ToolUse, ToolResult)` boundaries.
    fn run_middle_batch_summary(&mut self) {
        let head_end = self
            .entries
            .iter()
            .take_while(|e| e.pin == PinPolicy::FrozenHead)
            .count();
        let min_protected_turn = self
            .turn_counter
            .saturating_sub(self.policy.protected_tail_turns);
        let mut tail_start = self
            .entries
            .iter()
            .position(|e| e.turn_no > min_protected_turn && e.turn_no > 0)
            .unwrap_or(self.entries.len());

        // Stage 3c pair guard: never place `tail_start` between a `ToolUse` in the middle and its `ToolResult` in the tail!
        loop {
            if tail_start <= head_end || tail_start >= self.entries.len() {
                break;
            }
            let middle_uses: Vec<&str> = self.entries[head_end..tail_start]
                .iter()
                .filter_map(|e| match &e.turn {
                    TranscriptTurn::ToolUse { call_id, .. } => Some(call_id.as_str()),
                    _ => None,
                })
                .collect();
            let split_in_tail = self.entries[tail_start..].iter().any(|e| match &e.turn {
                TranscriptTurn::ToolResult { call_id, .. } => {
                    middle_uses.contains(&call_id.as_str())
                }
                _ => false,
            });
            if split_in_tail {
                // Pull the paired ToolUse out of the summarized span into the kept tail.
                tail_start -= 1;
            } else {
                break;
            }
        }

        if tail_start <= head_end + 1 {
            return;
        }

        let mut preserved_steers = Vec::new();
        let mut digest_parts = Vec::new();
        let mut summarized_count = 0usize;

        for entry in self.entries.drain(head_end..tail_start) {
            if entry.pin == PinPolicy::ProtectedFromCompaction {
                preserved_steers.push(entry);
            } else {
                summarized_count += 1;
                let snippet: String = entry.rendered().chars().take(64).collect();
                if digest_parts.len() < 8 {
                    digest_parts.push(snippet);
                }
            }
        }

        if summarized_count > 0 {
            let summary_entry = TranscriptEntry {
                turn_no: min_protected_turn,
                pin: PinPolicy::Normal,
                turn: TranscriptTurn::MiddleSummary {
                    summarized_entries: summarized_count,
                    summary: digest_parts.join(" | "),
                },
            };
            let mut insert_seq = vec![summary_entry];
            insert_seq.extend(preserved_steers);
            self.entries.splice(head_end..head_end, insert_seq);
        } else if !preserved_steers.is_empty() {
            self.entries.splice(head_end..head_end, preserved_steers);
        }
    }
}
