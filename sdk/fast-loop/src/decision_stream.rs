//! Deterministic, nonblocking decision-model guest helper (mock-backend slice).
//!
//! `decide.step` is staged through the ordinary action path, not `llm.complete`
//! or a new ABI import. The embedding adapter records `decide.result` events
//! (including their authenticated source) for replay. Frames are opaque references;
//! Structured observations are bounded integer-profile maps passed directly to the
//! same backend path. This helper never calls a model or performs network I/O.
//! Reports always go to the router: only the router owns presence holds/check-ins.
use coglet_guest_rust::{Action, Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const MAX_TEXT: usize = 4096;
const MAX_ACTIONS: usize = 32;
const MAX_NOTES: usize = 15;

#[derive(Debug, Clone)]
pub struct Config {
    pub coglet: String,
    /// Authenticated event sources, supplied by the embedding product, not payloads.
    pub control_source: String,
    /// Supplies frames or structured state, sharing one monotonic seq/revision.
    pub observation_source: String,
    pub backend_source: String,
    pub state_path: String,
    /// Positive dispatch budget for inputs, releases and reports (microseconds).
    pub action_timeout_us: u64,
    /// Exact allowed inputs. Host grants remain authoritative at every emit.
    pub allowed_inputs: BTreeSet<Input>,
    /// Write the recent episodic notes every K thoughts; zero disables writes.
    pub memory_every: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Adaptive,
    Instant,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionGoal {
    pub instruction: String,
    pub profile: String,
    pub mode: Mode,
    #[serde(default = "default_budget")]
    pub budget_ms: u32,
}
fn default_budget() -> u32 {
    200
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Device {
    Keyboard,
    Pointer,
    Controller,
}
impl Device {
    fn capability(&self) -> &'static str {
        match self {
            Self::Keyboard => "act.keyboard",
            Self::Pointer => "act.pointer",
            Self::Controller => "act.controller",
        }
    }
}
/// A discrete held key/button. Continuous axes and pointer motion are out of scope.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub device: Device,
    pub name: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputAction {
    pub input: Input,
    pub pressed: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionReport {
    pub progress: String,
    pub stuck: bool,
    pub help: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionResult {
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    pub actions: Vec<InputAction>,
    pub thought: Option<String>,
    pub report: Option<DecisionReport>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    /// Monotonic within one observation source, across goal changes.
    pub seq: u64,
    pub frame_ref: String,
}
/// Local helper payload, not a frozen adapter protocol. `state` is a nonempty
/// text-keyed map of null/bool/text/integer/array/map values. No pixels are made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructuredState {
    pub revision: u64,
    pub state: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Observation {
    Frame(Frame),
    State(StructuredState),
}
impl Observation {
    pub fn revision(&self) -> u64 {
        match self {
            Self::Frame(f) => f.seq,
            Self::State(s) => s.revision,
        }
    }
    fn matches(&self, result: &DecisionResult) -> bool {
        match self {
            Self::Frame(f) => {
                result.frame_ref.as_ref() == Some(&f.frame_ref) && result.revision.is_none()
            }
            Self::State(s) => result.revision == Some(s.revision) && result.frame_ref.is_none(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pending {
    pub request_id: String,
    /// Retains the legacy storage key; may now hold either observation kind.
    pub frame: Observation,
    pub deadline: u64,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct State {
    pub goal: Option<DecisionGoal>,
    pub latest: Option<Observation>,
    pub last_seq: Option<u64>,
    pub pending: Option<Pending>,
    pub held: BTreeSet<Input>,
    pub notes: Vec<String>,
    pub thoughts_since_write: u32,
    /// Counts superseded/old observations of either kind (legacy storage key).
    pub dropped_frames: u64,
}

pub struct DecisionModelCoglet {
    pub config: Config,
}
impl DecisionModelCoglet {
    pub fn load<H: Host>(&self, ctx: &mut Context<'_, H>) -> Result<State, HostError> {
        match ctx.read_file(&self.config.state_path)? {
            Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| HostError::InvalidArgument),
            None => Ok(State::default()),
        }
    }

    /// One transactional runtime step. A trusted stop/kill anywhere in the batch
    /// dominates everything else, including results and goals in that same batch.
    /// Failed emits return an error: the runtime must roll back the whole wake,
    /// as it does for other guest helpers. A host refusal is never a release ACK.
    pub fn wake<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        events: &[Event],
    ) -> Result<(), HostError> {
        let mut state = self.load(ctx)?;
        if events.iter().any(|e| {
            e.source == self.config.control_source
                && matches!(e.kind.as_str(), "decision.stop" | "decision.kill")
        }) {
            self.release(ctx, &mut state)?;
            state.goal = None;
            state.pending = None;
            state.latest = None;
        } else {
            for event in events
                .iter()
                .filter(|e| e.source == self.config.control_source && e.kind == "decision.goal")
            {
                let goal: DecisionGoal = decode(event)?;
                if !text(&goal.instruction) || !text(&goal.profile) || goal.budget_ms == 0 {
                    return Err(HostError::InvalidArgument);
                }
                self.release(ctx, &mut state)?;
                state.goal = Some(goal);
                state.pending = None;
                state.latest = None;
                state.notes.clear();
                state.thoughts_since_write = 0;
            }
            // Observe the entire batch before considering results: an old result
            // cannot act merely because it precedes a newer frame in this wake.
            for event in events.iter().filter(|e| {
                e.source == self.config.observation_source
                    && matches!(e.kind.as_str(), "observe.frame" | "observe.state")
            }) {
                let frame = if event.kind == "observe.frame" {
                    let frame: Frame = decode(event)?;
                    if !text(&frame.frame_ref) {
                        return Err(HostError::InvalidArgument);
                    }
                    Observation::Frame(frame)
                } else {
                    // Bound and validate CBOR before recursive JSON conversion.
                    validate_state(event)?;
                    Observation::State(decode(event)?)
                };
                // Both observation kinds share one monotonic source revision.
                if state.last_seq.is_some_and(|seq| frame.revision() <= seq) {
                    state.dropped_frames = state.dropped_frames.saturating_add(1);
                    continue;
                }
                state.last_seq = Some(frame.revision());
                if state.goal.is_some() && state.latest.replace(frame).is_some() {
                    state.dropped_frames = state.dropped_frames.saturating_add(1);
                }
            }
            for event in events
                .iter()
                .filter(|e| e.source == self.config.backend_source && e.kind == "decide.result")
            {
                // Foreign, duplicate and malformed replies cannot unlock a request.
                let Ok(result) = decode::<DecisionResult>(event) else {
                    continue;
                };
                let Some(pending) = state.pending.as_ref() else {
                    continue;
                };
                if result.request_id != pending.request_id || !pending.frame.matches(&result) {
                    continue;
                }
                let current = state.latest.as_ref() == Some(&pending.frame);
                let fresh = current && ctx.logical_time < pending.deadline;
                state.pending = None;
                // Even an expired/invalid result consumes its original frame;
                // never re-request the same stale capture after terminal failure.
                if current {
                    state.latest = None;
                }
                if fresh {
                    self.apply(ctx, &mut state, result)?;
                }
            }
            if state
                .pending
                .as_ref()
                .is_some_and(|p| ctx.logical_time >= p.deadline)
            {
                let expired = state.pending.take().expect("pending checked");
                if state.latest.as_ref() == Some(&expired.frame) {
                    state.latest = None;
                }
            }
            if state.pending.is_none()
                && let (Some(goal), Some(frame)) = (&state.goal, &state.latest)
            {
                let deadline = ctx
                    .logical_time
                    .checked_add(u64::from(goal.budget_ms) * 1000)
                    .ok_or(HostError::InvalidArgument)?;
                let mut args = json!({
                    "profile":goal.profile, "instruction":goal.instruction,
                    "mode":goal.mode, "budget_ms":goal.budget_ms,
                    "notes":state.notes
                });
                match frame {
                    Observation::Frame(f) => args["frames"] = json!([f]),
                    Observation::State(s) => {
                        args["state"] = json!(s.state);
                        args["revision"] = json!(s.revision);
                    }
                }
                let id = self.emit(ctx, "decide.step", args, deadline)?;
                state.pending = Some(Pending {
                    request_id: id,
                    frame: frame.clone(),
                    deadline,
                });
            }
        }
        ctx.write_file(
            &self.config.state_path,
            &serde_json::to_vec(&state).map_err(|e| HostError::Encoding(e.to_string()))?,
        )
    }

    fn apply<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        state: &mut State,
        result: DecisionResult,
    ) -> Result<(), HostError> {
        // Validate the whole model output before staging any action.
        if result.actions.len() > MAX_ACTIONS
            || result
                .actions
                .iter()
                .any(|a| !self.config.allowed_inputs.contains(&a.input))
            || result.thought.as_ref().is_some_and(|s| !text(s))
            || result
                .report
                .as_ref()
                .is_some_and(|r| !text(&r.progress) || r.help.as_ref().is_some_and(|s| !text(s)))
        {
            return Ok(());
        }
        for action in result.actions {
            let mut args = json!({"input":action.input.name, "pressed":action.pressed});
            if let Some(frame_ref) = &result.frame_ref {
                args["frame_ref"] = json!(frame_ref);
            } else if let Some(revision) = result.revision {
                args["revision"] = json!(revision);
            }
            self.emit(
                ctx,
                action.input.device.capability(),
                args,
                self.action_deadline(ctx.logical_time)?,
            )?;
            if action.pressed {
                state.held.insert(action.input);
            } else {
                state.held.remove(&action.input);
            }
        }
        if let Some(thought) = result.thought {
            if state.notes.len() == MAX_NOTES {
                // The oldest note is unwritten once the entire window was
                // added since the last write. Flush before eviction even when
                // K exceeds the window; zero must still disable all writes.
                if self.config.memory_every > 0 && state.thoughts_since_write >= MAX_NOTES as u32 {
                    self.emit(
                        ctx,
                        "memory.write",
                        json!({"notes":state.notes}),
                        self.action_deadline(ctx.logical_time)?,
                    )?;
                    state.thoughts_since_write = 0;
                }
                state.notes.remove(0);
            }
            state.notes.push(thought);
            state.thoughts_since_write = state.thoughts_since_write.saturating_add(1);
            if self.config.memory_every > 0
                && state.thoughts_since_write >= self.config.memory_every
            {
                self.emit(
                    ctx,
                    "memory.write",
                    json!({"notes":state.notes}),
                    self.action_deadline(ctx.logical_time)?,
                )?;
                state.thoughts_since_write = 0;
            }
        }
        if let Some(report) = result.report {
            self.emit(
                ctx,
                "decision.report",
                serde_json::to_value(&report).map_err(|e| HostError::Encoding(e.to_string()))?,
                self.action_deadline(ctx.logical_time)?,
            )?;
            if report.stuck || report.help.is_some() {
                // Presence requests bypass holds; the report itself does not.
                self.emit(
                    ctx,
                    "attention.request",
                    json!({"urgency":"high",
                    "reason":report.help.unwrap_or(report.progress)}),
                    self.action_deadline(ctx.logical_time)?,
                )?;
            }
        }
        Ok(())
    }

    fn release<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        state: &mut State,
    ) -> Result<(), HostError> {
        for input in &state.held {
            self.emit(
                ctx,
                input.device.capability(),
                json!({"input":input.name,"pressed":false}),
                self.action_deadline(ctx.logical_time)?,
            )?;
        }
        state.held.clear();
        Ok(())
    }
    fn action_deadline(&self, now: u64) -> Result<u64, HostError> {
        if self.config.action_timeout_us == 0 {
            return Err(HostError::InvalidArgument);
        }
        now.checked_add(self.config.action_timeout_us)
            .ok_or(HostError::InvalidArgument)
    }
    fn emit<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        capability: &str,
        args: Value,
        deadline: u64,
    ) -> Result<String, HostError> {
        let id = ctx.next_id()?;
        let args = crate::json_map_to_cbor(args.as_object().ok_or(HostError::InvalidArgument)?)?;
        ctx.emit(&Action {
            id: id.clone(),
            coglet: self.config.coglet.clone(),
            capability: capability.into(),
            args,
            deadline,
            correlation_id: id.clone(),
        })?;
        Ok(id)
    }
}
/// Structured payload bounds, checked on borrowed CBOR before JSON allocation.
/// Bytes are a conservative CBOR upper bound (nine bytes per scalar/container
/// header plus UTF-8 text), including keys and the revision envelope.
pub const MAX_STATE_BYTES: usize = 16 * 1024;
pub const MAX_STATE_NODES: usize = 1024;
pub const MAX_STATE_DEPTH: usize = 8;
fn validate_state(event: &Event) -> Result<(), HostError> {
    use coglet_types::Value as Cbor;
    if event.payload.len() != 2
        || !matches!(event.payload.get("state"), Some(Cbor::Map(m)) if !m.is_empty())
        || !matches!(event.payload.get("revision"), Some(Cbor::Integer(i))
            if u64::try_from(i128::from(*i)).is_ok())
    {
        return Err(HostError::InvalidArgument);
    }
    let mut nodes = 0;
    let mut bytes = 0;
    for (key, value) in &event.payload {
        bytes += key.len() + 9;
        bounded_value(value, 0, &mut nodes, &mut bytes)?;
    }
    Ok(())
}
fn bounded_value(
    value: &coglet_types::Value,
    depth: usize,
    nodes: &mut usize,
    bytes: &mut usize,
) -> Result<(), HostError> {
    use coglet_types::Value as Cbor;
    *nodes += 1;
    *bytes += 9;
    if depth > MAX_STATE_DEPTH || *nodes > MAX_STATE_NODES || *bytes > MAX_STATE_BYTES {
        return Err(HostError::InvalidArgument);
    }
    match value {
        Cbor::Null | Cbor::Bool(_) => {}
        Cbor::Integer(i)
            if u64::try_from(i128::from(*i)).is_ok() || i64::try_from(i128::from(*i)).is_ok() => {}
        Cbor::Text(s) if s.len() <= MAX_TEXT => *bytes += s.len(),
        Cbor::Array(items) => {
            for item in items {
                bounded_value(item, depth + 1, nodes, bytes)?;
            }
        }
        Cbor::Map(entries) => {
            let mut keys = BTreeSet::new();
            for (key, value) in entries {
                let Cbor::Text(name) = key else {
                    return Err(HostError::InvalidArgument);
                };
                bounded_value(key, depth + 1, nodes, bytes)?;
                if !keys.insert(name) {
                    return Err(HostError::InvalidArgument);
                }
                bounded_value(value, depth + 1, nodes, bytes)?;
            }
        }
        _ => return Err(HostError::InvalidArgument),
    }
    if *bytes > MAX_STATE_BYTES {
        return Err(HostError::InvalidArgument);
    }
    Ok(())
}
fn text(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_TEXT
}
fn decode<T: serde::de::DeserializeOwned>(event: &Event) -> Result<T, HostError> {
    let payload = crate::cbor_map_to_json(&event.payload)?;
    serde_json::from_value(payload).map_err(|_| HostError::InvalidArgument)
}
