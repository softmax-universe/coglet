//! Level 0.1 — `Actor`: pure deterministic event reactor, causal lineage, usage, alarms, and exceptions.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::adapter::{AdapterAction, AdapterError, AdapterRead, AdapterValue};
pub use crate::cell::{CodeTreeHash, CodeTreeHashError, CogAddr};

pub type EventId = String;
pub type CorrId = String;
pub type ActionId = String;
pub type ReqId = String;
pub type TimerId = String;
pub type AdapterId = String;
pub type CapName = String;
pub type ResourceName = String;
pub type CogletId = String;
pub type LaneId = String;
pub type SessionId = String;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RoleTag {
    Operator,
    Steward,
    Coordinator,
    Builder,
    Verifier,
    Replenisher,
    Judge,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthenticatedSender {
    pub addr: CogAddr,
    pub role: RoleTag,
    pub lane: Option<LaneId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event<P> {
    pub event_id: EventId,
    pub step: u64,
    pub logical_time: u64,
    pub seed: u64,
    pub sender: Option<AuthenticatedSender>,
    pub payload: P,
}

impl<In> Event<EventPayload<In>> {
    pub fn msg(
        event_id: impl Into<String>,
        step: u64,
        logical_time: u64,
        seed: u64,
        sender: Option<AuthenticatedSender>,
        msg: In,
    ) -> Self {
        Self {
            event_id: event_id.into(),
            step,
            logical_time,
            seed,
            sender,
            payload: EventPayload::Msg(msg),
        }
    }

    pub fn timer(
        event_id: impl Into<String>,
        step: u64,
        logical_time: u64,
        seed: u64,
        timer_id: impl Into<String>,
    ) -> Self {
        Self {
            event_id: event_id.into(),
            step,
            logical_time,
            seed,
            sender: None,
            payload: EventPayload::Timer {
                timer_id: timer_id.into(),
                logical_at: logical_time,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LlmRequest {
    pub request_id: ReqId,
    pub correlation_id: CorrId,
    pub model_class: String,
    pub prompt_payload: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LlmTurn {
    pub output_text: String,
    pub structured: Option<serde_json::Value>,
    pub usage: Usage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Error)]
#[error("LLM error ({code}): {message}")]
pub struct LlmError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimerRequest {
    pub timer_id: TimerId,
    pub deliver_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum EventPayload<In> {
    Msg(In),
    AdapterEvent {
        adapter: AdapterId,
        capability: CapName,
        event_name: String,
        payload: AdapterValue,
    },
    ReadReply {
        correlation_id: CorrId,
        snapshot: u64,
        result: Result<AdapterValue, AdapterError>,
    },
    ActionOutcome {
        action_id: ActionId,
        correlation_id: CorrId,
        result: Result<AdapterValue, AdapterError>,
    },
    ActionRejected {
        action_id: ActionId,
        correlation_id: CorrId,
        error: AdapterError,
    },
    MessageUndelivered {
        target: CogAddr,
        correlation_id: Option<CorrId>,
        reason: String,
    },
    LlmReply {
        request_id: ReqId,
        correlation_id: CorrId,
        reply: Result<LlmTurn, LlmError>,
    },
    Timer {
        timer_id: TimerId,
        logical_at: u64,
    },
}

impl<In> EventPayload<In> {
    pub fn filter_map_msg<In2>(
        &self,
        f: impl FnOnce(&In) -> Option<In2>,
    ) -> Option<EventPayload<In2>> {
        match self {
            Self::Msg(m) => f(m).map(EventPayload::Msg),
            Self::AdapterEvent {
                adapter,
                capability,
                event_name,
                payload,
            } => Some(EventPayload::AdapterEvent {
                adapter: adapter.clone(),
                capability: capability.clone(),
                event_name: event_name.clone(),
                payload: payload.clone(),
            }),
            Self::ReadReply {
                correlation_id,
                snapshot,
                result,
            } => Some(EventPayload::ReadReply {
                correlation_id: correlation_id.clone(),
                snapshot: *snapshot,
                result: result.clone(),
            }),
            Self::ActionOutcome {
                action_id,
                correlation_id,
                result,
            } => Some(EventPayload::ActionOutcome {
                action_id: action_id.clone(),
                correlation_id: correlation_id.clone(),
                result: result.clone(),
            }),
            Self::ActionRejected {
                action_id,
                correlation_id,
                error,
            } => Some(EventPayload::ActionRejected {
                action_id: action_id.clone(),
                correlation_id: correlation_id.clone(),
                error: error.clone(),
            }),
            Self::MessageUndelivered {
                target,
                correlation_id,
                reason,
            } => Some(EventPayload::MessageUndelivered {
                target: target.clone(),
                correlation_id: correlation_id.clone(),
                reason: reason.clone(),
            }),
            Self::LlmReply {
                request_id,
                correlation_id,
                reply,
            } => Some(EventPayload::LlmReply {
                request_id: request_id.clone(),
                correlation_id: correlation_id.clone(),
                reply: reply.clone(),
            }),
            Self::Timer {
                timer_id,
                logical_at,
            } => Some(EventPayload::Timer {
                timer_id: timer_id.clone(),
                logical_at: *logical_at,
            }),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageCtx {
    pub lineage_id: Option<String>,
    pub variant_tag: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpendProvenance {
    ProvenComplete { gateway_receipts: u32 },
    IncompleteUnknown { reason: String },
}

impl SpendProvenance {
    pub fn is_proven_complete(&self) -> bool {
        matches!(self, Self::ProvenComplete { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub tokens_in: u64,
    pub cached_tokens_in: u64,
    pub tokens_out: u64,
    pub micro_usd: Option<u64>,
    pub active_work_ms: u64,
    pub provenance: SpendProvenance,
}

impl Usage {
    pub fn zero_proven() -> Self {
        Self {
            tokens_in: 0,
            cached_tokens_in: 0,
            tokens_out: 0,
            micro_usd: Some(0),
            active_work_ms: 0,
            provenance: SpendProvenance::ProvenComplete {
                gateway_receipts: 0,
            },
        }
    }

    pub fn cache_hit_ratio(&self) -> f32 {
        if self.tokens_in == 0 {
            0.0
        } else {
            (self.cached_tokens_in.min(self.tokens_in) as f32) / (self.tokens_in as f32)
        }
    }

    pub fn total_tokens(&self) -> u64 {
        self.tokens_in.saturating_add(self.tokens_out)
    }

    pub fn accumulate(&mut self, other: &Self) {
        self.tokens_in = self.tokens_in.saturating_add(other.tokens_in);
        self.cached_tokens_in = self.cached_tokens_in.saturating_add(other.cached_tokens_in);
        self.tokens_out = self.tokens_out.saturating_add(other.tokens_out);
        self.active_work_ms = self.active_work_ms.saturating_add(other.active_work_ms);
        self.micro_usd = match (self.micro_usd, other.micro_usd) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            _ => None,
        };
        self.provenance = match (&self.provenance, &other.provenance) {
            (
                SpendProvenance::ProvenComplete {
                    gateway_receipts: a,
                },
                SpendProvenance::ProvenComplete {
                    gateway_receipts: b,
                },
            ) => SpendProvenance::ProvenComplete {
                gateway_receipts: a.saturating_add(*b),
            },
            (SpendProvenance::IncompleteUnknown { reason }, _)
            | (_, SpendProvenance::IncompleteUnknown { reason }) => {
                SpendProvenance::IncompleteUnknown {
                    reason: reason.clone(),
                }
            }
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AlarmSeverity {
    Info,
    Warning,
    Critical,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlarmKind {
    PatchRejected,
    TopologyRejected,
    GrantDenied,
    ProbationException,
    CircuitTripped,
    CostUnderestimationDrift,
    ValuePerMtokRegression,
    Custom(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alarm {
    pub source: CogAddr,
    pub severity: AlarmSeverity,
    pub kind: AlarmKind,
    pub summary: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExceptionKind {
    InvariantViolation,
    CorruptState,
    AdapterContractBreach,
    StepTimeout,
    WasmTrap,
    OutOfMemory,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Error)]
#[error("actor exception ({kind:?}, retryable={retryable}): {message}")]
pub struct ActorException {
    pub kind: ExceptionKind,
    pub message: String,
    pub retryable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Telemetry {
    UsageMetric {
        lineage: LineageCtx,
        coglet_id: CogletId,
        code_rev: CodeTreeHash,
        usage: Usage,
    },
    AuditLog {
        level: LogLevel,
        message: String,
        fields: BTreeMap<String, serde_json::Value>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effects<Out> {
    pub outputs: Vec<Out>,
    pub alarms: Vec<Alarm>,
    pub adapter_reads: Vec<AdapterRead>,
    pub adapter_actions: Vec<AdapterAction>,
    pub llm_requests: Vec<LlmRequest>,
    pub timers: Vec<TimerRequest>,
    pub telemetry: Vec<Telemetry>,
}

impl<Out> Default for Effects<Out> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Out> Effects<Out> {
    pub fn new() -> Self {
        Self {
            outputs: Vec::new(),
            alarms: Vec::new(),
            adapter_reads: Vec::new(),
            adapter_actions: Vec::new(),
            llm_requests: Vec::new(),
            timers: Vec::new(),
            telemetry: Vec::new(),
        }
    }

    pub fn with_outputs(outputs: Vec<Out>) -> Self {
        Self {
            outputs,
            ..Self::new()
        }
    }

    pub fn map_outputs<O2>(self, mut f: impl FnMut(Out) -> O2) -> Effects<O2> {
        Effects {
            outputs: self.outputs.into_iter().map(&mut f).collect(),
            alarms: self.alarms,
            adapter_reads: self.adapter_reads,
            adapter_actions: self.adapter_actions,
            llm_requests: self.llm_requests,
            timers: self.timers,
            telemetry: self.telemetry,
        }
    }

    pub fn absorb_side_effects<O2>(&mut self, other: Effects<O2>) -> Vec<O2> {
        self.alarms.extend(other.alarms);
        self.adapter_reads.extend(other.adapter_reads);
        self.adapter_actions.extend(other.adapter_actions);
        self.llm_requests.extend(other.llm_requests);
        self.timers.extend(other.timers);
        self.telemetry.extend(other.telemetry);
        other.outputs
    }
}

#[derive(Clone, Debug)]
pub struct StepContext {
    addr: CogAddr,
    step: u64,
    logical_time: u64,
    seed: u64,
    call_index: u32,
    data: BTreeMap<String, Vec<u8>>,
}

impl StepContext {
    pub fn new(
        addr: CogAddr,
        step: u64,
        logical_time: u64,
        seed: u64,
        data: BTreeMap<String, Vec<u8>>,
    ) -> Self {
        Self {
            addr,
            step,
            logical_time,
            seed,
            call_index: 0,
            data,
        }
    }

    pub fn addr(&self) -> &CogAddr {
        &self.addr
    }
    pub fn step(&self) -> u64 {
        self.step
    }
    pub fn logical_time(&self) -> u64 {
        self.logical_time
    }
    pub fn seed(&self) -> u64 {
        self.seed
    }
    pub fn call_index(&self) -> u32 {
        self.call_index
    }

    pub fn derive_id(domain: &str, seed: u64, step: u64, call_index: u32) -> String {
        let mut hasher = Sha256::new();
        hasher.update(domain.as_bytes());
        hasher.update([0u8]);
        hasher.update(seed.to_be_bytes());
        hasher.update(step.to_be_bytes());
        hasher.update(call_index.to_be_bytes());
        hex::encode(&hasher.finalize()[..16])
    }

    pub fn next_deterministic_id(&mut self, domain: &str) -> String {
        let idx = self.call_index;
        self.call_index = self.call_index.saturating_add(1);
        Self::derive_id(domain, self.seed, self.step, idx)
    }

    pub fn read_data(&self, path: &str) -> Option<&[u8]> {
        self.data.get(path).map(Vec::as_slice)
    }

    pub fn write_data(&mut self, path: impl Into<String>, bytes: Vec<u8>) {
        self.data.insert(path.into(), bytes);
    }

    pub fn remove_data(&mut self, path: &str) -> Option<Vec<u8>> {
        self.data.remove(path)
    }

    pub fn total_data_bytes(&self) -> u64 {
        self.data
            .iter()
            .map(|(k, v)| (k.len() + v.len()) as u64)
            .sum()
    }

    pub fn into_data(self) -> BTreeMap<String, Vec<u8>> {
        self.data
    }
}

pub trait Actor {
    type In;
    type Out;

    fn handle(
        &mut self,
        events: &[Event<EventPayload<Self::In>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<Self::Out>, ActorException>;
}
