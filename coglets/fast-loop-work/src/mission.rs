//! Opt-in Slow Loop application protocol. The embedding authenticates routed
//! sources; only Fast Loop holds body authority. Checkpoint and effects commit in
//! one runtime transaction. Plans name installed skills, never raw actuators.
use coglet_fast_loop::{cbor_to_json, json_to_cbor};
use coglet_guest_rust::{Action, Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
type Result<T> = std::result::Result<T, HostError>;
pub const CONFIG: &str = "/code/slow-loop.json";
pub const STATE: &str = "/data/slow-loop.json";
#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub coglet: String,
    pub fast: String,
    pub planner: String,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reconcile {
    Extend,
    PreemptPause,
    Replace,
    Query,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub skill: String,
    #[serde(default)]
    pub state: TaskState,
}
#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    #[default]
    Pending,
    Running,
    Done,
    Cancelled,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UserIntent {
    pub request: String,
    pub reconciliation: Reconcile,
    pub mission: String,
    pub intent: String,
    pub total: u64,
    pub unit: String,
    pub phase: String,
    pub evidence: String,
    pub tasks: Vec<Task>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    pub unit: String,
    pub phase: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct IntentReport {
    pub mission: String,
    pub intent: String,
    pub status: String,
    pub progress: Progress,
    pub question: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Mission {
    pub id: String,
    pub intent: String,
    pub progress: Progress,
    pub evidence: String,
    pub tasks: Vec<Task>,
    pub status: String,
    pub lease: Option<u64>,
    pub step: u64,
    pub paused: bool,
    pub correlation: String,
    pub started: bool,
    #[serde(default)]
    pub dispatched_lease: Option<u64>,
}
#[derive(Default, Deserialize, Serialize)]
pub struct State {
    pub active: Option<Mission>,
    /// One tombstone, bounded independently of mission history.
    pub retired: Option<Mission>,
    pub cancelling: Option<String>,
    #[serde(default)]
    pub cancellation_failed: bool,
    pub seen: BTreeMap<String, u64>,
    pub requests: Vec<String>,
    pub missions: Vec<String>,
    pub config: Option<Config>,
}
fn bad() -> HostError {
    HostError::InvalidArgument
}
fn bounded(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)
}
fn emit<H: Host>(
    ctx: &mut Context<'_, H>,
    c: &Config,
    correlation: &str,
    cap: &str,
    v: Value,
) -> Result<()> {
    let coglet_types::Value::Map(args) = json_to_cbor(&v)? else {
        return Err(bad());
    };
    let id = ctx.next_id()?;
    ctx.emit(&Action {
        id,
        coglet: c.coglet.clone(),
        capability: cap.into(),
        args: args
            .into_iter()
            .map(|(k, v)| k.as_text().map(|k| (k.to_owned(), v)).ok_or_else(bad))
            .collect::<Result<_>>()?,
        deadline: ctx.logical_time.checked_add(1_000_000).ok_or_else(bad)?,
        correlation_id: correlation.into(),
    })
}
fn report<H: Host>(ctx: &mut Context<'_, H>, c: &Config, m: &Mission) -> Result<()> {
    let r = IntentReport {
        mission: m.id.clone(),
        intent: m.intent.clone(),
        status: m.status.clone(),
        progress: m.progress.clone(),
        question: (m.status == "needs_help")
            .then(|| "Please reconcile the interrupted mission.".into()),
    };
    let payload = serde_json::to_value(r).map_err(|_| bad())?;
    emit(ctx, c, &m.correlation, "intent.report", payload)
}
fn command<H: Host>(ctx: &mut Context<'_, H>, c: &Config, m: &Mission, cap: &str) -> Result<()> {
    let payload = json!({"mission":m.id,"lease":m.lease,"verified_step":m.step});
    emit(ctx, c, &m.correlation, cap, payload)
}
fn help<H: Host>(ctx: &mut Context<'_, H>, c: &Config, m: &mut Mission) -> Result<()> {
    m.status = "needs_help".into();
    report(ctx, c, m)
}
fn dispatch<H: Host>(ctx: &mut Context<'_, H>, c: &Config, s: &mut State) -> Result<()> {
    if s.cancelling.is_some() {
        return Ok(());
    }
    let Some(m) = &mut s.active else {
        return Ok(());
    };
    if m.paused || m.status != "working" {
        return Ok(());
    }
    if m.lease.is_none() {
        if m.started {
            return Ok(());
        }
        m.started = true;
        return command(ctx, c, m, "slow.start");
    }
    if m.tasks.iter().any(|t| t.state == TaskState::Running) {
        return Ok(());
    }
    if let Some(t) = m.tasks.iter_mut().find(|t| t.state == TaskState::Pending) {
        t.state = TaskState::Running;
        m.dispatched_lease = m.lease;
        let payload = json!({"mission":m.id,"lease":m.lease,"step":m.step.checked_add(1).ok_or_else(bad)?,"skill":t.skill});
        emit(ctx, c, &m.correlation, "slow.step", payload)?;
    } else {
        // Exhausting a plan is not evidence that the requested world target exists.
        m.status = if m.progress.done >= m.progress.total {
            "done"
        } else {
            "needs_help"
        }
        .into();
        command(ctx, c, m, "slow.release")?;
        report(ctx, c, m)?;
    }
    Ok(())
}
fn reconcile<H: Host>(
    ctx: &mut Context<'_, H>,
    c: &Config,
    s: &mut State,
    u: UserIntent,
    correlation: &str,
) -> Result<()> {
    if ![&u.request, &u.mission, &u.intent, &u.unit, &u.phase]
        .into_iter()
        .all(|v| bounded(v))
        || !matches!(
            u.evidence.as_str(),
            "changed" | "cleared" | "placed" | "collected"
        )
        || u.total == 0
        || u.tasks.len() > 64
        || u.tasks
            .iter()
            .any(|t| !bounded(&t.id) || !bounded(&t.skill) || t.state != TaskState::Pending)
        || u.tasks
            .iter()
            .enumerate()
            .any(|(i, t)| u.tasks[..i].iter().any(|o| o.id == t.id))
    {
        return Err(bad());
    }
    if s.requests.contains(&u.request) {
        return Ok(());
    }
    if s.requests.len() >= 128 {
        return Err(HostError::ResourceExhausted);
    }
    s.requests.push(u.request);
    match u.reconciliation {
        Reconcile::Query => {
            if let Some(m) = &s.active {
                report(ctx, c, m)?;
            }
            return Ok(());
        }
        Reconcile::Extend => {
            let m = s.active.as_mut().ok_or_else(bad)?;
            if m.id != u.mission
                || m.intent != u.intent
                || m.progress.unit != u.unit
                || m.progress.phase != u.phase
                || m.evidence != u.evidence
                || u.total < m.progress.total
                || m.tasks.len() + u.tasks.len() > 64
                || u.tasks.iter().any(|t| m.tasks.iter().any(|o| t.id == o.id))
                || (m.status != "working"
                    && !(m.status == "needs_help" && (s.cancellation_failed || !m.started)))
            {
                return Err(bad());
            }
            m.progress.total = u.total;
            m.tasks.extend(u.tasks);
            if !m.started {
                m.status = "working".into();
            }
            report(ctx, c, m)?;
        }
        Reconcile::PreemptPause => {
            let m = s.active.as_mut().ok_or_else(bad)?;
            if m.id != u.mission {
                return Err(bad());
            }
            m.paused = true;
            // Cancellation fences the body; this mission remains paused for replan,
            // not automatically replayed from a possibly unverified step.
            if s.cancelling.is_none() {
                command(ctx, c, m, "slow.cancel")?;
                s.cancelling = Some(m.id.clone());
            }
            report(ctx, c, m)?;
        }
        Reconcile::Replace => {
            if s.missions.contains(&u.mission) {
                return Err(HostError::Conflict);
            }
            if s.missions.len() >= 128 {
                return Err(HostError::ResourceExhausted);
            }
            s.missions.push(u.mission.clone());
            if let Some(mut old) = s.active.take() {
                for t in &mut old.tasks {
                    if t.state != TaskState::Done {
                        t.state = TaskState::Cancelled;
                    }
                }
                old.status = "failed".into();
                if s.cancelling.is_none() {
                    command(ctx, c, &old, "slow.cancel")?;
                    s.cancelling = Some(old.id.clone());
                }
                report(ctx, c, &old)?;
                // Preserve the physical owner, not an undispatched replacement.
                if s.cancelling.as_deref() == Some(&old.id) {
                    s.retired = Some(old);
                }
            }
            s.active = Some(Mission {
                id: u.mission,
                intent: u.intent,
                progress: Progress {
                    done: 0,
                    total: u.total,
                    unit: u.unit,
                    phase: u.phase,
                },
                evidence: u.evidence,
                tasks: u.tasks,
                status: "working".into(),
                lease: None,
                step: 0,
                paused: false,
                correlation: correlation.into(),
                started: false,
                dispatched_lease: None,
            });
            report(ctx, c, s.active.as_ref().unwrap())?;
        }
    }
    if s.cancellation_failed {
        let id = s.cancelling.as_deref().ok_or_else(bad)?;
        let owner = s
            .active
            .iter()
            .chain(s.retired.iter())
            .find(|m| m.id == id)
            .ok_or_else(bad)?;
        command(ctx, c, owner, "slow.cancel")?;
        s.cancellation_failed = false; // One retry per explicit, deduplicated intent.
    }
    dispatch(ctx, c, s)
}
fn control<H: Host>(ctx: &mut Context<'_, H>, c: &Config, s: &mut State, p: &Value) -> Result<()> {
    let kind = p["kind"].as_str().ok_or_else(bad)?;
    let id = p["cursor"]["mission"]
        .as_str()
        .or_else(|| p["mission"].as_str())
        .ok_or_else(bad)?;
    if kind == "cancellation_failed" && s.cancelling.as_deref() == Some(id) {
        s.cancellation_failed = true;
        if let Some(m) = &mut s.active {
            help(ctx, c, m)?;
        }
        return Ok(());
    }
    if kind == "cancelled" && s.cancelling.as_deref() == Some(id) {
        s.cancelling = None;
        s.cancellation_failed = false;
        if let Some(m) = s.active.as_mut().filter(|m| !m.started && !m.paused) {
            m.status = "working".into();
        }
        if let Some(m) = s.active.as_mut().filter(|m| m.id == id) {
            m.lease = None;
            help(ctx, c, m)?;
        }
        return dispatch(ctx, c, s);
    }
    let Some(m) = s.active.as_mut().filter(|m| m.id == id) else {
        return Ok(());
    };
    if s.cancelling.is_some() {
        return Ok(());
    }
    if kind == "acquisition_failed" && m.lease.is_none() {
        m.started = false;
        return help(ctx, c, m);
    }
    let lease = p["lease"].as_u64().filter(|v| *v > 0).ok_or_else(bad)?;
    if kind == "not_entered" {
        if m.dispatched_lease != Some(lease) || p["step"].as_u64() != m.step.checked_add(1) {
            return Ok(());
        }
        let Some(t) = m.tasks.iter_mut().find(|t| t.state == TaskState::Running) else {
            return Ok(());
        };
        t.state = TaskState::Pending;
        m.dispatched_lease = None;
        if p["retryable"] == true {
            m.paused |= m.lease == Some(lease);
        } else {
            help(ctx, c, m)?;
        }
        return dispatch(ctx, c, s);
    }
    match kind {
        "acquired" if m.lease.is_none() => {
            m.lease = Some(lease);
        }
        "verified" if m.lease == Some(lease) && m.status == "working" => {
            let step = p["cursor"]["verified_step"].as_u64().ok_or_else(bad)?;
            if step != m.step.checked_add(1).ok_or_else(bad)? {
                return Ok(());
            }
            let Some(t) = m.tasks.iter_mut().find(|t| t.state == TaskState::Running) else {
                return Ok(());
            };
            t.state = TaskState::Done;
            m.dispatched_lease = None;
            m.step = step;
            // Fast already committed this receipt. Missing/unusable counters
            // require reconciliation, not rollback of only the Slow cursor.
            if let Some(done) = p["evidence"][&m.evidence]
                .as_u64()
                .and_then(|n| m.progress.done.checked_add(n))
                .filter(|n| *n <= m.progress.total)
            {
                m.progress.done = done;
            } else {
                m.status = "needs_help".into();
            }
            report(ctx, c, m)?;
        }
        "pause" if m.lease.is_some_and(|old| lease > old) => {
            m.paused = true;
            m.lease = Some(lease);
        }
        "resume_available" if m.lease == Some(lease) => {
            command(ctx, c, m, "slow.resume")?;
        }
        "resume" if m.lease.is_some_and(|old| lease > old) => {
            m.paused = false;
            m.lease = Some(lease);
        }
        "preempted" => {
            m.paused = true;
            help(ctx, c, m)?;
        }
        _ => return Ok(()),
    }
    dispatch(ctx, c, s)
}
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<()> {
    let Some(raw) = ctx.read_file(CONFIG)? else {
        return Ok(());
    };
    if raw.len() > 4096 || events.len() > 64 {
        return Err(HostError::ResourceExhausted);
    }
    let c: Config = serde_json::from_slice(&raw).map_err(|_| bad())?;
    if [&c.coglet, &c.fast, &c.planner].iter().any(|v| !bounded(v)) || c.fast == c.planner {
        return Err(bad());
    }
    let mut s: State = match ctx.read_file(STATE)? {
        Some(raw) if raw.len() <= 65536 => serde_json::from_slice(&raw).map_err(|_| bad())?,
        Some(_) => return Err(HostError::ResourceExhausted),
        None => State::default(),
    };
    if s.config.as_ref().is_some_and(|old| old != &c) {
        return Err(HostError::PermissionDenied);
    }
    s.config = Some(c.clone());
    for e in events {
        let authority = match e.kind.as_str() {
            "slow.intent" => &c.planner,
            "slow.control" => &c.fast,
            _ => continue,
        };
        if &e.source != authority || s.seen.get(authority).is_some_and(|old| e.seq <= *old) {
            continue;
        }
        let p = Value::Object(
            e.payload
                .iter()
                .map(|(k, v)| Ok((k.clone(), cbor_to_json(v)?)))
                .collect::<Result<_>>()?,
        );
        if e.kind == "slow.intent" {
            let u = serde_json::from_value(p).map_err(|_| bad())?;
            reconcile(ctx, &c, &mut s, u, &e.correlation_id)?;
        } else {
            control(ctx, &c, &mut s, &p)?;
        }
        s.seen.insert(authority.clone(), e.seq);
    }
    let raw = serde_json::to_vec(&s).map_err(|_| bad())?;
    if raw.len() > 65536 {
        return Err(HostError::ResourceExhausted);
    }
    ctx.write_file(STATE, &raw)
}
