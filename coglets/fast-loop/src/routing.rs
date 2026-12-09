//! Live, deterministic routing and single-body custody (private application protocol).
//!
//! Only this driver emits body actions. A body adapter MUST drain/fence the old
//! lease before acknowledging `body.pause`; staging a pause is not completion.
//! Effects and this checkpoint commit atomically in the runtime's step overlay.
use coglet_guest_rust::{Action, Context, Event, Host, HostError};
use coglet_types::Value as Cbor;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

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
    /// Zero is ordinary work; larger values preempt smaller priorities.
    pub priority: u8,
    /// Whether a verified reflex preserves the suspended cursor's preconditions.
    pub preserves_cursor: bool,
}
pub struct Config {
    pub coglet: String,
    pub user: String,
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
    /// Fixed deployment authorities only; sequence numbers are source-global.
    seen: BTreeMap<String, u64>,
    /// Bounded per-key surprise counters and one-shot feature-request latches.
    surprises: BTreeMap<String, u64>,
    requested: Vec<String>,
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
/// Unknown failures are tactical, not evidence that code needs synthesizing.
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
    pub fn load<H: Host>(&self, ctx: &mut Context<'_, H>) -> Result<State, HostError> {
        let Some(bytes) = ctx.read_file(STATE_PATH)? else {
            return Ok(State::default());
        };
        if bytes.len() > MAX_STATE_BYTES {
            return Err(HostError::ResourceExhausted);
        }
        let s: State = serde_json::from_slice(&bytes).map_err(|_| HostError::InvalidArgument)?;
        if s.seen.len() > 5 || s.surprises.len() > 64 || s.requested.len() > 64 {
            return Err(HostError::ResourceExhausted);
        }
        Ok(s)
    }
    /// All live input is authenticated, deduplicated and routed before any planner
    /// work. No LLM or remote-memory import is made here. At most 64 events/step.
    pub fn wake<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        events: &[Event],
    ) -> Result<bool, HostError> {
        if events.len() > 64 || self.0.skills.len() > MAX_SKILLS {
            return Err(HostError::ResourceExhausted);
        }
        let mut s = self.load(ctx)?;
        let inbox = self.inbox(ctx, &s, events)?;
        let legacy = events.iter().any(|e| e.kind == "counter.state")
            || inbox
                .values()
                .any(|(e, _)| matches!(e.kind.as_str(), "policy.install" | "llm.reply"));
        for e in events {
            if e.kind == "runtime.inbox" {
                let upto = e
                    .payload
                    .get("index")
                    .and_then(Cbor::as_integer)
                    .and_then(|n| u64::try_from(n).ok())
                    .ok_or(HostError::InvalidArgument)?;
                if upto >= s.inbox_cursor {
                    for (_, (row, offset)) in inbox.range(s.inbox_cursor..=upto) {
                        self.accept(ctx, &mut s, row, true)?;
                        s.inbox_offset = *offset;
                    }
                }
                s.inbox_cursor = s
                    .inbox_cursor
                    .max(upto.checked_add(1).ok_or(HostError::ResourceExhausted)?);
            } else {
                self.accept(ctx, &mut s, e, false)?;
            }
        }
        let bytes = serde_json::to_vec(&s).map_err(|_| HostError::InvalidArgument)?;
        if bytes.len() > MAX_STATE_BYTES {
            return Err(HostError::ResourceExhausted);
        }
        ctx.write_file(STATE_PATH, &bytes)?;
        Ok(legacy)
    }
    fn inbox<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &State,
        events: &[Event],
    ) -> Result<BTreeMap<u64, (Event, u64)>, HostError> {
        let wakes: Vec<_> = events
            .iter()
            .filter(|e| e.kind == "runtime.inbox")
            .collect();
        let mut upto = None;
        for wake in &wakes {
            if wake.source != self.0.coglet {
                return Err(HostError::InvalidArgument);
            }
            let index = wake
                .payload
                .get("index")
                .and_then(Cbor::as_integer)
                .and_then(|n| u64::try_from(n).ok())
                .ok_or(HostError::InvalidArgument)?;
            upto = Some(upto.map_or(index, |v: u64| v.max(index)));
        }
        let Some(upto) = upto.filter(|n| *n >= s.inbox_cursor) else {
            return Ok(BTreeMap::new());
        };
        let bytes = ctx
            .read_file_range("/data/inbox.jsonl", s.inbox_offset, 1024 * 1024)?
            .ok_or(HostError::InvalidArgument)?;
        let mut offset = s.inbox_offset;
        let mut staged = BTreeMap::new();
        // Validate the entire announced range before applying any line/effect.
        for (i, segment) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
            let index = s
                .inbox_cursor
                .checked_add(i as u64)
                .ok_or(HostError::ResourceExhausted)?;
            if index > upto {
                break;
            }
            if segment.last() != Some(&b'\n') {
                return Err(HostError::ResourceExhausted);
            }
            let line = std::str::from_utf8(&segment[..segment.len() - 1])
                .map_err(|_| HostError::InvalidArgument)?;
            offset = offset
                .checked_add(segment.len() as u64)
                .ok_or(HostError::ResourceExhausted)?;
            let row: Value = serde_json::from_str(line).map_err(|_| HostError::InvalidArgument)?;
            if serde_json::to_string(&row).map_err(|_| HostError::InvalidArgument)? != line
                || row["index"].as_u64() != Some(index)
                || row["sender"] != row["event"]["source"]
            {
                return Err(HostError::InvalidArgument);
            }
            coglet_types::validate("abi::inbox-message", &to_cbor(row.clone())?)
                .map_err(|_| HostError::InvalidArgument)?;
            let event = &row["event"];
            let schema = match event["kind"].as_str() {
                Some("llm.reply") => Some("abi::llm-reply"),
                Some("action.outcome") => Some("common::action-outcome"),
                Some("runtime.action_rejected") => Some("abi::action-rejection"),
                _ => None,
            };
            if let Some(schema) = schema {
                coglet_types::validate(schema, &to_cbor(event["payload"].clone())?)
                    .map_err(|_| HostError::InvalidArgument)?;
                if event["kind"] != "llm.reply"
                    && event["payload"]["correlation_id"] != event["correlation_id"]
                {
                    return Err(HostError::InvalidArgument);
                }
            }
            for wake in &wakes {
                if wake
                    .payload
                    .get("index")
                    .and_then(Cbor::as_integer)
                    .and_then(|n| u64::try_from(n).ok())
                    == Some(index)
                    && (wake.payload.get("id").and_then(Cbor::as_text) != row["id"].as_str()
                        || Some(wake.correlation_id.as_str()) != event["correlation_id"].as_str())
                {
                    return Err(HostError::InvalidArgument);
                }
            }
            let bytes = coglet_types::encode("common::event", &to_cbor(event.clone())?)
                .map_err(|_| HostError::InvalidArgument)?;
            staged.insert(
                index,
                (
                    coglet_types::decode_typed("common::event", &bytes)
                        .map_err(|_| HostError::InvalidArgument)?,
                    offset,
                ),
            );
        }
        if staged.len() as u64 != upto - s.inbox_cursor + 1 {
            return Err(HostError::InvalidArgument);
        }
        Ok(staged)
    }
    fn accept<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut State,
        e: &Event,
        inbox: bool,
    ) -> Result<(), HostError> {
        let authority = match e.kind.as_str() {
            "user.request" => &self.0.user,
            "world.observation" | "world.surprise" => &self.0.world,
            "slow.start" | "slow.step" | "slow.resume" | "slow.release" => &self.0.slow,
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
    ) -> Result<String, HostError> {
        let id = ctx.next_id()?;
        ctx.emit(&Action {
            id: id.clone(),
            coglet: self.0.coglet.clone(),
            capability: cap.into(),
            args,
            deadline: ctx
                .logical_time
                .checked_add(self.0.action_deadline_us)
                .ok_or(HostError::InvalidArgument)?,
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
    ) -> Result<String, HostError> {
        self.emit(ctx, e, cap, map(payload)?)
    }
    fn next_lease(s: &mut State) -> Result<(), HostError> {
        s.lease = s.lease.checked_add(1).ok_or(HostError::ResourceExhausted)?;
        Ok(())
    }
    fn skill(&self, trigger: &str) -> Option<&Skill> {
        self.0.skills.iter().find(|skill| skill.trigger == trigger)
    }
    fn run<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut State,
        e: &Event,
        skill: &Skill,
        step: Option<u64>,
    ) -> Result<(), HostError> {
        if s.flight.is_some() {
            return Err(HostError::Conflict);
        }
        let mut args = skill.args.clone();
        args.insert("lease".into(), Cbor::Integer(s.lease.into()));
        let id = self.emit(ctx, e, &skill.capability, args)?;
        s.flight = Some(Flight {
            id,
            correlation_id: e.correlation_id.clone(),
            step,
            preserves_cursor: skill.preserves_cursor,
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
        s: &State,
        e: &Event,
        reason: &str,
    ) -> Result<(), HostError> {
        // Forward the original envelope, not a fresh LLM request. Goal reconciliation
        // and tactical retry belong to the consumer, never to Factory.
        self.notify(
            ctx,
            e,
            "slow.route",
            json!({"reason":reason,"event":e,"lease":s.lease}),
        )?;
        Ok(())
    }
    fn reflex<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut State,
        e: &Event,
        skill: &Skill,
    ) -> Result<(), HostError> {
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
        if s.mode == Mode::Pausing && s.pause_id.is_some() {
            // Still one pause handshake; replace only with a higher-priority reflex.
            s.queued = Some(Queued {
                trigger: skill.trigger.clone(),
                correlation_id: e.correlation_id.clone(),
            });
            s.priority = skill.priority;
            return Ok(());
        }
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
    fn route<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut State,
        e: &Event,
    ) -> Result<(), HostError> {
        let p = payload(e)?;
        match e.kind.as_str() {
            "user.request" | "world.observation" | "world.surprise"
                if e.kind != "world.surprise"
                    || p["reflex"]
                        .as_str()
                        .and_then(|t| self.skill(t))
                        .is_some_and(|skill| skill.priority > 0) =>
            {
                let trigger = if e.kind == "user.request" {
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
                    return Err(HostError::InvalidArgument);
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
                // Keep reason in the dedupe key: a tactical retry must not suppress
                // a later genuinely missing operation with the same context key.
                let identity = format!("{reason:?}:{key}");
                if capability_gap(reason, count)
                    && !s.requested.contains(&identity)
                    && s.requested.len() < 64
                {
                    self.notify(
                        ctx,
                        e,
                        "feature.request",
                        json!({"reason":reason,"key":key,"event":e}),
                    )?;
                    s.requested.push(identity);
                } else {
                    self.slow(ctx, s, e, "tactical_recovery")?;
                }
            }
            "slow.start" if s.mode == Mode::Idle => {
                let mission = text(&p, "mission")?;
                if mission.is_empty() || mission.len() > 128 {
                    return Err(HostError::InvalidArgument);
                }
                Self::next_lease(s)?;
                s.cursor = Some(Cursor {
                    mission: mission.into(),
                    verified_step: 0,
                    uncertain: false,
                });
                s.mode = Mode::Slow;
                self.notify(
                    ctx,
                    e,
                    "slow.control",
                    json!({"kind":"acquired","lease":s.lease,"cursor":s.cursor}),
                )?;
            }
            "slow.step" if s.mode == Mode::Slow && s.flight.is_none() => {
                let cursor = s.cursor.as_ref().ok_or(HostError::Conflict)?;
                if p["lease"].as_u64() != Some(s.lease)
                    || p["mission"] != cursor.mission
                    || p["step"].as_u64() != cursor.verified_step.checked_add(1)
                {
                    return self.slow(ctx, s, e, "stale_cursor");
                }
                let Some(skill) = p["skill"].as_str().and_then(|t| self.skill(t)) else {
                    let key = text(&p, "skill")?;
                    if key.len() > 128 {
                        return Err(HostError::InvalidArgument);
                    }
                    let identity = format!("MissingSkill:{key}");
                    if !s.requested.contains(&identity) && s.requested.len() < 64 {
                        self.notify(
                            ctx,
                            e,
                            "feature.request",
                            json!({"reason":"missing_skill","key":key,"event":e}),
                        )?;
                        s.requested.push(identity);
                    }
                    return self.slow(ctx, s, e, "missing_skill");
                };
                if skill.priority > 0 {
                    return self.reflex(ctx, s, e, skill);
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
                s.flight = None;
                s.pause_id = None;
                let queued = s.queued.take().ok_or(HostError::Conflict)?;
                let skill = self.skill(&queued.trigger).ok_or(HostError::Conflict)?;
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
                self.slow(ctx, s, e, "pause_unconfirmed")?;
                self.notify(ctx, e, "slow.control", json!({"kind":"preempted","lease":s.lease,"cursor":s.cursor,"body_unconfirmed":true}))?;
            }
            "action.outcome" | "runtime.action_rejected" => {
                let Some(f) = s.flight.as_ref() else {
                    return Ok(());
                };
                if p["id"].as_str() != Some(&f.id) || e.correlation_id != f.correlation_id {
                    return Ok(());
                }
                let f = s.flight.take().ok_or(HostError::Conflict)?;
                let success = p["status"] == "succeeded";
                if let Some(step) = f.step {
                    if let Some(cursor) = &mut s.cursor {
                        if success {
                            cursor.verified_step = step;
                            cursor.uncertain = false;
                        } else {
                            cursor.uncertain = true;
                        }
                    }
                    if success {
                        self.notify(
                            ctx,
                            e,
                            "slow.control",
                            json!({"kind":"verified","lease":s.lease,"cursor":s.cursor}),
                        )?;
                    }
                    if s.mode == Mode::Slow && !success {
                        self.slow(ctx, s, e, "tactical_recovery")?;
                        self.notify(
                            ctx,
                            e,
                            "slow.control",
                            json!({"kind":"preempted","lease":s.lease,"cursor":s.cursor}),
                        )?;
                        s.mode = Mode::Idle;
                        s.cursor = None;
                        s.priority = 0;
                    }
                } else if s.mode != Mode::Pausing {
                    if s.cursor.is_some()
                        && success
                        && f.preserves_cursor
                        && !s.cursor.as_ref().is_some_and(|c| c.uncertain)
                    {
                        s.mode = Mode::Paused;
                        self.notify(
                            ctx,
                            e,
                            "slow.control",
                            json!({"kind":"resume_available","lease":s.lease,"cursor":s.cursor}),
                        )?;
                    } else {
                        if s.cursor.is_some() {
                            self.notify(
                                ctx,
                                e,
                                "slow.control",
                                json!({"kind":"preempted","lease":s.lease,"cursor":s.cursor}),
                            )?;
                        }
                        s.cursor = None;
                        s.mode = Mode::Idle;
                        s.priority = 0;
                    }
                }
            }
            "slow.release" if matches!(s.mode, Mode::Slow | Mode::Paused) && s.flight.is_none() => {
                let cursor = s.cursor.as_ref().ok_or(HostError::Conflict)?;
                if p["lease"].as_u64() != Some(s.lease) || p["mission"] != cursor.mission {
                    return self.slow(ctx, s, e, "stale_cursor");
                }
                self.notify(
                    ctx,
                    e,
                    "slow.control",
                    json!({"kind":"released","lease":s.lease,"cursor":s.cursor}),
                )?;
                s.cursor = None;
                s.mode = Mode::Idle;
                s.priority = 0;
            }
            "slow.resume" if s.mode == Mode::Paused => {
                let cursor = s.cursor.as_ref().ok_or(HostError::Conflict)?;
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
                self.notify(
                    ctx,
                    e,
                    "slow.control",
                    json!({"kind":"resume","lease":s.lease,"cursor":s.cursor}),
                )?;
            }
            _ => self.slow(ctx, s, e, "body_busy")?,
        }
        Ok(())
    }
}
fn text<'a>(p: &'a Value, key: &str) -> Result<&'a str, HostError> {
    p[key].as_str().ok_or(HostError::InvalidArgument)
}
fn payload(e: &Event) -> Result<Value, HostError> {
    Ok(Value::Object(
        e.payload
            .iter()
            .map(|(k, v)| Ok((k.clone(), to_json(v)?)))
            .collect::<Result<_, HostError>>()?,
    ))
}
fn to_json(v: &Cbor) -> Result<Value, HostError> {
    Ok(match v {
        Cbor::Null => Value::Null,
        Cbor::Bool(v) => json!(v),
        Cbor::Text(v) => json!(v),
        Cbor::Integer(v) => {
            let n = i128::from(*v);
            if let Ok(v) = u64::try_from(n) {
                json!(v)
            } else {
                json!(i64::try_from(n).map_err(|_| HostError::InvalidArgument)?)
            }
        }
        Cbor::Array(v) => Value::Array(v.iter().map(to_json).collect::<Result<_, _>>()?),
        Cbor::Map(v) => Value::Object(
            v.iter()
                .map(|(k, v)| {
                    Ok((
                        k.as_text().ok_or(HostError::InvalidArgument)?.into(),
                        to_json(v)?,
                    ))
                })
                .collect::<Result<_, HostError>>()?,
        ),
        _ => return Err(HostError::InvalidArgument),
    })
}
fn to_cbor(v: Value) -> Result<Cbor, HostError> {
    Ok(match v {
        Value::Null => Cbor::Null,
        Value::Bool(v) => Cbor::Bool(v),
        Value::String(v) => Cbor::Text(v),
        Value::Number(v) => Cbor::Integer(if let Some(n) = v.as_u64() {
            n.into()
        } else {
            v.as_i64().ok_or(HostError::InvalidArgument)?.into()
        }),
        Value::Array(v) => Cbor::Array(v.into_iter().map(to_cbor).collect::<Result<_, _>>()?),
        Value::Object(v) => Cbor::Map(
            v.into_iter()
                .map(|(k, v)| Ok((Cbor::Text(k), to_cbor(v)?)))
                .collect::<Result<_, HostError>>()?,
        ),
    })
}
fn map(v: Value) -> Result<BTreeMap<String, Cbor>, HostError> {
    let Value::Object(v) = v else {
        return Err(HostError::InvalidArgument);
    };
    v.into_iter().map(|(k, v)| Ok((k, to_cbor(v)?))).collect()
}
