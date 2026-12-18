//! Trace-grounded guarded skill capsules (idea #649, offline compiler + pure executor).
//!
//! A verified recorded span list is compiled into inert, bounded data: typed parameter
//! slots, deterministic action steps with outcome guards, and explicit residual steps.
//! The executor is a pure function of (capsule, state, supplied outcome/tick record):
//! it never runs shell/eval, calls no model, touches no files or database and applies
//! no patch. A guard trip yields a `Fallback` request naming the pinned source skill
//! digest. Promotion stays with the existing Factory Candidate/build/signature gates.
use super::{capability::SkillArgument, executive::bad};
use coglet_guest_rust::HostError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, HostError>;
pub const VERSION: &str = "capsule.v1";
pub const MAX_STEPS: usize = 16;
pub const MAX_SLOTS: usize = 8;
pub const MAX_ARGS: usize = 8;
pub const MAX_TEXT: usize = 256;
pub const MAX_TIMEOUT_TICKS: u64 = 1 << 20;
pub const MAX_CAPSULE_BYTES: usize = 8192;
pub const MAX_TRACE_BYTES: usize = 16384;
const MAX_INPUTS: usize = 64;
const SUCCEEDED: &str = "succeeded";

/// Scalar type of a slot or guarded output field.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Boolean,
    Integer,
    Text,
}
fn kind(v: &SkillArgument) -> Kind {
    match v {
        SkillArgument::Boolean(_) => Kind::Boolean,
        SkillArgument::Integer(_) => Kind::Integer,
        SkillArgument::Text(_) => Kind::Text,
    }
}
fn text_ok(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
fn name(s: &str) -> bool {
    text_ok(s, 64)
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}
fn hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn arg_ok(v: &SkillArgument) -> bool {
    !matches!(v, SkillArgument::Text(s) if s.len() > MAX_TEXT || s.chars().any(char::is_control))
}
fn digest<T: Serialize>(tag: &str, value: &T) -> Result<String> {
    let mut h = Sha256::new();
    h.update(tag.as_bytes());
    h.update([0]);
    h.update(serde_json::to_vec(value).map_err(|_| bad())?);
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Recorded result of one span.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Observed {
    pub status: String,
    pub fields: BTreeMap<String, SkillArgument>,
}
/// One recorded span. `instruction` marks a judgment step that stays residual.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub id: String,
    pub action: String,
    #[serde(default)]
    pub instruction: Option<String>,
    pub args: BTreeMap<String, SkillArgument>,
    pub outcome: Observed,
}
/// `(action, arg)` position whose literal is fixed by the source skill itself.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConstantDecl {
    pub action: String,
    pub arg: String,
}
/// Verified archived invocation. `digest` must equal `Trace::compute_digest`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Trace {
    pub skill_digest: String,
    pub params: BTreeMap<String, SkillArgument>,
    pub constants: Vec<ConstantDecl>,
    pub spans: Vec<Span>,
    pub timeout_ticks: u64,
    pub digest: String,
}
impl Trace {
    pub fn compute_digest(&self) -> Result<String> {
        digest(
            "capsule-trace-v1",
            &(
                &self.skill_digest,
                &self.params,
                &self.constants,
                &self.spans,
                self.timeout_ticks,
            ),
        )
    }
    /// Recorder-side helper: stamp the digest over the current content.
    pub fn seal(mut self) -> Result<Self> {
        self.digest = self.compute_digest()?;
        Ok(self)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Binding {
    Slot(String),
    Output { step: String, field: String },
    Const(SkillArgument),
}
/// Deterministic guard: required status and typed fields of the observed outcome.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    pub status: String,
    pub fields: BTreeMap<String, Kind>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: String,
    pub action: String,
    pub instruction: Option<String>,
    pub args: BTreeMap<String, Binding>,
    pub expect: Expect,
}
/// Inert capsule data. No method applies, installs or executes it outside `step`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Capsule {
    pub version: String,
    pub skill_digest: String,
    pub trace_digest: String,
    pub timeout_ticks: u64,
    pub slots: BTreeMap<String, Kind>,
    pub steps: Vec<Step>,
    pub digest: String,
}
impl Capsule {
    /// Content identity; also lets tests forge a validly-digested capsule.
    pub fn compute_digest(&self) -> Result<String> {
        digest(
            "capsule-v1",
            &(
                &self.version,
                &self.skill_digest,
                &self.trace_digest,
                self.timeout_ticks,
                &self.slots,
                &self.steps,
            ),
        )
    }
    /// Parse and fully validate an externally supplied capsule.
    pub fn from_json(text: &str) -> Result<Self> {
        if text.len() > MAX_CAPSULE_BYTES {
            return Err(HostError::ResourceExhausted);
        }
        let capsule: Self = serde_json::from_str(text).map_err(|_| bad())?;
        capsule.validate()?;
        Ok(capsule)
    }
    pub fn to_json(&self) -> Result<String> {
        let text = serde_json::to_string(self).map_err(|_| bad())?;
        if text.len() > MAX_CAPSULE_BYTES {
            return Err(HostError::ResourceExhausted);
        }
        Ok(text)
    }
    pub fn validate(&self) -> Result<()> {
        let ok = self.version == VERSION
            && hex64(&self.skill_digest)
            && hex64(&self.trace_digest)
            && (1..=MAX_TIMEOUT_TICKS).contains(&self.timeout_ticks)
            && !self.slots.is_empty()
            && self.slots.len() <= MAX_SLOTS
            && self.slots.keys().all(|k| name(k))
            && (2..=MAX_STEPS).contains(&self.steps.len());
        if !ok {
            return Err(bad());
        }
        let mut seen: BTreeMap<&str, &Expect> = BTreeMap::new();
        for step in &self.steps {
            let step_ok = name(&step.id)
                && name(&step.action)
                && step.instruction.as_deref().is_none_or(|i| text_ok(i, 512))
                && step.args.len() <= MAX_ARGS
                && step.args.keys().all(|k| name(k))
                && name(&step.expect.status)
                && step.expect.fields.len() <= MAX_ARGS
                && step.expect.fields.keys().all(|k| name(k))
                && step.args.values().all(|b| match b {
                    Binding::Slot(s) => self.slots.contains_key(s),
                    Binding::Const(v) => arg_ok(v),
                    Binding::Output { step, field } => seen
                        .get(step.as_str())
                        .is_some_and(|e| e.fields.contains_key(field)),
                });
            if !step_ok || seen.insert(&step.id, &step.expect).is_some() {
                return Err(bad());
            }
        }
        if self.digest != self.compute_digest()? {
            return Err(bad());
        }
        self.to_json().map(|_| ())
    }
}

