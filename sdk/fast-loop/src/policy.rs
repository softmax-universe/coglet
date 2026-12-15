//! Opt-in guarded policy driver. The legacy [`crate::FastLoop`] and its state
//! format are deliberately independent. Policy bytes are trusted only from the
//! configured authority in the runtime-owned inbox; controllers receive read-only
//! policy/surface views and can propose only actions carrying a prediction.
use crate::{Budget, Exhausted, Pending, cbor_map_to_json, json_map_to_cbor, json_to_cbor};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, LlmRequest};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub const POLICY_STATE_PATH: &str = "/data/policy-state.json";
pub const SURFACE_STATE_PATH: &str = "/data/surface-state.json";
pub const INBOX_PATH: &str = "/data/inbox.jsonl";
pub const POLICY_INSTALL_KIND: &str = "policy.install";
/// SetAsideStatements payload on the ABI's lowercase event-kind namespace.
pub const SET_ASIDE_KIND: &str = "policy.set_aside";
pub const MAX_NOT_EXPECTED: usize = 12;
pub const OFFLINE_ROLLBACK_SURPRISE_LIMIT: u64 = 3;
/// At the bound, fail closed rather than forgetting a surprised action.
pub const MAX_FORBIDDEN_ACTIONS: usize = 128;
pub type ActionKind = String;
pub type RuleId = String;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionedPolicy<P> {
    pub version: u64,
    pub policy: P,
    pub slow_required: Vec<ActionKind>,
    pub set_aside: Vec<RuleId>,
    /// Global forbidden outcomes, evaluated independently of action predictions.
    #[serde(default)]
    pub not_expected: Vec<ExpectedResult>,
}
/// Not deserializable or constructible by a controller. Created only after inbox
/// validation and authority/version checks inside the guarded driver.
pub struct AcceptedPolicy<P>(VersionedPolicy<P>);
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyState<P> {
    current: Option<VersionedPolicy<P>>,
    previous: Option<VersionedPolicy<P>>,
    #[serde(default)]
    advice: crate::advice::Advice,
    #[serde(default)]
    previous_advice: crate::advice::Advice,
}
impl<P> Default for PolicyState<P> {
    fn default() -> Self {
        Self {
            current: None,
            previous: None,
            advice: crate::advice::Advice::default(),
            previous_advice: crate::advice::Advice::default(),
        }
    }
}
impl<P> PolicyState<P> {
    pub fn current(&self) -> Option<&VersionedPolicy<P>> {
        self.current.as_ref()
    }
    pub fn previous(&self) -> Option<&VersionedPolicy<P>> {
        self.previous.as_ref()
    }
    pub fn install(&mut self, accepted: AcceptedPolicy<P>) {
        self.previous = self.current.replace(accepted.0);
    }
    /// Consume the fallback, never oscillate back into a known-bad version.
    pub fn rollback(&mut self) -> bool {
        if let Some(previous) = self.previous.take() {
            self.current = Some(previous);
            self.advice = std::mem::take(&mut self.previous_advice);
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "predicate", deny_unknown_fields)]
pub enum ExpectedResult {
    Equals { pointer: String, value: Value },
    Changed { pointer: String },
    Present { pointer: String },
    ObservationHash { sha256: String },
}
impl ExpectedResult {
    pub fn verify(&self, before: &Value, after: &Value) -> bool {
        match self {
            Self::Equals { pointer, value } => after.pointer(pointer) == Some(value),
            Self::Changed { pointer } => {
                after.pointer(pointer).is_some()
                    && before.pointer(pointer) != after.pointer(pointer)
            }
            Self::Present { pointer } => after.pointer(pointer).is_some(),
            Self::ObservationHash { sha256 } => hash(after).is_ok_and(|h| h == *sha256),
        }
    }
}
/// No constructor/default/optional prediction escape hatch.
/// ```compile_fail
/// use coglet_fast_loop::policy::PredictedAction;
/// let action = PredictedAction { kind: "counter.add".into(), rule: "r".into(), args: Default::default() };
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PredictedAction {
    pub kind: ActionKind,
    pub rule: RuleId,
    pub args: Map<String, Value>,
    pub expected: ExpectedResult,
}
impl PredictedAction {
    /// Identity deliberately excludes rule/prediction: relabeling cannot bypass a ban.
    fn identity(&self) -> Result<String, HostError> {
        hash(&json!({"kind":self.kind,"args":self.args}))
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Surprise {
    pub action: Option<PredictedAction>,
    #[serde(default)]
    pub not_expected: Option<ExpectedResult>,
    pub observed: Value,
    pub tick: u64,
}
/// Resettable episode state, persisted separately from installed policy. Values
/// crossing this driver are checked against the integer-only ABI profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceState {
    #[serde(default)]
    pub surveyor: crate::surveyor::Surveyor,
    pub last_sensed: Option<Value>,
    pub last_action: Option<PredictedAction>,
    /// Origin of the outstanding prediction; absent on older checkpoints.
    #[serde(default)]
    pub last_action_policy_version: Option<u64>,
    pub last_expected: Option<ExpectedResult>,
    pub last_surprise: Option<Surprise>,
    pub surprises_in_a_row: u64,
    pub same_action_in_a_row: u64,
    pub steps_since_slow_path: u64,
    /// Authenticated, cumulative SetAsideStatements; policy installs cannot clear it.
    pub set_aside_ids: Vec<RuleId>,
    pub recurrent_carry: Option<Vec<i64>>,
    pub tick: u64,
    pub inbox_cursor: u64,
    /// None migrates older checkpoints by scanning their immutable prefix once.
    #[serde(default)]
    pub inbox_offset: Option<u64>,
    pub policy_version_high_water: u64,
    pub pending: Option<Pending>,
    pub slow_unreachable: bool,
    pub escalation_required: bool,
    pub forbidden_actions: Vec<String>,
    #[serde(default)]
    pub tried: crate::tried::Tried,
    #[serde(default)]
    pub asked_again: bool,
    #[serde(default)]
    pub invariant_surprise: bool,
}

pub trait GuardedController {
    type Policy: Serialize + DeserializeOwned;
    fn observation_kind(&self) -> &str;
    /// Lasting policy statements. IDs in `set_aside` for advice are the full
    /// statement text; embeddings with separate IDs resolve them here.
    fn statements(&self, _policy: &Self::Policy) -> Vec<String> {
        Vec::new()
    }
    /// Read-only installed policy; no controller callback can install a policy.
    fn fast_step(
        &self,
        observation: &Value,
        policy: &Self::Policy,
        surface: &SurfaceState,
        budget: &mut Budget,
    ) -> Result<Option<PredictedAction>, Exhausted>;
}
#[derive(Debug, Clone)]
pub struct GuardedConfig {
    pub coglet: String,
    pub policy_authority: String,
    pub llm_sender: String,
    pub route: String,
    pub tick_budget: u64,
    pub request_timeout_ticks: u64,
    pub action_deadline_us: u64,
}
pub struct GuardedLoop<C> {
    controller: C,
    config: GuardedConfig,
}
impl<C: GuardedController> GuardedLoop<C> {
    pub fn new(controller: C, config: GuardedConfig) -> Self {
        Self { controller, config }
    }
    pub fn wake<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        events: &[Event],
    ) -> Result<(), HostError> {
        let mut policy: PolicyState<C::Policy> = load(ctx, POLICY_STATE_PATH)?;
        let mut surface: SurfaceState = load(ctx, SURFACE_STATE_PATH)?;
        if let Some(upto) = events
            .iter()
            .filter(|e| e.kind == "runtime.inbox")
            .filter_map(|e| e.payload.get("index")?.as_integer())
            .filter_map(|i| u64::try_from(i).ok())
            .max()
            && upto >= surface.inbox_cursor
        {
            // Fail closed on corruption; validate the entire announced range before
            // applying any update. Unannounced trailing lines cannot install policy.
            let start = if surface.inbox_offset.is_some() {
                surface.inbox_cursor
            } else {
                0
            };
            let rows =
                crate::inbox::read_rows(ctx, surface.inbox_offset.unwrap_or(0), start, upto)?;
            for (row, offset) in rows {
                surface.inbox_offset = Some(offset);
                if row["index"].as_u64().unwrap() < surface.inbox_cursor {
                    continue;
                }
                let event = &row["event"];
                let payload = &event["payload"];
                if event["kind"] == POLICY_INSTALL_KIND
                    && row["sender"] == self.config.policy_authority
                {
                    let update: VersionedPolicy<C::Policy> =
                        serde_json::from_value(payload.clone())
                            .map_err(|_| HostError::InvalidArgument)?;
                    if update.version > surface.policy_version_high_water {
                        json_to_cbor(payload)?;
                        if update.not_expected.len() > MAX_NOT_EXPECTED {
                            return Err(HostError::InvalidArgument);
                        }
                        surface.policy_version_high_water = update.version;
                        policy.previous_advice = policy.advice.clone();
                        policy
                            .advice
                            .update(&self.controller.statements(&update.policy), update.version);
                        policy.install(AcceptedPolicy(update));
                        surface.pending = None;
                        surface.escalation_required = false;
                        surface.slow_unreachable = false;
                        surface.surprises_in_a_row = 0;
                        // Keep pending prediction and bans: installation cannot hide
                        // an unverified action or re-author a failed action.
                    }
                } else if event["kind"] == SET_ASIDE_KIND
                    && row["sender"] == self.config.policy_authority
                {
                    #[derive(Deserialize)]
                    #[serde(deny_unknown_fields)]
                    struct SetAsideStatements {
                        ids: Vec<RuleId>,
                    }
                    let update: SetAsideStatements = serde_json::from_value(payload.clone())
                        .map_err(|_| HostError::InvalidArgument)?;
                    for id in update.ids {
                        if id.is_empty() || id.len() > 128 {
                            return Err(HostError::InvalidArgument);
                        }
                        if !surface.set_aside_ids.contains(&id) {
                            surface.set_aside_ids.push(id);
                        }
                    }
                    if surface.set_aside_ids.len() > MAX_FORBIDDEN_ACTIONS {
                        return Err(HostError::InvalidArgument);
                    }
                } else if event["kind"] == "llm.reply"
                    && row["sender"] == self.config.llm_sender
                    && surface
                        .pending
                        .as_ref()
                        .is_some_and(|p| payload["request_id"] == p.request_id)
                {
                    surface.pending = None;
                    surface.slow_unreachable = payload["status"] != "succeeded";
                    surface.steps_since_slow_path = 0;
                    // LLM output is advisory, NEVER an installation path.
                }
            }
            surface.inbox_cursor = upto.saturating_add(1);
        }
        // ABI emit effects dispatch only after handle commits. Coalesce this
        // batch to its newest observation before verifying/staging one action.
        if let Some(event) = events
            .iter()
            .rfind(|e| e.kind == self.controller.observation_kind())
        {
            let obs = cbor_map_to_json(&event.payload)?;
            surface.tick = surface.tick.saturating_add(1);
            surface.steps_since_slow_path = surface.steps_since_slow_path.saturating_add(1);
            // Check on every observation, even with no outstanding authored action.
            surface.invariant_surprise = policy.current().is_some_and(|p| {
                p.not_expected
                    .iter()
                    .any(|never| never.verify(surface.last_sensed.as_ref().unwrap_or(&obs), &obs))
            });
            let mut surprised = surface.invariant_surprise;
            surface.escalation_required |= surprised;
            if surface.invariant_surprise {
                let violated = policy
                    .current()
                    .and_then(|p| {
                        p.not_expected.iter().find(|never| {
                            never.verify(surface.last_sensed.as_ref().unwrap_or(&obs), &obs)
                        })
                    })
                    .cloned();
                surface.last_surprise = Some(Surprise {
                    action: surface.last_action.clone(),
                    not_expected: violated,
                    observed: obs.clone(),
                    tick: surface.tick,
                });
                if let Some(action) = &surface.last_action {
                    let id = action.identity()?;
                    if !surface.forbidden_actions.contains(&id)
                        && surface.forbidden_actions.len() < MAX_FORBIDDEN_ACTIONS
                    {
                        surface.forbidden_actions.push(id);
                    }
                }
            }
            if let (Some(expected), Some(action), Some(before)) = (
                surface.last_expected.take(),
                surface.last_action.as_ref(),
                surface.last_sensed.as_ref(),
            ) {
                if let Some(finding) = surface.surveyor.observe(
                    &hash(before)?,
                    &action.identity()?,
                    &hash(&obs)?,
                    surface.tick,
                ) {
                    ctx.log(&coglet_guest_rust::LogEntry {
                        level: "warn".into(),
                        message: "missing sensing: identical sensed state and action yielded different outcomes".into(),
                        fields: std::collections::BTreeMap::from([
                            ("sensed_hash".into(), coglet_types::Value::Text(finding.sensed_hash)),
                            ("action_hash".into(), coglet_types::Value::Text(finding.action_hash)),
                            ("first_outcome".into(), coglet_types::Value::Text(finding.first_outcome)),
                            ("other_outcome".into(), coglet_types::Value::Text(finding.other_outcome)),
                        ]),
                    })?;
                }
                let current_origin = surface
                    .last_action_policy_version
                    .zip(policy.current().map(|p| p.version))
                    .is_some_and(|(origin, current)| origin == current);
                let verified = expected.verify(before, &obs) && !surface.invariant_surprise;
                surface.tried.note(
                    &situation(before)?,
                    &action.identity()?,
                    &action.kind,
                    verified,
                    surface.tick,
                );
                if verified {
                    if current_origin {
                        surface.surprises_in_a_row = 0;
                    }
                } else {
                    surprised = true;
                    if current_origin {
                        surface.surprises_in_a_row = surface.surprises_in_a_row.saturating_add(1);
                    }
                    let id = action.identity()?;
                    if !surface.forbidden_actions.contains(&id)
                        && surface.forbidden_actions.len() < MAX_FORBIDDEN_ACTIONS
                    {
                        surface.forbidden_actions.push(id);
                    }
                    if !surface.invariant_surprise {
                        surface.last_surprise = Some(Surprise {
                            action: Some(action.clone()),
                            not_expected: None,
                            observed: obs.clone(),
                            tick: surface.tick,
                        });
                    }
                    surface.escalation_required = true;
                }
            }
            if surface.pending.as_ref().is_some_and(|p| {
                surface.tick.saturating_sub(p.issued_tick) > self.config.request_timeout_ticks
            }) {
                surface.pending = None;
                surface.slow_unreachable = true;
            }
            let mut budget = Budget::new(self.config.tick_budget);
            let proposed = if !surprised {
                policy.current().and_then(|p| {
                    self.controller
                        .fast_step(&obs, &p.policy, &surface, &mut budget)
                        .ok()
                        .flatten()
                })
            } else {
                None
            };
            let mut must_escalate = surprised || policy.current().is_none() || proposed.is_none();
            if let Some(action) = proposed {
                // Reject floating point values even in predictions before emitting.
                json_to_cbor(
                    &serde_json::to_value(&action).map_err(|_| HostError::InvalidArgument)?,
                )?;
                let p = policy.current().ok_or(HostError::InvalidArgument)?;
                let id = action.identity()?;
                if p.slow_required.contains(&action.kind)
                    || p.set_aside.contains(&action.rule)
                    || surface.set_aside_ids.contains(&action.rule)
                    || surface.forbidden_actions.contains(&id)
                    || surface
                        .tried
                        .refused(&situation(&obs)?, &id, &action.kind, surface.tick)
                    || surface.forbidden_actions.len() >= MAX_FORBIDDEN_ACTIONS
                {
                    must_escalate = true;
                } else {
                    let emitted = Action {
                        id: ctx.next_id()?,
                        coglet: self.config.coglet.clone(),
                        capability: action.kind.clone(),
                        args: json_map_to_cbor(&action.args)?,
                        deadline: ctx
                            .logical_time
                            .checked_add(self.config.action_deadline_us)
                            .ok_or(HostError::InvalidArgument)?,
                        correlation_id: event.correlation_id.clone(),
                    };
                    ctx.emit(&emitted)?;
                    surface.same_action_in_a_row = if surface
                        .last_action
                        .as_ref()
                        .is_some_and(|last| last.identity().ok().as_ref() == Some(&id))
                    {
                        surface.same_action_in_a_row.saturating_add(1)
                    } else {
                        1
                    };
                    surface.last_expected = Some(action.expected.clone());
                    surface.last_action_policy_version = Some(p.version);
                    surface.last_action = Some(action);
                }
            }
            surface.last_sensed = Some(obs.clone());
            surface.escalation_required |= must_escalate;
            if surface.escalation_required && surface.pending.is_none() {
                surface.asked_again = surface.tried.ask(&situation(&obs)?, surface.tick);
                let report = policy
                    .current()
                    .map(|p| {
                        let mut aside = p.set_aside.clone();
                        aside.extend(surface.set_aside_ids.iter().cloned());
                        policy
                            .advice
                            .report(&self.controller.statements(&p.policy), &aside)
                    })
                    .unwrap_or_default();
                if !report.dropped.is_empty() || !report.set_aside.is_empty() {
                    ctx.log(&coglet_guest_rust::LogEntry {
                        level: "info".into(),
                        message: "Factory advice visibility".into(),
                        fields: std::collections::BTreeMap::from([
                            (
                                "dropped".into(),
                                coglet_types::Value::Text(
                                    serde_json::to_string(&report.dropped)
                                        .map_err(|_| HostError::InvalidArgument)?,
                                ),
                            ),
                            (
                                "set_aside".into(),
                                coglet_types::Value::Text(
                                    serde_json::to_string(&report.set_aside)
                                        .map_err(|_| HostError::InvalidArgument)?,
                                ),
                            ),
                        ]),
                    })?;
                }
                let request_id = ctx.next_id()?;
                let request = LlmRequest {
                    id: request_id.clone(),
                    correlation_id: event.correlation_id.clone(),
                    capability: "llm.complete".into(),
                    model: self.config.route.clone(),
                    input: json_map_to_cbor(&Map::from_iter([
                        ("observation".into(), obs),
                        ("asked_again".into(), json!(surface.asked_again)),
                        (
                            "invariant_surprise".into(),
                            json!(surface.invariant_surprise),
                        ),
                        (
                            "for_logos".into(),
                            serde_json::to_value(&report.shown)
                                .map_err(|_| HostError::InvalidArgument)?,
                        ),
                        (
                            "surprise".into(),
                            serde_json::to_value(&surface.last_surprise)
                                .map_err(|_| HostError::InvalidArgument)?,
                        ),
                    ]))?,
                };
                if ctx.llm(&request).is_err() {
                    surface.slow_unreachable = true;
                } else {
                    surface.pending = Some(Pending {
                        request_id,
                        issued_tick: surface.tick,
                    });
                }
            }
            if surface.slow_unreachable
                && surface.surprises_in_a_row >= OFFLINE_ROLLBACK_SURPRISE_LIMIT
                && policy.rollback()
            {
                surface.surprises_in_a_row = 0;
                surface.pending = None;
                surface.escalation_required = false;
                surface.recurrent_carry = None;
            }
        }
        save(ctx, POLICY_STATE_PATH, &policy)?;
        save(ctx, SURFACE_STATE_PATH, &surface)
    }
}
/// An adapter may name a recurring situation; otherwise use the exact state.
pub fn situation(observation: &Value) -> Result<String, HostError> {
    if let Some(name) = observation.get("situation").and_then(Value::as_str) {
        if name.is_empty() || name.len() > 128 {
            return Err(HostError::InvalidArgument);
        }
        Ok(format!("named:{name}"))
    } else {
        hash(observation)
    }
}
pub fn hash(v: &Value) -> Result<String, HostError> {
    json_to_cbor(v)?;
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(v).map_err(|_| HostError::InvalidArgument)?)
    ))
}
fn load<T: DeserializeOwned + Default, H: Host>(
    ctx: &mut Context<'_, H>,
    path: &str,
) -> Result<T, HostError> {
    match ctx.read_file(path)? {
        Some(bytes) => {
            let value: Value =
                serde_json::from_slice(&bytes).map_err(|_| HostError::InvalidArgument)?;
            json_to_cbor(&value)?;
            serde_json::from_value(value).map_err(|_| HostError::InvalidArgument)
        }
        None => Ok(T::default()),
    }
}
fn save<T: Serialize, H: Host>(
    ctx: &mut Context<'_, H>,
    path: &str,
    value: &T,
) -> Result<(), HostError> {
    ctx.write_file(
        path,
        &serde_json::to_vec(value).map_err(|_| HostError::InvalidArgument)?,
    )
}

