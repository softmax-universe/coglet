//! Live, deterministic routing and single-body custody (private application protocol).
//!
//! Only this driver emits body actions. A body adapter MUST drain/fence the old
//! lease before acknowledging `body.pause`; staging a pause is not completion.
//! Effects and this checkpoint commit atomically in the runtime's step overlay.
use HostError::{Conflict, InvalidArgument, ResourceExhausted};
use coglet_fast_loop::{
    cbor_to_json as to_json,
    policy::{ExpectedResult, OwnerActivityInference, hash, situation},
};
use coglet_guest_rust::{Action, Context, Event, Host, HostError};
use coglet_types::Value as Cbor;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[path = "concierge.rs"]
mod concierge;
#[path = "safety.rs"]
pub mod safety;
#[path = "skill_scope.rs"]
pub mod skill_scope;
type Result<T> = std::result::Result<T, HostError>;
pub const STATE_PATH: &str = "/data/live-routing.json";
pub const MAX_SKILLS: usize = 32;
pub const MAX_STATE_BYTES: usize = 32 * 1024;
pub const SURPRISE_LIMIT: u64 = 3;
/// Installed code/configuration, never populated from a user payload or LLM reply.
#[derive(Clone)]
pub struct Skill {
    pub trigger: String,
    pub capability: String,
    pub args: BTreeMap<String, Cbor>,
    pub priority: u8,
    pub preserves_cursor: bool,
    pub expected: ExpectedResult,
}
pub struct Config {
    pub coglet: String,
    pub user: String,
    pub llm_sender: String,
    pub world: String,
    pub slow: String,
    pub body: String,
    pub skills: Vec<Skill>,
    pub action_deadline_us: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub mission: String,
    pub verified_step: u64,
    pub uncertain: bool,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Idle,
    Slow,
    Pausing,
    Reflex,
    Paused,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Flight {
    id: String,
    correlation_id: String,
    step: Option<u64>,
    preserves_cursor: bool,
    expected: ExpectedResult,
    before: Value,
    identity: String,
    #[serde(default)]
    action_identity: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    situation: String,
    #[serde(default)]
    check: Option<safety::Check>,
    #[serde(default)]
    outcome: Option<safety::OutcomeTracker>,
    #[serde(default)]
    operation: Option<String>,
    #[serde(default)]
    owner_stop: bool,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    inbox_cursor: u64,
    inbox_offset: u64,
    pub mode: Mode,
    /// Monotonic fencing token, changed at acquisition, pause and resume.
    pub lease: u64,
    pub cursor: Option<Cursor>,
    flight: Option<Flight>,
    pause_id: Option<String>,
    queued: Option<Queued>,
    pause_correlation: Option<String>,
    priority: u8,
    seen: BTreeMap<String, u64>,
    surprises: BTreeMap<String, u64>,
    requested: Vec<String>,
    world: Value,
    #[serde(default)]
    progress_baseline_valid: bool,
    last_attempt: Option<String>,
    forbidden: Vec<String>,
    #[serde(default)]
    tried: coglet_fast_loop::tried::Tried,
    #[serde(default)]
    tried_tick: u64,
    #[serde(default)]
    asked_again: bool,
    #[serde(default)]
    safety: safety::State,
    #[serde(default)]
    owner: OwnerActivityInference,
    #[serde(default)]
    healer: safety::Healer,
    #[serde(default)]
    healing_pause: bool,
    #[serde(default)]
    stop_epoch: u64,
    #[serde(skip)]
    concierge: concierge::Concierge,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    OutOfReach,
    Occupied,
    MissingMaterials,
    MissingOp,
    MissingSkill,
    PolicySurprise,
    Other,
}
pub fn capability_gap(reason: Failure, count: u64) -> bool {
    matches!(reason, Failure::MissingOp | Failure::MissingSkill)
        || reason == Failure::PolicySurprise && count >= SURPRISE_LIMIT
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Queued {
    trigger: String,
    correlation_id: String,
}
pub struct Router(pub Config);
impl Router {
    pub fn load<H: Host>(&self, ctx: &mut Context<'_, H>) -> Result<State> {
        let mut s: State = match ctx.read_file(STATE_PATH)? {
            Some(bytes) if bytes.len() <= MAX_STATE_BYTES => {
                serde_json::from_slice(&bytes).map_err(|_| InvalidArgument)?
            }
            Some(_) => return Err(ResourceExhausted),
            None => State::default(),
        };
        s.concierge = concierge::Concierge::load(ctx)?;
        if s.seen.len() > 6
            || s.surprises.len() > 64
            || s.requested.len() > 64
            || s.forbidden.len() > 64
            || s.safety.surprises.len() > 128
            || s.safety.denied.len() > 128
        {
            return Err(ResourceExhausted);
        }
        Ok(s)
    }
    pub fn wake<H: Host>(&self, ctx: &mut Context<'_, H>, events: &[Event]) -> Result<()> {
        if events.len() > 64 || self.0.skills.len() > MAX_SKILLS {
            return Err(ResourceExhausted);
        }
        let mut s = self.load(ctx)?;
        s.safety.configure(ctx.read_file(safety::CONFIG)?)?;
        if let Some(c) = &s.safety.config
            && [
                &self.0.coglet,
                &self.0.user,
                &self.0.world,
                &self.0.slow,
                &self.0.body,
            ]
            .contains(&&c.memory)
        {
            return Err(InvalidArgument);
        }
        let inbox = self.inbox(ctx, &s, events)?;
        for e in events {
            if e.kind == "runtime.inbox" {
                let upto = inbox_index(e).ok_or(InvalidArgument)?;
                if upto >= s.inbox_cursor {
                    for (_, (row, offset)) in inbox.range(s.inbox_cursor..=upto) {
                        self.accept(ctx, &mut s, row, true)?;
                        s.inbox_offset = *offset;
                    }
                }
                s.inbox_cursor = s
                    .inbox_cursor
                    .max(upto.checked_add(1).ok_or(ResourceExhausted)?);
            } else {
                self.accept(ctx, &mut s, e, false)?;
            }
        }
        let bytes = serde_json::to_vec(&s).map_err(|_| InvalidArgument)?;
        if bytes.len() > MAX_STATE_BYTES {
            return Err(ResourceExhausted);
        }
        ctx.write_file(STATE_PATH, &bytes)?;
        s.concierge.save(ctx)
    }
    fn inbox<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &State,
        events: &[Event],
    ) -> Result<BTreeMap<u64, (Event, u64)>> {
        let wakes: Vec<_> = events
            .iter()
            .filter(|e| e.kind == "runtime.inbox")
            .collect();
        let mut upto = None;
        for wake in &wakes {
            if wake.source != self.0.coglet {
                return Err(InvalidArgument);
            }
            let index = inbox_index(wake).ok_or(InvalidArgument)?;
            upto = Some(upto.map_or(index, |v: u64| v.max(index)));
        }
        let Some(upto) = upto.filter(|n| *n >= s.inbox_cursor) else {
            return Ok(BTreeMap::new());
        };
        let mut staged = BTreeMap::new();
        for (row, offset) in
            coglet_fast_loop::inbox::read_rows(ctx, s.inbox_offset, s.inbox_cursor, upto)?
        {
            let index = row["index"].as_u64().ok_or(InvalidArgument)?;
            let event = &row["event"];
            if event["kind"] == "runtime.action_rejected"
                && event["payload"]["correlation_id"] != event["correlation_id"]
            {
                return Err(InvalidArgument);
            }
            for wake in &wakes {
                if inbox_index(wake) == Some(index)
                    && (wake.payload.get("id").and_then(Cbor::as_text) != row["id"].as_str()
                        || Some(wake.correlation_id.as_str()) != event["correlation_id"].as_str())
                {
                    return Err(InvalidArgument);
                }
            }
            let bytes = coglet_types::encode("common::event", &to_cbor(event.clone())?)
                .map_err(|_| InvalidArgument)?;
            staged.insert(
                index,
                (
                    coglet_types::decode_typed("common::event", &bytes)
                        .map_err(|_| InvalidArgument)?,
                    offset,
                ),
            );
        }
        if staged.len() as u64 != upto - s.inbox_cursor + 1 {
            return Err(InvalidArgument);
        }
        Ok(staged)
    }
    fn accept<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut State,
        e: &Event,
        inbox: bool,
    ) -> Result<()> {
        if e.kind == "llm.reply" && inbox && e.source == self.0.llm_sender {
            return self.concierge_reply(ctx, s, e);
        }
        let authority = match e.kind.as_str() {
            "memory.snapshot" => match &s.safety.config {
                Some(c) => &c.memory,
                None => return Ok(()),
            },
            "user.request" | "user.steer" => &self.0.user,
            "world.observation" | "world.surprise" => &self.0.world,
            "slow.start" | "slow.step" | "slow.resume" | "slow.release" | "slow.cancel"
            | "slow.set_aside" => &self.0.slow,
            "body.paused" => &self.0.body,
            "action.outcome" if inbox && e.source == self.0.body => &self.0.body,
            "action.outcome" | "runtime.action_rejected" if inbox && e.source == self.0.coglet => {
                &self.0.coglet
            }
            _ => return Ok(()),
        };
        if &e.source != authority || s.seen.get(authority).is_some_and(|seq| e.seq <= *seq) {
            return Ok(());
        }
        s.seen.insert(authority.clone(), e.seq);
        self.route(ctx, s, e)
    }
    fn emit<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        e: &Event,
        cap: &str,
        args: BTreeMap<String, Cbor>,
    ) -> Result<String> {
        let id = ctx.next_id()?;
        ctx.emit(&Action {
            id: id.clone(),
            coglet: self.0.coglet.clone(),
            capability: cap.into(),
            args,
            deadline: ctx
                .logical_time
                .checked_add(self.0.action_deadline_us)
                .ok_or(InvalidArgument)?,
            correlation_id: e.correlation_id.clone(),
        })?;
        Ok(id)
    }
    fn notify<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        e: &Event,
        cap: &str,
        payload: Value,
    ) -> Result<String> {
        self.emit(ctx, e, cap, map(payload)?)
    }
    fn control<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &State,
        e: &Event,
        kind: &str,
    ) -> Result<()> {
        self.notify(
            ctx,
            e,
            "slow.control",
            json!({"kind":kind,"lease":s.lease,"cursor":s.cursor}),
        )?;
        Ok(())
    }
    fn not_entered<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        e: &Event,
        retryable: bool,
    ) -> Result<()> {
        let p = payload(e)?;
        self.notify(ctx, e, "slow.control", json!({"kind":"not_entered","mission":p["mission"],"lease":p["lease"],"step":p["step"],"retryable":retryable}))?;
        Ok(())
    }
    fn preempt<H: Host>(&self, ctx: &mut Context<'_, H>, s: &mut State, e: &Event) -> Result<()> {
        if s.cursor.is_some() {
            self.control(ctx, s, e, "preempted")?;
        }
        s.cursor = None;
        s.mode = Mode::Idle;
        s.priority = 0;
        Ok(())
    }
    fn feature<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut State,
        e: &Event,
        identity: String,
        reason: Failure,
        key: &str,
    ) -> Result<bool> {
        if s.requested.len() >= 64 || s.requested.contains(&identity) {
            return Ok(false);
        }
        self.notify(
            ctx,
            e,
            "feature.request",
            json!({"reason":reason,"key":key,"event":e}),
        )?;
        s.requested.push(identity);
        Ok(true)
    }
    fn next_lease(s: &mut State) -> Result<()> {
        s.lease = s.lease.checked_add(1).ok_or(ResourceExhausted)?;
        Ok(())
    }
    fn forbid(s: &mut State, identity: String) {
        if s.forbidden.len() < 64 && !s.forbidden.contains(&identity) {
            s.forbidden.push(identity);
        }
    }
    fn skill(&self, trigger: &str) -> Option<&Skill> {
        self.0.skills.iter().find(|skill| skill.trigger == trigger)
    }
    /// Facts about the skills this router has installed, for scope checking.
    fn installed(&self, s: &State) -> skill_scope::Installed {
        let config = s.safety.config.as_ref();
        let triggers = || self.0.skills.iter().map(|k| k.trigger.clone());
        skill_scope::Installed {
            skills: triggers().collect(),
            revisions: config.map(|c| {
                c.skills
                    .iter()
                    .map(|(k, b)| (k.clone(), b.version))
                    .collect()
            }),
            withheld: triggers().filter(|t| !s.safety.allowed(t)).collect(),
        }
    }
    /// Opt-in bundle retrieval: `Ok(None)` when no scope catalog is installed.
    /// Metadata only; it neither runs the skills nor grants any capability.
    pub fn bundle<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &State,
        root: &str,
        limits: skill_scope::Limits,
    ) -> Result<Option<std::result::Result<skill_scope::Bundle, skill_scope::Refusal>>> {
        Ok(skill_scope::Catalog::load(ctx)?
            .map(|catalog| catalog.select(root, &self.installed(s), limits)))
    }
    fn scope_check<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &State,
        trigger: &str,
    ) -> std::result::Result<(), skill_scope::Refusal> {
        match skill_scope::Catalog::load(ctx) {
            Ok(Some(catalog)) => {
                // Set-aside skills keep their existing rollback path in `run`.
                let installed = skill_scope::Installed {
                    withheld: Default::default(),
                    ..self.installed(s)
                };
                catalog
                    .select(trigger, &installed, Default::default())
                    .map(drop)
            }
            Ok(None) => Ok(()),
            Err(_) => Err(skill_scope::Refusal::Catalog),
        }
    }
    fn run<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut State,
        e: &Event,
        skill: &Skill,
        step: Option<u64>,
    ) -> Result<()> {
        if s.flight.is_some() {
            return Err(Conflict);
        }
        if let Err(refusal) = self.scope_check(ctx, s, &skill.trigger) {
            if step.is_some() {
                self.not_entered(ctx, e, false)?;
            }
            if s.mode == Mode::Pausing {
                self.preempt(ctx, s, e)?;
            }
            return self.notify(
                ctx,
                e,
                "slow.route",
                json!({"reason":"skill_scope_refused","scope":refusal,"event":e,"lease":s.lease}),
            )
            .map(drop);
        }
        if !s.safety.allowed(&skill.trigger) {
            if let Some(entry) = s.safety.banned(&skill.trigger).cloned()
                && entry.rollback_version.is_some()
            {
                self.notify(
                    ctx,
                    e,
                    "optimizer.rollback",
                    json!({"skill":entry,"manage_port":true}),
                )?;
            }
            if step.is_some() {
                self.not_entered(ctx, e, false)?;
            }
            if s.mode == Mode::Pausing {
                self.preempt(ctx, s, e)?;
            }
            return self.slow(ctx, s, e, "skill_set_aside_or_memory_unavailable");
        }
        if step.is_some()
            && let Some(binding) = s
                .safety
                .config
                .as_ref()
                .and_then(|c| c.skills.get(&skill.trigger))
            && payload(e)?["version"].as_u64() != Some(binding.version)
        {
            self.not_entered(ctx, e, false)?;
            return self.slow(ctx, s, e, "skill_version_mismatch");
        }
        let state = s.safety.snapshot.as_ref().map_or_else(
            || s.world.clone(),
            |snapshot| json!({"body":s.world,"memory":snapshot.world}),
        );
        let identity = hash(&json!({"op":skill.capability,"args":skill.args,"state":state}))?;
        let action_identity = hash(&json!({"op":skill.capability,"args":skill.args}))?;
        let situation = situation(&state)?;
        if s.forbidden.len() >= 64
            || s.forbidden.contains(&identity)
            || s.tried.refused(
                &situation,
                &action_identity,
                &skill.capability,
                s.tried_tick,
            )
        {
            if s.mode == Mode::Pausing {
                self.preempt(ctx, s, e)?;
            }
            if step.is_some() {
                self.not_entered(ctx, e, false)?;
            }
            return self.slow(ctx, s, e, "no_repeat_on_surprise");
        }
        let mut args = skill.args.clone();
        args.insert("lease".into(), Cbor::Integer(s.lease.into()));
        args.insert(
            "expected_delta".into(),
            to_cbor(json!({"receipt":skill.expected,"world":s.safety.check(&skill.trigger)}))?,
        );
        let outcome = if step.is_some() {
            let p = payload(e)?;
            if p["progress"].is_null() {
                None
            } else {
                let counter: safety::ProgressCounter =
                    serde_json::from_value(p["progress"].clone()).map_err(|_| InvalidArgument)?;
                if !counter.valid() {
                    return Err(InvalidArgument);
                }
                Some(safety::OutcomeTracker::begin(
                    counter,
                    if s.progress_baseline_valid {
                        &s.world
                    } else {
                        &Value::Null
                    },
                ))
            }
        } else {
            None
        };
        let operation = hash(&json!({"op":skill.capability,"args":skill.args}))?;
        let id = self.emit(ctx, e, &skill.capability, args)?;
        s.progress_baseline_valid = false;
        s.last_attempt = Some(identity.clone());
        s.flight = Some(Flight {
            id,
            correlation_id: e.correlation_id.clone(),
            step,
            preserves_cursor: skill.preserves_cursor,
            expected: skill.expected.clone(),
            before: s.world.clone(),
            identity,
            action_identity,
            kind: skill.capability.clone(),
            situation,
            check: s.safety.check(&skill.trigger),
            outcome,
            operation: Some(operation),
            owner_stop: skill.trigger == "stop",
        });
        if step.is_none() {
            s.mode = Mode::Reflex;
            s.priority = skill.priority;
        }
        Ok(())
    }
    fn slow<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut State,
        e: &Event,
        reason: &str,
    ) -> Result<()> {
        s.asked_again = s.tried.ask(&situation(&s.world)?, s.tried_tick);
        self.notify(
            ctx,
            e,
            "slow.route",
            json!({"reason":reason,"event":e,"lease":s.lease,"asked_again":s.asked_again,"owner_activity":s.owner.context(ctx.logical_time)}),
        )?;
        Ok(())
    }
    fn reflex<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut State,
        e: &Event,
        skill: &Skill,
    ) -> Result<()> {
        if matches!(s.mode, Mode::Idle | Mode::Paused) {
            Self::next_lease(s)?;
            return self.run(ctx, s, e, skill, None);
        }
        if s.mode != Mode::Slow
            && (skill.priority < s.priority
                || skill.priority == s.priority
                    && !(s.mode == Mode::Pausing && s.pause_id.is_none()))
        {
            return self.slow(ctx, s, e, "body_busy");
        }
        let stop_during_healing = skill.trigger == "stop" && s.healing_pause;
        if s.mode == Mode::Pausing
            && (s.pause_id.is_some() || s.queued.is_none() && !stop_during_healing)
        {
            if s.queued.is_none() && !stop_during_healing {
                // Cancellation custody survives fence refusal, until a real ack.
                return self.slow(ctx, s, e, "body_busy");
            }
            // Still one pause handshake; replace only with a higher-priority reflex.
            s.queued = Some(Queued {
                trigger: skill.trigger.clone(),
                correlation_id: e.correlation_id.clone(),
            });
            s.priority = skill.priority;
            return Ok(());
        }
        s.healing_pause = false;
        Self::next_lease(s)?; // invalidates every queued Slow Loop step immediately
        s.mode = Mode::Pausing;
        s.priority = skill.priority;
        s.queued = Some(Queued {
            trigger: skill.trigger.clone(),
            correlation_id: e.correlation_id.clone(),
        });
        if let Some(cursor) = &mut s.cursor {
            cursor.uncertain |= s.flight.is_some();
            self.notify(
                ctx,
                e,
                "slow.control",
                json!({"kind":"pause","lease":s.lease,"cursor":cursor}),
            )?;
        }
        s.pause_correlation = Some(e.correlation_id.clone());
        s.pause_id = Some(self.notify(
            ctx,
            e,
            "body.pause",
            json!({"lease":s.lease,"action_id":s.flight.as_ref().map(|f| &f.id)}),
        )?);
        Ok(())
    }
    fn route<H: Host>(&self, ctx: &mut Context<'_, H>, s: &mut State, e: &Event) -> Result<()> {
        let p = payload(e)?;
        if e.kind == "memory.snapshot" {
            let snapshot = serde_json::from_value(p).map_err(|_| InvalidArgument)?;
            s.safety.install(snapshot)?;
            return Ok(());
        }
        if e.kind == "slow.set_aside" {
            if s.safety.config.is_none() {
                return Ok(());
            }
            let skill = text(&p, "skill")?;
            let version = p["version"]
                .as_u64()
                .filter(|v| *v > 0)
                .ok_or(InvalidArgument)?;
            if skill.is_empty() || skill.len() > 128 || skill.chars().any(char::is_control) {
                return Err(InvalidArgument);
            }
            s.safety.deny_version(skill, version)?;
            self.notify(ctx,e,"memory.write",json!({"method":"memory.write","coworld":s.safety.config.as_ref().map(|c|&c.coworld),"expected_revision":s.safety.snapshot.as_ref().map(|s|s.revision),"write":{"kind":"set_aside","entry":{"skill_id":skill,"version":version,"reason":"not_serving_goal","set_aside_at":ctx.logical_time,"rollback_version":null}}}))?;
            return Ok(());
        }
        if e.kind == "world.observation" {
            s.owner.observe(
                ctx.logical_time,
                coglet_fast_loop::policy::OwnerObservation::deserialize(&p["owner"]).ok(),
            );
            if p["state"].is_object() {
                s.world = p["state"].clone();
                s.progress_baseline_valid = s.flight.is_none() && s.mode != Mode::Pausing;
                if s.world["alive"]
                    .as_bool()
                    .is_some_and(|alive| s.healer.observe(alive, ctx.logical_time))
                {
                    return self.heal(ctx, s, e, "death_loop");
                }
            }
        }
        if e.kind == "world.surprise"
            && let Some(identity) = s.last_attempt.clone()
        {
            Self::forbid(s, identity);
        }
        let user = matches!(e.kind.as_str(), "user.request" | "user.steer");
        if user {
            let status = concierge::status(&p);
            if !status {
                s.concierge.supersede();
                let intent = p["intent"].as_str().unwrap_or_default();
                if self.skill(intent).is_some() {
                    if intent == "stop" {
                        s.stop_epoch = s.stop_epoch.checked_add(1).ok_or(ResourceExhausted)?;
                    } else {
                        s.healer.owner_instruction();
                    }
                }
            }
            if status || p["intent"].as_str().and_then(|t| self.skill(t)).is_none() {
                return self.concierge_input(ctx, s, e, &p, status);
            }
        }
        if s.healer.halted && matches!(e.kind.as_str(), "world.observation" | "world.surprise") {
            return Ok(());
        }
        match e.kind.as_str() {
            "user.request" | "user.steer" | "world.observation" | "world.surprise"
                if e.kind != "world.surprise"
                    || p["reflex"]
                        .as_str()
                        .and_then(|t| self.skill(t))
                        .is_some_and(|skill| skill.priority > 0) =>
            {
                let trigger = if user {
                    p["intent"].as_str()
                } else {
                    p["reflex"].as_str()
                };
                if let Some(skill) = trigger.and_then(|t| self.skill(t)) {
                    if skill.priority > 0 {
                        self.reflex(ctx, s, e, skill)?;
                    } else if s.mode == Mode::Idle {
                        Self::next_lease(s)?;
                        self.run(ctx, s, e, skill, None)?;
                    } else {
                        self.slow(ctx, s, e, "body_busy")?;
                    }
                } else {
                    self.slow(ctx, s, e, "novel_or_multistep")?;
                }
            }
            "world.surprise" => {
                let reason: Failure =
                    serde_json::from_value(p["reason"].clone()).unwrap_or(Failure::Other);
                let key = p["key"].as_str().unwrap_or("unknown");
                if key.len() > 128 {
                    return Err(InvalidArgument);
                }
                let count = if reason == Failure::PolicySurprise {
                    if !s.surprises.contains_key(key) && s.surprises.len() >= 64 {
                        return self.slow(ctx, s, e, "surprise_capacity");
                    }
                    let n = s.surprises.entry(key.into()).or_default();
                    *n = n.saturating_add(1);
                    *n
                } else {
                    0
                };
                let identity = format!("{reason:?}:{key}");
                if !capability_gap(reason, count)
                    || !self.feature(ctx, s, e, identity, reason, key)?
                {
                    self.slow(ctx, s, e, "tactical_recovery")?;
                }
            }
            "slow.cancel" => {
                let mission = text(&p, "mission")?;
                if s.mode == Mode::Idle {
                    self.notify(
                        ctx,
                        e,
                        "slow.control",
                        json!({"kind":"cancelled","mission":mission,"lease":s.lease}),
                    )?;
                } else if s.cursor.as_ref().is_some_and(|c| c.mission == mission) {
                    // Reuse the physical pause fence. An absent queued reflex
                    // denotes cancellation, never permission to skip the fence.
                    Self::next_lease(s)?;
                    s.mode = Mode::Pausing;
                    s.queued = None;
                    s.healing_pause = false;
                    s.pause_correlation = Some(e.correlation_id.clone());
                    s.pause_id = Some(self.notify(
                        ctx,
                        e,
                        "body.pause",
                        json!({"lease":s.lease,"action_id":s.flight.as_ref().map(|f|&f.id)}),
                    )?);
                } else {
                    self.notify(
                        ctx,
                        e,
                        "slow.control",
                        json!({"kind":"cancellation_failed","mission":mission,"lease":s.lease}),
                    )?;
                }
            }
            "slow.start"
                if s.mode != Mode::Idle
                    || s.healer.halted
                    || !p["stop_epoch"].is_null()
                        && p["stop_epoch"].as_u64() != Some(s.stop_epoch) =>
            {
                self.notify(
                    ctx,
                    e,
                    "slow.control",
                    json!({"kind":"acquisition_failed","mission":text(&p,"mission")?}),
                )?;
            }
            "slow.start" => {
                let mission = text(&p, "mission")?;
                if mission.is_empty() || mission.len() > 128 {
                    return Err(InvalidArgument);
                }
                Self::next_lease(s)?;
                s.cursor = Some(Cursor {
                    mission: mission.into(),
                    verified_step: 0,
                    uncertain: false,
                });
                s.mode = Mode::Slow;
                self.control(ctx, s, e, "acquired")?;
            }
            "slow.step" => {
                let Some(cursor) = s.cursor.as_ref() else {
                    return self.slow(ctx, s, e, "stale_cursor");
                };
                if p["mission"] != cursor.mission
                    || p["step"].as_u64() != cursor.verified_step.checked_add(1)
                    || cursor.uncertain
                {
                    return self.slow(ctx, s, e, "stale_cursor");
                }
                // A duplicate of a possibly entered attempt is not a rejection.
                if s.flight
                    .as_ref()
                    .is_some_and(|f| f.step == p["step"].as_u64())
                {
                    return self.slow(ctx, s, e, "body_busy");
                }
                if s.mode != Mode::Slow || p["lease"].as_u64() != Some(s.lease) {
                    return self.not_entered(ctx, e, true);
                }
                let Some(skill) = p["skill"].as_str().and_then(|t| self.skill(t)) else {
                    let key = text(&p, "skill")?;
                    if key.len() > 128 {
                        return Err(InvalidArgument);
                    }
                    let identity = format!("MissingSkill:{key}");
                    self.feature(ctx, s, e, identity, Failure::MissingSkill, key)?;
                    self.not_entered(ctx, e, false)?;
                    return self.slow(ctx, s, e, "missing_skill");
                };
                if skill.priority > 0 {
                    return self.not_entered(ctx, e, false);
                }
                self.run(ctx, s, e, skill, p["step"].as_u64())?;
            }
            "body.paused" if s.mode == Mode::Pausing => {
                if s.pause_id.is_none()
                    || p["lease"].as_u64() != Some(s.lease)
                    || p["pause_id"].as_str() != s.pause_id.as_deref()
                {
                    return Ok(());
                }
                // Ack guarantees the old effect cannot still execute. Without its
                // receipt, its cursor remains uncertain and cannot be resumed.
                s.progress_baseline_valid &= s.flight.is_none();
                s.flight = None;
                s.last_attempt = None;
                s.pause_id = None;
                s.pause_correlation = None;
                s.healing_pause = false;
                let Some(queued) = s.queued.take() else {
                    if s.cursor.is_some() {
                        self.control(ctx, s, e, "cancelled")?;
                    }
                    s.cursor = None;
                    s.mode = Mode::Idle;
                    s.priority = 0;
                    return Ok(());
                };
                let skill = self.skill(&queued.trigger).ok_or(Conflict)?;
                let mut cause = e.clone();
                cause.correlation_id = queued.correlation_id;
                self.run(ctx, s, &cause, skill, None)?;
            }
            "action.outcome" | "runtime.action_rejected"
                if s.pause_id.as_deref() == p["id"].as_str() && s.pause_id.is_some() =>
            {
                if s.pause_correlation.as_deref() != Some(&e.correlation_id) {
                    return Ok(());
                }
                if p["status"] == "succeeded"
                    && p["result"]["paused"] == true
                    && p["result"]["lease"].as_u64() == Some(s.lease)
                {
                    let mut ack = e.clone();
                    ack.kind = "body.paused".into();
                    ack.payload = map(json!({"lease":s.lease,"pause_id":s.pause_id}))?;
                    return self.route(ctx, s, &ack);
                }
                // Refusal/failure is NOT a physical fence. Retain custody, surface
                // reconciliation, and never emit the queued reflex speculatively.
                s.pause_id = None; // definitive terminal: a later reflex may retry the fence
                s.pause_correlation = None;
                let mission = s.cursor.as_ref().map(|c| c.mission.clone());
                if s.queued.is_some() {
                    s.cursor = None; // reflex preemption is irreversible
                } // cancellation retains identity for a fresh fence retry
                self.slow(ctx, s, e, "pause_unconfirmed")?;
                let kind = if s.queued.is_none() {
                    "cancellation_failed"
                } else {
                    "preempted"
                };
                if mission.is_some() {
                    self.notify(
                        ctx,
                        e,
                        "slow.control",
                        json!({"kind":kind,"mission":mission,"lease":s.lease,"cursor":s.cursor,"body_unconfirmed":true}),
                    )?;
                }
            }
            "action.outcome" | "runtime.action_rejected" => {
                let Some(f) = s.flight.as_ref() else {
                    return Ok(());
                };
                if p["id"].as_str() != Some(&f.id) || e.correlation_id != f.correlation_id {
                    return Ok(());
                }
                let f = s.flight.take().ok_or(Conflict)?;
                let progress = f.outcome.as_ref().map(|outcome| {
                    outcome.evidence(&p["result"]["state"], &p["result"]["evidence"])
                });
                let delta_failed = progress.as_ref().is_some_and(Value::is_null);
                let success = p["status"] == "succeeded"
                    && !s.forbidden.contains(&f.identity)
                    && p["result"]["state"].is_object()
                    && f.expected.verify(&f.before, &p["result"]["state"])
                    && f.check.as_ref().is_none_or(|check| {
                        s.safety.verify(check, &f.id, &p["result"]["evidence"])
                    });
                s.tried_tick = s.tried_tick.saturating_add(1);
                if !f.kind.is_empty() {
                    s.tried.note(
                        &f.situation,
                        &f.action_identity,
                        &f.kind,
                        success,
                        s.tried_tick,
                    );
                }
                s.last_attempt = None;
                s.progress_baseline_valid = success;
                if success {
                    s.world = p["result"]["state"].clone();
                } else {
                    Self::forbid(s, f.identity.clone());
                    self.slow(ctx, s, e, "tactical_recovery")?;
                    self.notify(ctx, e, "surprise.record", json!({"identity":f.identity,"expected":f.check,"receipt":p,"state_hash":hash(&s.world)?}))?;
                    if let Some(check) = &f.check {
                        let key = format!("{}:{}", check.skill, check.version);
                        if s.safety.surprises.len() >= 128 && !s.safety.surprises.contains_key(&key)
                        {
                            return Err(ResourceExhausted);
                        }
                        let count = s.safety.surprises.entry(key.clone()).or_default();
                        *count = count.saturating_add(1);
                        if *count >= SURPRISE_LIMIT {
                            s.safety.deny_version(&check.skill, check.version)?;
                            self.notify(ctx,e,"memory.write",json!({"method":"memory.write","coworld":s.safety.config.as_ref().map(|c|&c.coworld),"expected_revision":s.safety.snapshot.as_ref().map(|s|s.revision),"write":{"kind":"set_aside","entry":{"skill_id":check.skill,"version":check.version,"reason":"repeated_expected_delta_surprise","set_aside_at":ctx.logical_time,"rollback_version":null}}}))?;
                            self.feature(ctx, s, e, key, Failure::PolicySurprise, &check.skill)?;
                        }
                    }
                }
                if success && delta_failed {
                    Self::forbid(s, f.identity.clone());
                }
                if let Some(op) = &f.operation
                    && !f.owner_stop
                    && s.healer
                        .receipt(op, success && !delta_failed, ctx.logical_time)
                {
                    return self.heal(ctx, s, e, "failed_act_loop");
                }
                if s.healing_pause {
                    return Ok(());
                }
                if let Some(step) = f.step {
                    if let Some(cursor) = &mut s.cursor {
                        if success {
                            cursor.verified_step = step;
                            cursor.uncertain = false;
                            let evidence = progress.unwrap_or(Value::Null);
                            self.notify(ctx,e,"slow.control",json!({"kind":"verified","lease":s.lease,"cursor":s.cursor,"receipt_id":f.id,"evidence":evidence,"transition":{"command":f.kind,"expected":f.expected,"before":f.before,"after":p["result"]["state"]}}))?;
                        } else {
                            cursor.uncertain = true;
                        }
                    }
                    if s.mode == Mode::Slow && !success {
                        self.preempt(ctx, s, e)?;
                    }
                } else if s.mode != Mode::Pausing {
                    if s.cursor.is_some()
                        && success
                        && f.preserves_cursor
                        && !s.cursor.as_ref().is_some_and(|c| c.uncertain)
                    {
                        s.mode = Mode::Paused;
                        self.control(ctx, s, e, "resume_available")?;
                    } else {
                        self.preempt(ctx, s, e)?;
                    }
                }
            }
            "slow.release" if matches!(s.mode, Mode::Slow | Mode::Paused) && s.flight.is_none() => {
                let cursor = s.cursor.as_ref().ok_or(Conflict)?;
                if p["lease"].as_u64() != Some(s.lease) || p["mission"] != cursor.mission {
                    return self.slow(ctx, s, e, "stale_cursor");
                }
                self.control(ctx, s, e, "released")?;
                s.cursor = None;
                s.mode = Mode::Idle;
                s.priority = 0;
            }
            "slow.resume" if s.mode == Mode::Paused => {
                let cursor = s.cursor.as_ref().ok_or(Conflict)?;
                if cursor.uncertain
                    || p["lease"].as_u64() != Some(s.lease)
                    || p["mission"] != cursor.mission
                    || p["verified_step"].as_u64() != Some(cursor.verified_step)
                {
                    return self.slow(ctx, s, e, "preempted");
                }
                Self::next_lease(s)?;
                s.mode = Mode::Slow;
                s.priority = 0;
                self.control(ctx, s, e, "resume")?;
            }
            _ => self.slow(ctx, s, e, "body_busy")?,
        }
        Ok(())
    }
}
fn inbox_index(e: &Event) -> Option<u64> {
    e.payload.get("index")?.as_integer()?.try_into().ok()
}
fn text<'a>(p: &'a Value, key: &str) -> Result<&'a str> {
    p[key].as_str().ok_or(InvalidArgument)
}
fn payload(e: &Event) -> Result<Value> {
    Ok(Value::Object(
        e.payload
            .iter()
            .map(|(k, v)| Ok((k.clone(), to_json(v)?)))
            .collect::<Result<_>>()?,
    ))
}
fn to_cbor(v: Value) -> Result<Cbor> {
    coglet_fast_loop::json_to_cbor(&v)
}
fn map(v: Value) -> Result<BTreeMap<String, Cbor>> {
    let Value::Object(v) = v else {
        return Err(InvalidArgument);
    };
    v.into_iter().map(|(k, v)| Ok((k, to_cbor(v)?))).collect()
}