/// Compile one verified trace. Every literal must be traceable to exactly one slot,
/// one earlier observed output, or an explicitly declared source-skill constant;
/// anything else is a guessed/hardcoded binding and refuses the whole compile.
/// Trusted-local archive boundary. Implementations must resolve only supervisor-verified
/// completed recordings, never echo a trace supplied by the compile request. Content
/// hashes identify bytes, not authority. This mirrors the existing trace Store's caller
/// authentication contract; capsules still acquire no promotion/adapter authority.
pub trait Evidence {
    fn recorded_trace(&self, digest: &str) -> Result<Trace>;
    fn source_skill(&self, digest: &str) -> Result<SourceSkill>;
}

/// Bounded source-skill constant manifest, retained with the archived invocation.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SourceSkill {
    pub constants: BTreeMap<String, BTreeMap<String, SkillArgument>>,
}
impl SourceSkill {
    pub fn compute_digest(&self) -> Result<String> {
        digest("capsule-source-v1", self)
    }
}

pub fn compile(evidence: &impl Evidence, trace_digest: &str) -> Result<Capsule> {
    if !hex64(trace_digest) {
        return Err(bad());
    }
    let trace = evidence.recorded_trace(trace_digest)?;
    if trace.digest != trace_digest {
        return Err(bad());
    }
    if serde_json::to_vec(&trace).map_err(|_| bad())?.len() > MAX_TRACE_BYTES {
        return Err(HostError::ResourceExhausted);
    }
    let source = evidence.source_skill(&trace.skill_digest)?;
    if source.compute_digest()? != trace.skill_digest
        || source.constants.len() > MAX_STEPS
        || source.constants.iter().any(|(action, args)| {
            !name(action)
                || args.len() > MAX_ARGS
                || args.iter().any(|(arg, v)| !name(arg) || !arg_ok(v))
        })
    {
        return Err(bad());
    }
    let shape = hex64(&trace.skill_digest)
        && hex64(&trace.digest)
        && (1..=MAX_TIMEOUT_TICKS).contains(&trace.timeout_ticks)
        && trace.params.len() <= MAX_SLOTS
        && trace.params.iter().all(|(k, v)| name(k) && arg_ok(v))
        && (2..=MAX_STEPS).contains(&trace.spans.len())
        && trace.constants.len() <= MAX_STEPS * MAX_ARGS;
    if !shape {
        return Err(bad());
    }
    if trace.digest != trace.compute_digest()? {
        return Err(bad()); // unverified evidence
    }
    let mut declarations = std::collections::BTreeSet::new();
    for c in &trace.constants {
        if !name(&c.action)
            || !name(&c.arg)
            || !declarations.insert((&c.action, &c.arg))
            || !trace
                .spans
                .iter()
                .any(|s| s.action == c.action && s.args.contains_key(&c.arg))
        {
            return Err(bad());
        }
    }
    let mut slots = BTreeMap::new();
    let mut steps: Vec<Step> = Vec::new();
    for span in &trace.spans {
        let span_ok = name(&span.id)
            && name(&span.action)
            && span.instruction.as_deref().is_none_or(|i| text_ok(i, 512))
            && span.args.len() <= MAX_ARGS
            && span.args.keys().all(|k| name(k))
            && span.outcome.status == SUCCEEDED
            && span.outcome.fields.len() <= MAX_ARGS
            && span
                .outcome
                .fields
                .iter()
                .all(|(k, v)| name(k) && arg_ok(v))
            && !steps.iter().any(|s| s.id == span.id);
        if !span_ok {
            return Err(bad());
        }
        let mut args = BTreeMap::new();
        for (arg, value) in &span.args {
            if !arg_ok(value) {
                return Err(bad());
            }
            let declared = trace
                .constants
                .iter()
                .any(|c| c.action == span.action && &c.arg == arg);
            let mut found: Vec<Binding> = Vec::new();
            if declared {
                if source.constants.get(&span.action).and_then(|a| a.get(arg)) != Some(value) {
                    return Err(bad());
                }
                found.push(Binding::Const(value.clone()));
            } else {
                for (slot, v) in &trace.params {
                    if v == value {
                        found.push(Binding::Slot(slot.clone()));
                    }
                }
                for (prior, recorded) in steps.iter().zip(&trace.spans) {
                    for (field, v) in &recorded.outcome.fields {
                        if v == value {
                            found.push(Binding::Output {
                                step: prior.id.clone(),
                                field: field.clone(),
                            });
                        }
                    }
                }
            }
            // none: unparameterized hardcoded literal; several: guessed binding.
            let [binding] = <[Binding; 1]>::try_from(found).map_err(|_| bad())?;
            if let Binding::Slot(s) = &binding {
                slots.insert(s.clone(), kind(value));
            }
            args.insert(arg.clone(), binding);
        }
        steps.push(Step {
            id: span.id.clone(),
            action: span.action.clone(),
            instruction: span.instruction.clone(),
            args,
            expect: Expect {
                status: span.outcome.status.clone(),
                fields: span
                    .outcome
                    .fields
                    .iter()
                    .map(|(k, v)| (k.clone(), kind(v)))
                    .collect(),
            },
        });
    }
    let mut capsule = Capsule {
        version: VERSION.into(),
        skill_digest: trace.skill_digest.clone(),
        trace_digest: trace.digest.clone(),
        timeout_ticks: trace.timeout_ticks,
        slots,
        steps,
        digest: String::new(),
    };
    capsule.digest = capsule.compute_digest()?;
    capsule.validate()?;
    Ok(capsule)
}

