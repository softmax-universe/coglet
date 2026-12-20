//! Bounded, data-only habit compiler. No model, code evaluation or effect authority.
use super::{SkillArgument, SkillInvocation, bad, id};
use coglet_fast_loop::policy::{ExpectedResult, PredictedAction, Surprise};
use coglet_guest_rust::HostError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub const HABIT_FORMAT: &str = "memory.skills.habit.v1";
const MAX_EPISODES: usize = 16;
const MAX_STEPS: usize = 8;
const MAX_BYTES: usize = 6 * 1024;
type Result<T> = std::result::Result<T, HostError>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HabitRequest {
    pub kind: String,
    pub params: BTreeMap<String, SkillArgument>,
}

/// Explicit parameter references avoid string substitution and scene-specific code.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum HabitBinding {
    Literal { value: SkillArgument },
    Request { parameter: String },
}
impl HabitBinding {
    fn resolve(&self, request: &HabitRequest) -> Option<SkillArgument> {
        match self {
            Self::Literal { value } => Some(value.clone()),
            Self::Request { parameter } => request.params.get(parameter).cloned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatePredicate {
    pub pointer: String,
    pub equals: HabitBinding,
}
impl StatePredicate {
    fn matches(&self, request: &HabitRequest, state: &Value) -> bool {
        self.equals
            .resolve(request)
            .is_some_and(|v| state.pointer(&self.pointer) == serde_json::to_value(v).ok().as_ref())
    }
}

/// Every action includes the prediction that was verified in its episode.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmedAction {
    pub invocation: SkillInvocation,
    pub expected: ExpectedResult,
    pub after: Value,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FulfilledEpisode {
    pub id: String,
    pub fast_abstained: bool,
    pub request: HabitRequest,
    pub initial_state: Value,
    pub actions: Vec<ConfirmedAction>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FulfilledCluster {
    pub request_kind: String,
    pub state_predicates: Vec<StatePredicate>,
    pub episodes: Vec<FulfilledEpisode>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "predicate", deny_unknown_fields)]
enum HabitExpected {
    Equals {
        pointer: String,
        value: HabitBinding,
    },
    Changed {
        pointer: String,
    },
    Present {
        pointer: String,
    },
}
impl HabitExpected {
    fn resolve(&self, request: &HabitRequest) -> Option<ExpectedResult> {
        Some(match self {
            Self::Equals { pointer, value } => ExpectedResult::Equals {
                pointer: pointer.clone(),
                value: serde_json::to_value(value.resolve(request)?).ok()?,
            },
            Self::Changed { pointer } => ExpectedResult::Changed {
                pointer: pointer.clone(),
            },
            Self::Present { pointer } => ExpectedResult::Present {
                pointer: pointer.clone(),
            },
        })
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HabitStep {
    primitive: String,
    args: BTreeMap<String, HabitBinding>,
    expected: HabitExpected,
}

/// Retained data, not executable source. Installation/execution stays host-authorized.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillHabit {
    pub format: String,
    pub kind: String,
    pub skill_id: String,
    pub skill_name: String,
    pub catalog: String,
    pub request_kind: String,
    // Private so callers cannot omit validation/predictions through Rust construction.
    parameter_types: BTreeMap<String, String>,
    state_predicates: Vec<StatePredicate>,
    steps: Vec<HabitStep>,
}
fn arg_type(value: &SkillArgument) -> &'static str {
    match value {
        SkillArgument::Boolean(_) => "boolean",
        SkillArgument::Integer(_) => "integer",
        SkillArgument::Text(_) => "text",
    }
}
fn pointer(value: &str) -> bool {
    !value.is_empty()
        && value.starts_with('/')
        && value.len() <= 256
        && !value.chars().any(char::is_control)
}
fn scalar(value: &SkillArgument) -> bool {
    !matches!(value, SkillArgument::Text(text) if !super::script::bounded(text, 256))
}
fn valid_request(request: &HabitRequest) -> bool {
    super::script::name(&request.kind)
        && (1..=8).contains(&request.params.len())
        && request
            .params
            .iter()
            .all(|(k, v)| super::script::name(k) && scalar(v))
}

// Anti-unify one column across independent episodes. A varying column must be
// explained by exactly one request parameter; ambiguity never guesses authority.
fn infer(values: &[SkillArgument], episodes: &[FulfilledEpisode]) -> Result<HabitBinding> {
    if values.iter().all(|v| v == &values[0]) {
        return Ok(HabitBinding::Literal {
            value: values[0].clone(),
        });
    }
    let candidates: Vec<_> = episodes[0]
        .request
        .params
        .keys()
        .filter(|key| {
            episodes
                .iter()
                .zip(values)
                .all(|(e, v)| e.request.params.get(*key) == Some(v))
        })
        .collect();
    if candidates.len() != 1 {
        return Err(bad());
    }
    Ok(HabitBinding::Request {
        parameter: candidates[0].clone(),
    })
}

/// Compile only three or more distinct, verified, fast-abstained episodes.
/// Varying arguments/results must be explained by request parameters; unobserved
/// transformations and single-scene constants are never invented.
pub fn crystallize_habit(
    owner: &str,
    skill_name: &str,
    catalog: &str,
    cluster: &FulfilledCluster,
    allowed_primitives: &BTreeSet<String>,
) -> Result<SkillHabit> {
    let episodes = &cluster.episodes;
    if !super::script::serialized_within(
        &serde_json::to_value(cluster).map_err(|_| bad())?,
        MAX_BYTES,
    ) || !super::script::name(skill_name)
        || !super::script::name(&cluster.request_kind)
        || !(3..=MAX_EPISODES).contains(&episodes.len())
        || cluster.state_predicates.is_empty()
        || cluster.state_predicates.len() > 8
    {
        return Err(bad());
    }
    let first = &episodes[0];
    let parameter_types: BTreeMap<_, _> = first
        .request
        .params
        .iter()
        .map(|(k, v)| (k.clone(), arg_type(v).to_owned()))
        .collect();
    let mut ids = BTreeSet::new();
    let mut requests = BTreeSet::new();
    for episode in episodes {
        if !super::script::bounded(&episode.id, 128)
            || !ids.insert(&episode.id)
            || !requests.insert(serde_json::to_string(&episode.request).map_err(|_| bad())?)
            || !episode.fast_abstained
            || !valid_request(&episode.request)
            || episode.request.kind != cluster.request_kind
            || episode
                .request
                .params
                .iter()
                .map(|(k, v)| (k.clone(), arg_type(v).to_owned()))
                .collect::<BTreeMap<_, _>>()
                != parameter_types
            || !(1..=MAX_STEPS).contains(&episode.actions.len())
            || episode.actions.len() != first.actions.len()
            || !cluster
                .state_predicates
                .iter()
                .all(|p| pointer(&p.pointer) && p.matches(&episode.request, &episode.initial_state))
        {
            return Err(bad());
        }
        let mut before = &episode.initial_state;
        for action in &episode.actions {
            // Applicability must hold before every emitted action, exactly as
            // HabitRun enforces it. Do not compile an unreplayable training trace.
            if !cluster
                .state_predicates
                .iter()
                .all(|p| p.matches(&episode.request, before))
                || !allowed_primitives.contains(&action.invocation.primitive)
                || !super::script::name(&action.invocation.primitive)
                || action
                    .invocation
                    .primitive
                    .split('.')
                    .any(|s| matches!(s, "request_capability" | "request-capability"))
                || action.invocation.args.len() > 8
                || !action
                    .invocation
                    .args
                    .iter()
                    .all(|(k, v)| super::script::name(k) && scalar(v))
                || !action.expected.verify(before, &action.after)
            {
                return Err(bad());
            }
            before = &action.after;
        }
    }
    let mut steps = Vec::new();
    for (index, action) in first.actions.iter().enumerate() {
        let actions: Vec<_> = episodes.iter().map(|e| &e.actions[index]).collect();
        if !actions.iter().all(|a| {
            a.invocation.primitive == action.invocation.primitive
                && a.invocation.args.keys().eq(action.invocation.args.keys())
        }) {
            return Err(bad());
        }
        let mut args = BTreeMap::new();
        for key in action.invocation.args.keys() {
            args.insert(
                key.clone(),
                infer(
                    &actions
                        .iter()
                        .map(|a| a.invocation.args[key].clone())
                        .collect::<Vec<_>>(),
                    episodes,
                )?,
            );
        }
        let expected = match &action.expected {
            ExpectedResult::Equals { pointer: p, .. } if pointer(p) => {
                let values: Vec<_> = actions
                    .iter()
                    .map(|a| match &a.expected {
                        ExpectedResult::Equals { pointer, value } if pointer == p => {
                            serde_json::from_value(value.clone()).map_err(|_| bad())
                        }
                        _ => Err(bad()),
                    })
                    .collect::<Result<_>>()?;
                HabitExpected::Equals {
                    pointer: p.clone(),
                    value: infer(&values, episodes)?,
                }
            }
            ExpectedResult::Changed { pointer: p }
                if pointer(p) && actions.iter().all(|a| a.expected == action.expected) =>
            {
                HabitExpected::Changed { pointer: p.clone() }
            }
            ExpectedResult::Present { pointer: p }
                if pointer(p) && actions.iter().all(|a| a.expected == action.expected) =>
            {
                HabitExpected::Present { pointer: p.clone() }
            }
            _ => return Err(bad()), // Full observation hashes are scene-specific.
        };
        steps.push(HabitStep {
            primitive: action.invocation.primitive.clone(),
            args,
            expected,
        });
    }
    if !steps.iter().any(|s| {
        s.args
            .values()
            .any(|v| matches!(v, HabitBinding::Request { .. }))
    }) {
        return Err(bad());
    }
    Ok(SkillHabit {
        format: HABIT_FORMAT.into(),
        kind: "habit".into(),
        skill_id: id(&[HABIT_FORMAT, owner, skill_name]),
        skill_name: skill_name.into(),
        catalog: catalog.into(),
        request_kind: cluster.request_kind.clone(),
        parameter_types,
        state_predicates: cluster.state_predicates.clone(),
        steps,
    })
}

// Keep the shared SQL catalog source independent of Factory-only modules:
// coglet-db includes catalog.rs directly to verify its frozen statements.
impl super::super::catalog::HabitCatalog<SkillHabit> {
    /// Invoke the slow planner exactly once when no unique habit matches.
    pub fn decide<T>(
        &self,
        request: &HabitRequest,
        state: &Value,
        set_aside: &[String],
        slow_planner: impl FnOnce() -> T,
    ) -> std::result::Result<HabitRun, T> {
        if self.habits.len() > 16 {
            return Err(slow_planner());
        }
        let mut matches = self
            .habits
            .iter()
            .filter_map(|h| h.decide(request, state, set_aside));
        match (matches.next(), matches.next()) {
            (Some(run), None) => Ok(run),
            _ => Err(slow_planner()),
        }
    }
}

impl SkillHabit {
    /// No I/O and no model. `None` is an explicit slow-planner abstention.
    pub fn decide(
        &self,
        request: &HabitRequest,
        state: &Value,
        set_aside: &[String],
    ) -> Option<HabitRun> {
        if self.format != HABIT_FORMAT
            || self.kind != "habit"
            || set_aside.contains(&self.skill_id)
            || !super::script::serialized_within(state, 16 * 1024)
            || request.kind != self.request_kind
            || !valid_request(request)
            || request
                .params
                .iter()
                .map(|(k, v)| (k.clone(), arg_type(v).to_owned()))
                .collect::<BTreeMap<_, _>>()
                != self.parameter_types
            || self.state_predicates.is_empty()
            || self.steps.is_empty()
            || self.steps.len() > MAX_STEPS
            || !self
                .state_predicates
                .iter()
                .all(|p| p.matches(request, state))
        {
            return None;
        }
        let actions = self
            .steps
            .iter()
            .map(|step| {
                Some(PredictedAction {
                    kind: step.primitive.clone(),
                    rule: self.skill_id.clone(),
                    args: step
                        .args
                        .iter()
                        .map(|(k, v)| {
                            Some((k.clone(), serde_json::to_value(v.resolve(request)?).ok()?))
                        })
                        .collect::<Option<_>>()?,
                    expected: step.expected.resolve(request)?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(HabitRun {
            actions,
            request: request.clone(),
            predicates: self.state_predicates.clone(),
            next: 0,
            before: state.clone(),
            pending: None,
            stopped: false,
        })
    }
}

/// A verified sequence cursor. Feed a fresh observation after each emitted action.
/// Embeddings persist this cursor with their normal transactional episode state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HabitRun {
    actions: Vec<PredictedAction>,
    request: HabitRequest,
    predicates: Vec<StatePredicate>,
    next: usize,
    before: Value,
    pending: Option<PredictedAction>,
    stopped: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub enum HabitDecision {
    Act(PredictedAction),
    Fulfilled,
    SlowPlanner { surprise: Option<Surprise> },
}
impl HabitRun {
    /// Execute one cursor transition and emit lightweight execution telemetry via
    /// the embedding's normal transactional guest log. No frozen wire fields or
    /// retained cursor fields are added. Pure embeddings can still use `advance`.
    ///
    /// Each record is a delta: an emitted action counts as one executed step and
    /// one avoided per-action slow-planner call (not a measured provider saving).
    /// `habit_hit` is true only on the first action, so summing records does not
    /// count a multi-step habit more than once. Refusal, completion and repeated
    /// completion emit no record. Action outcome verification remains mandatory
    /// on the next observation; emission is not evidence of effect success.
    pub fn advance_with_telemetry<H: coglet_guest_rust::Host>(
        &mut self,
        context: &mut coglet_guest_rust::Context<'_, H>,
        observed: &Value,
        set_aside: &[String],
        tick: u64,
    ) -> Result<HabitDecision> {
        // Publish the cursor only after logging succeeds, so a rejected log
        // cannot silently consume an action in an embedding that retries.
        let mut next = self.clone();
        let decision = next.advance(observed, set_aside, tick);
        if let HabitDecision::Act(action) = &decision {
            context.log(&coglet_guest_rust::LogEntry {
                level: "info".into(),
                message: "factory.habit.execute".into(),
                fields: BTreeMap::from([
                    (
                        "skill_id".into(),
                        coglet_types::Value::Text(action.rule.clone()),
                    ),
                    (
                        "habit_hit".into(),
                        coglet_types::Value::Bool(self.next == 0),
                    ),
                    (
                        "steps_executed".into(),
                        coglet_types::Value::Integer(1.into()),
                    ),
                    (
                        "llm_calls_avoided".into(),
                        coglet_types::Value::Integer(1.into()),
                    ),
                ]),
            })?;
        }
        *self = next;
        Ok(decision)
    }

    /// Route refusal/surprise to the embedding's slow planner, with the surprise
    /// available as diagnostic context. A matching verified action calls no model.
    pub fn advance_or_plan<T>(
        &mut self,
        observed: &Value,
        set_aside: &[String],
        tick: u64,
        slow_planner: impl FnOnce(Option<Surprise>) -> T,
    ) -> std::result::Result<HabitDecision, T> {
        match self.advance(observed, set_aside, tick) {
            HabitDecision::SlowPlanner { surprise } => Err(slow_planner(surprise)),
            decision => Ok(decision),
        }
    }
    /// Mandatory verification precedes every subsequent action AND completion.
    /// A surprise latches abstention: never replay a failed action on this run.
    pub fn advance(&mut self, observed: &Value, set_aside: &[String], tick: u64) -> HabitDecision {
        if self.stopped {
            return HabitDecision::SlowPlanner { surprise: None };
        }
        if let Some(action) = self.pending.take()
            && !action.expected.verify(&self.before, observed)
        {
            self.stopped = true;
            return HabitDecision::SlowPlanner {
                surprise: Some(Surprise {
                    action: Some(action),
                    not_expected: None,
                    observed: observed.clone(),
                    tick,
                }),
            };
        }
        if self.actions.iter().any(|a| set_aside.contains(&a.rule))
            || (self.next < self.actions.len()
                && !self
                    .predicates
                    .iter()
                    .all(|p| p.matches(&self.request, observed)))
        {
            self.stopped = true;
            return HabitDecision::SlowPlanner { surprise: None };
        }
        let Some(action) = self.actions.get(self.next).cloned() else {
            return HabitDecision::Fulfilled;
        };
        self.before = observed.clone();
        self.pending = Some(action.clone());
        self.next += 1;
        HabitDecision::Act(action)
    }
}