/// One owner sample, normalized by the adapter from observations it already has.
/// Motion is distance in centimeters since the previous sample. Discontinuities
/// (teleports, owner changes) should be reported as absence before resampling.
#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerObservation {
    #[serde(default)]
    pub motion_cm: u16,
    #[serde(default)]
    pub threatened: bool,
    #[serde(default)]
    pub modifying_world: bool,
    #[serde(default)]
    pub using_station: bool,
    #[serde(default)]
    pub needs_assistance: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerActivity {
    RespondingToThreat,
    ModifyingWorld,
    UsingStation,
    Traveling,
    Moving,
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerContext {
    pub activity: OwnerActivity,
    pub needs_assistance: bool,
}

/// Constant storage and work per sample. Two fixed time buckets bound the
/// motion history even when observations arrive at very high frequency.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct OwnerActivityInference {
    last_at: Option<u64>,
    current_cm: u16,
    previous_cm: u16,
    context: Option<OwnerContext>,
}
impl OwnerActivityInference {
    const BUCKET_US: u64 = 15_000_000;

    pub fn observe(&mut self, at: u64, sample: Option<OwnerObservation>) {
        let Some(sample) = sample else {
            *self = Self::default();
            return;
        };
        match self.last_at {
            Some(last) if at <= last => return,
            Some(last) if at / Self::BUCKET_US == last / Self::BUCKET_US => {}
            Some(last) if at / Self::BUCKET_US == last / Self::BUCKET_US + 1 => {
                self.previous_cm = self.current_cm;
                self.current_cm = 0;
            }
            _ => {
                self.current_cm = 0;
                self.previous_cm = 0;
            }
        }
        self.last_at = Some(at);
        let motion = sample.motion_cm.min(1_200);
        self.current_cm = self.current_cm.saturating_add(motion);
        let activity = if sample.threatened {
            OwnerActivity::RespondingToThreat
        } else if sample.modifying_world {
            OwnerActivity::ModifyingWorld
        } else if sample.using_station {
            OwnerActivity::UsingStation
        } else if self.current_cm.saturating_add(self.previous_cm) >= 2_400 {
            OwnerActivity::Traveling
        } else if motion >= 50 {
            OwnerActivity::Moving
        } else {
            OwnerActivity::Idle
        };
        self.context = Some(OwnerContext {
            activity,
            needs_assistance: sample.needs_assistance,
        });
    }

    pub fn context(&self, now: u64) -> Option<OwnerContext> {
        self.last_at
            .filter(|at| {
                now.checked_sub(*at)
                    .is_some_and(|age| age < Self::BUCKET_US)
            })
            .and(self.context)
    }
}

#[cfg(test)]
mod owner_activity_tests {
    use super::*;

    #[test]
    fn motion_is_bounded_deduplicated_and_expires() {
        let moving = OwnerObservation {
            motion_cm: 1_200,
            threatened: false,
            modifying_world: false,
            using_station: false,
            needs_assistance: false,
        };
        let mut inference = OwnerActivityInference::default();
        inference.observe(1, Some(moving));
        inference.observe(1, Some(moving));
        assert_eq!(
            inference.context(1).unwrap().activity,
            OwnerActivity::Moving
        );
        inference.observe(2, Some(moving));
        assert_eq!(
            inference.context(2).unwrap().activity,
            OwnerActivity::Traveling
        );
        assert!(inference.context(15_000_002).is_none());
        inference.observe(30_000_003, Some(moving));
        assert_eq!(
            inference.context(30_000_003).unwrap().activity,
            OwnerActivity::Moving
        );
        inference.observe(30_000_004, None);
        assert!(inference.context(30_000_004).is_none());
    }
}