/// Supplied outcome/tick record; the only inputs the executor consumes.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Outcome { step: String, observed: Observed },
    Tick { at: u64 },
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Running,
    Done,
    Tripped,
}
/// Serializable executor state; `state_digest` is the replay identity.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct State {
    capsule: String,
    params: BTreeMap<String, SkillArgument>,
    phase: Phase,
    next: usize,
    issued_at: u64,
    observed_at: u64,
    outputs: BTreeMap<String, BTreeMap<String, SkillArgument>>,
}
impl State {
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn next(&self) -> usize {
        self.next
    }
    pub fn outputs(&self) -> &BTreeMap<String, BTreeMap<String, SkillArgument>> {
        &self.outputs
    }
    /// Restore only by replaying the supplied bounded recording, never by trusting
    /// serialized progress. The saved bytes must exactly match the replay result.
    pub fn restore(
        c: &Capsule,
        params: BTreeMap<String, SkillArgument>,
        now: u64,
        inputs: &[Input],
        saved: &str,
    ) -> Result<Self> {
        if saved.len() > MAX_TRACE_BYTES {
            return Err(HostError::ResourceExhausted);
        }
        let state = replay(c, params, now, inputs)?.state;
        if serde_json::to_string(&state).map_err(|_| bad())? != saved {
            return Err(bad());
        }
        Ok(state)
    }
    pub fn state_digest(&self) -> Result<String> {
        digest("capsule-state-v1", self)
    }
    fn check(&self, c: &Capsule) -> Result<()> {
        let ok = self.capsule == c.digest
            && check_params(c, &self.params).is_ok()
            && self.observed_at >= self.issued_at
            && self.next <= c.steps.len()
            && (self.phase == Phase::Done) == (self.next == c.steps.len())
            && self.outputs.len() <= self.next
            && c.steps[..self.next.min(c.steps.len())]
                .iter()
                .all(|s| self.outputs.get(&s.id).is_some_and(|f| fits(&s.expect, f)));
        ok.then_some(()).ok_or_else(bad)
    }
}
/// Ordinary request for the existing adapters/model path; the executor never performs it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Action {
        step: String,
        action: String,
        args: BTreeMap<String, SkillArgument>,
    },
    Residual {
        step: String,
        instruction: String,
        args: BTreeMap<String, SkillArgument>,
    },
    Fallback {
        step: String,
        skill_digest: String,
        reason: String,
    },
    Wait,
    Done,
}
fn check_params(c: &Capsule, params: &BTreeMap<String, SkillArgument>) -> Result<()> {
    let ok = params.len() == c.slots.len()
        && c.slots
            .iter()
            .all(|(k, t)| params.get(k).is_some_and(|v| kind(v) == *t && arg_ok(v)));
    ok.then_some(()).ok_or_else(bad)
}
fn fits(e: &Expect, fields: &BTreeMap<String, SkillArgument>) -> bool {
    fields.len() == e.fields.len()
        && e.fields
            .iter()
            .all(|(k, t)| fields.get(k).is_some_and(|v| kind(v) == *t && arg_ok(v)))
}
fn issue(c: &Capsule, s: &State) -> Result<Request> {
    let Some(step) = c.steps.get(s.next) else {
        return Ok(Request::Done);
    };
    let mut args = BTreeMap::new();
    for (k, b) in &step.args {
        let v = match b {
            Binding::Slot(slot) => s.params.get(slot),
            Binding::Output { step, field } => s.outputs.get(step).and_then(|o| o.get(field)),
            Binding::Const(v) => Some(v),
        };
        args.insert(k.clone(), v.cloned().ok_or_else(bad)?);
    }
    Ok(match &step.instruction {
        Some(instruction) => Request::Residual {
            step: step.id.clone(),
            instruction: instruction.clone(),
            args,
        },
        None => Request::Action {
            step: step.id.clone(),
            action: step.action.clone(),
            args,
        },
    })
}
/// Begin a run. Parameters must match the slot set and types exactly.
pub fn start(
    c: &Capsule,
    params: BTreeMap<String, SkillArgument>,
    now: u64,
) -> Result<(State, Request)> {
    c.validate()?;
    check_params(c, &params)?;
    let state = State {
        capsule: c.digest.clone(),
        params,
        phase: Phase::Running,
        next: 0,
        issued_at: now,
        observed_at: now,
        outputs: BTreeMap::new(),
    };
    let request = issue(c, &state)?;
    Ok((state, request))
}
fn trip(c: &Capsule, s: &State, why: &str) -> (State, Request) {
    let mut next = s.clone();
    next.phase = Phase::Tripped;
    let step = c
        .steps
        .get(s.next)
        .map(|s| s.id.clone())
        .unwrap_or_default();
    let request = Request::Fallback {
        step,
        skill_digest: c.skill_digest.clone(),
        reason: why.into(),
    };
    (next, request)
}
/// Pure transition. Errors (stale/foreign/oversized input, corrupt state) return no
/// new state, so the caller's previous state is untouched; guard violations are not
/// errors but a `Tripped` state plus a `Fallback` request.
pub fn step(c: &Capsule, s: &State, input: &Input) -> Result<(State, Request)> {
    c.validate()?;
    s.check(c)?;
    if s.phase != Phase::Running {
        return Err(bad());
    }
    match input {
        Input::Tick { at } => {
            if *at < s.observed_at {
                return Err(bad());
            }
            if at - s.issued_at > c.timeout_ticks {
                return Ok(trip(c, s, "timeout"));
            }
            let mut next = s.clone();
            next.observed_at = *at;
            Ok((next, Request::Wait))
        }
        Input::Outcome { step: id, observed } => {
            let expected = &c.steps[s.next];
            if &expected.id != id || observed.fields.len() > MAX_ARGS || !name(&observed.status) {
                return Err(bad());
            }
            if observed.fields.values().any(|v| !arg_ok(v)) {
                return Err(HostError::ResourceExhausted);
            }
            if observed.status != expected.expect.status {
                return Ok(trip(c, s, "status"));
            }
            if !fits(&expected.expect, &observed.fields) {
                return Ok(trip(c, s, "fields"));
            }
            let mut next = s.clone();
            next.outputs.insert(id.clone(), observed.fields.clone());
            next.next += 1;
            next.issued_at = next.observed_at;
            if next.next == c.steps.len() {
                next.phase = Phase::Done;
            }
            let request = issue(c, &next)?;
            Ok((next, request))
        }
    }
}

/// Result of a deterministic replay over a serialized input log.
#[derive(Debug, PartialEq, Eq)]
pub struct Replay {
    pub state: State,
    pub requests: Vec<Request>,
    pub state_digest: String,
    /// Residual requests issued; zero means the warm path used no model.
    pub residual_requests: usize,
}
/// Replay `inputs` from a fresh start. Any refused input aborts the whole replay.
pub fn replay(
    c: &Capsule,
    params: BTreeMap<String, SkillArgument>,
    now: u64,
    inputs: &[Input],
) -> Result<Replay> {
    if inputs.len() > MAX_INPUTS {
        return Err(HostError::ResourceExhausted);
    }
    let (mut state, first) = start(c, params, now)?;
    let mut requests = vec![first];
    for input in inputs {
        let (next, request) = step(c, &state, input)?;
        state = next;
        requests.push(request);
    }
    let residual_requests = requests
        .iter()
        .filter(|r| matches!(r, Request::Residual { .. } | Request::Fallback { .. }))
        .count();
    let state_digest = state.state_digest()?;
    Ok(Replay {
        state,
        requests,
        state_digest,
        residual_requests,
    })
}
