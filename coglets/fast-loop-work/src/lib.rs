//! Finite ADR-0051 ask consumer, using the SDK's real asynchronous gateway path.
//! Payload principals are not credentials: the host MUST authenticate event sources,
//! independently recheck exact actor/owner/scope grants at entry and disclosure,
//! and authorize llm.complete/provider export. This guest grants no authority.
pub mod actor;
pub mod many;
pub mod mission;
use coglet_fast_loop::{Budget, Command, Controller, Exhausted, FastLoop, PlanTerminalOutcome};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, coglet};
use coglet_memory::index::{
    INDEX_VERSION, Index, IndexError, IndexedRecord, MAX_INDEX_BYTES,
    MAX_TEXT_BYTES as MAX_MEM_TEXT_BYTES, Origin, Provenance,
};
use coglet_types::Value as Cbor;
use coglet_types::work_clock::ExecutionDeadline;
pub use coglet_types::work_clock::{
    CLOCK_PATH, ClockMapping, PROJECTION_PATH, RequestClock, RequestClocks,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{cell::RefCell, collections::BTreeMap};

pub const CONFIG_PATH: &str = "/code/fast-loop/work.json";
pub const STATE_PATH: &str = "/data/fast-loop-work.json";
pub const SEED_PATH: &str = "/code/memory/seed.json";
pub const MEMORY_STATE_PATH: &str = "/data/memory-state.json";
const LOOP_PATH: &str = "/data/fast-loop-ask.json";
pub const CATALOG_SHA256: &str = "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub catalog_sha256: String,
    pub router_source: String,
    pub owner: String,
    pub executor: String,
    pub llm_sender: String,
    pub route: String,
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn principal(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix).is_some_and(|s| hex(s, 64))
}
impl Config {
    fn valid(&self) -> bool {
        self.catalog_sha256 == CATALOG_SHA256
            && principal(&self.router_source, "surface:")
            && principal(&self.owner, "coglet:")
            && principal(&self.executor, "coglet:")
            && self.owner != self.executor
            && principal(&self.llm_sender, "hub:")
            && !self.route.is_empty()
            && self.route.len() <= 128
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    request: String,
    owner: String,
    executor: String,
    turn: String,
    call: String,
    epoch: u64,
    deadline: u64,
    correlation: String,
    // Old pending bindings have no executor-domain evidence. Retain their
    // replay fence but never resume them by interpreting an origin timestamp.
    #[serde(default)]
    execution: Option<ExecutionDeadline>,
    #[serde(default)]
    projection: Option<RequestClock>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    config: Option<Config>,
    // No eviction: exhaustion fails closed; a host-managed fresh installation is
    // needed to reset this lifetime replay fence. Never reset on config changes.
    ledger: Vec<String>,
    pending: Option<Binding>,
    #[serde(default)]
    last_time: Option<u64>,
    #[serde(default)]
    projection_mode: bool,
}
#[derive(Default)]
struct Ask {
    attempt: RefCell<Option<bool>>,
    result: RefCell<Option<Result<String, &'static str>>>,
}
impl Controller for Ask {
    type Plan = String;
    type Obs = String;
    fn observation_kind(&self) -> &str {
        "fast_loop.authorized_ask"
    }
    fn parse_observation(&self, v: &Value) -> Option<String> {
        v["text"].as_str().map(str::to_owned)
    }
    fn is_terminal(&self, _: &String) -> bool {
        false
    }
    fn decide(
        &self,
        _: &String,
        _: Option<&mut String>,
        _: &mut Budget,
    ) -> Result<Option<Command>, Exhausted> {
        Ok(None)
    }
    fn fallback(&self, _: &String) -> Option<Command> {
        None
    }
    fn wants_plan(&self, _: &String, _: Option<&String>) -> bool {
        true
    }
    fn plan_request(&self, obs: &String) -> Map<String, Value> {
        json!({"prompt":obs}).as_object().unwrap().clone()
    }
    fn plan_correlation_id(&self, _: &String, correlation: &str) -> Option<String> {
        Some(correlation.into())
    }
    fn plan_request_outcome(&self, _: &String, id: Option<&str>) {
        *self.attempt.borrow_mut() = Some(id.is_some());
    }
    fn parse_plan(&self, v: &Value) -> Option<String> {
        // Only the gateway's bounded answer shape, never natural-language commands.
        let m = v.as_object()?;
        let s = m.get("text")?.as_str()?;
        // HTTP adapters add measured token usage; recorded replies may omit it.
        let usage = m
            .get("input_tokens")
            .and_then(Value::as_u64)
            .zip(m.get("output_tokens").and_then(Value::as_u64));
        let shape = match m.len() {
            1 => true,
            3 => usage.is_some(),
            4 => usage.is_some_and(|(input, _)| {
                m.get("cached_tokens")
                    .and_then(Value::as_u64)
                    .is_some_and(|cached| cached <= input)
            }),
            _ => false,
        };
        (shape && !s.is_empty() && s.len() <= 4096).then(|| s.into())
    }
    fn plan_finished(&self, _: &String, _: &String) -> bool {
        true
    }
    fn plan_terminal_outcome(&self, _: &str, outcome: PlanTerminalOutcome<'_, String>) {
        *self.result.borrow_mut() = Some(match outcome {
            PlanTerminalOutcome::Succeeded(s) => Ok(s.clone()),
            PlanTerminalOutcome::Rejected => Err("invalid_argument"),
            PlanTerminalOutcome::Failed => Err("unavailable"),
            PlanTerminalOutcome::TimedOut => Err("deadline_exceeded"),
        });
    }
}
fn engine(c: &Config) -> FastLoop<Ask> {
    FastLoop::new(
        Ask::default(),
        coglet_fast_loop::Config {
            coglet: c.executor.clone(),
            llm_sender: c.llm_sender.clone(),
            route: c.route.clone(),
            tick_budget: 1,
            plan_ttl_ticks: 1,
            plan_timeout_ticks: u64::MAX,
            backoff_ticks: 0,
            action_deadline_us: 1,
            state_path: LOOP_PATH.into(),
        },
    )
}
fn text<'a>(e: &'a Event, key: &str) -> Option<&'a str> {
    e.payload.get(key)?.as_text()
}
fn number(e: &Event, key: &str) -> Option<u64> {
    u64::try_from(e.payload.get(key)?.as_integer()?).ok()
}
fn assignment(e: &Event, c: &Config) -> Option<(Binding, String, String)> {
    if e.kind != "intent.assign"
        || e.source != c.router_source
        || e.payload.len() != 9
        || text(e, "owner")? != c.owner
        || text(e, "executor")? != c.executor
        || !hex(&e.correlation_id, 32)
    {
        return None;
    }
    let kind = text(e, "kind")?;
    if !matches!(kind, "ask" | "remember" | "recall") {
        return None;
    }
    let request = text(e, "request")?;
    let turn = text(e, "turn")?;
    let call = text(e, "call")?;
    let epoch = number(e, "epoch")?;
    let deadline = number(e, "deadline")?;
    let body = text(e, "text")?;
    if !hex(request, 32)
        || !hex(turn, 32)
        || !hex(call, 32)
        || epoch == 0
        || deadline == 0
        || body.is_empty()
        || body.len() > 4096
    {
        return None;
    }
    Some((
        Binding {
            request: request.into(),
            owner: c.owner.clone(),
            executor: c.executor.clone(),
            turn: turn.into(),
            call: call.into(),
            epoch,
            deadline,
            correlation: e.correlation_id.clone(),
            execution: None,
            projection: None,
        },
        kind.into(),
        body.into(),
    ))
}
fn complete<H: Host>(
    ctx: &mut Context<'_, H>,
    p: &Binding,
    mapping: Option<&ClockMapping>,
    result: Result<String, &str>,
) -> Result<(), HostError> {
    let mut args = BTreeMap::from([
        ("request".into(), Cbor::Text(p.request.clone())),
        ("owner".into(), Cbor::Text(p.owner.clone())),
        ("executor".into(), Cbor::Text(p.executor.clone())),
        ("turn".into(), Cbor::Text(p.turn.clone())),
        ("call".into(), Cbor::Text(p.call.clone())),
        ("epoch".into(), Cbor::Integer(p.epoch.into())),
        ("deadline".into(), Cbor::Integer(p.deadline.into())),
    ]);
    let (status, summary) = match result {
        Ok(s) => ("succeeded", s),
        Err(code) => {
            args.insert(
                "error".into(),
                Cbor::Map(vec![
                    (Cbor::Text("code".into()), Cbor::Text(code.into())),
                    (
                        Cbor::Text("message".into()),
                        Cbor::Text("ask did not produce an authorized answer".into()),
                    ),
                    (Cbor::Text("retryable".into()), Cbor::Bool(false)),
                ]),
            );
            ("failed", String::new())
        }
    };
    args.insert("status".into(), Cbor::Text(status.into()));
    args.insert("summary".into(), Cbor::Text(summary));
    // An elapsed binding never exports a late answer. The WorkRouter owns its
    // terminal deadline/unknown receipt; do not manufacture a fresh deadline.
    let Some(execution) = &p.execution else {
        return Ok(());
    };
    if !execution.current(mapping, p.deadline, ctx.logical_time) {
        return Ok(());
    }
    let id = ctx.next_id()?;
    ctx.emit(&Action {
        id,
        coglet: p.executor.clone(),
        capability: "intent.complete".into(),
        args,
        deadline: execution.local_deadline,
        correlation_id: p.correlation.clone(),
    })
}
fn load_memory_snapshot<H: Host>(
    ctx: &mut Context<'_, H>,
) -> Result<(Index, Vec<IndexedRecord>), HostError> {
    let raw = match ctx.read_file(MEMORY_STATE_PATH)? {
        Some(bytes) => bytes,
        None => match ctx.read_file(SEED_PATH)? {
            Some(bytes) => bytes,
            None => {
                return Ok((
                    Index::build(INDEX_VERSION, vec![]).map_err(|_| HostError::InvalidArgument)?,
                    vec![],
                ));
            }
        },
    };
    if raw.len() > MAX_INDEX_BYTES {
        return Err(HostError::ResourceExhausted);
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct RawSnapshot {
        version: u32,
        records: Vec<IndexedRecord>,
    }
    let index = Index::decode(&raw).map_err(|_| HostError::InvalidArgument)?;
    let snap: RawSnapshot = serde_json::from_slice(&raw).map_err(|_| HostError::InvalidArgument)?;
    if snap.version != INDEX_VERSION {
        return Err(HostError::InvalidArgument);
    }
    Ok((index, snap.records))
}
fn clip_summary(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}
fn handle_memory_work<H: Host>(
    ctx: &mut Context<'_, H>,
    c: &Config,
    p: &Binding,
    mapping: Option<&ClockMapping>,
    kind: &str,
    body: &str,
) -> Result<(), HostError> {
    if kind == "remember" {
        if body.len() > MAX_MEM_TEXT_BYTES {
            return complete(ctx, p, mapping, Err("invalid_argument"));
        }
        let (mut index, _) = match load_memory_snapshot(ctx) {
            Ok(loaded) => loaded,
            Err(_) => return complete(ctx, p, mapping, Err("unavailable")),
        };
        let record = IndexedRecord {
            id: format!("rem:{}", p.request),
            text: body.to_owned(),
            revision: 1,
            provenance: Provenance {
                origin: Origin::Local,
                source_id: c.router_source.clone(),
                source_generation: 1,
                owner_principal: c.owner.clone(),
                scope: "face:local".into(),
            },
        };
        if let Err(err) = index.write_local(record, None) {
            let code = match err {
                IndexError::Limit(_) => "resource_exhausted",
                _ => "invalid_argument",
            };
            return complete(ctx, p, mapping, Err(code));
        }
        let Ok(encoded) = index.encode() else {
            return complete(ctx, p, mapping, Err("resource_exhausted"));
        };
        ctx.write_file(MEMORY_STATE_PATH, &encoded)?;
        return complete(
            ctx,
            p,
            mapping,
            Ok(format!("Remembered: {}", clip_summary(body, 200))),
        );
    }
    let (index, records) = match load_memory_snapshot(ctx) {
        Ok(loaded) => loaded,
        Err(_) => return complete(ctx, p, mapping, Err("unavailable")),
    };
    let candidates = match index.query(body, 5) {
        Ok(cands) => cands,
        Err(IndexError::Malformed) => Vec::new(),
        Err(_) => return complete(ctx, p, mapping, Err("invalid_argument")),
    };
    if candidates.is_empty() {
        return complete(ctx, p, mapping, Ok("No matching memory found.".into()));
    }
    let by_id: BTreeMap<&str, &str> = records
        .iter()
        .filter(|r| r.provenance.owner_principal == c.owner)
        .map(|r| (r.id.as_str(), r.text.as_str()))
        .collect();
    let mut lines = Vec::new();
    for cand in candidates {
        if let Some(text) = by_id.get(cand.id.as_str()) {
            lines.push(format!("[{}] {}", cand.id, clip_summary(text, 400)));
        }
    }
    let summary = if lines.is_empty() {
        "No matching memory found.".into()
    } else {
        clip_summary(&lines.join("\n"), 3500)
    };
    complete(ctx, p, mapping, Ok(summary))
}
fn clear_loop<H: Host>(ctx: &mut Context<'_, H>, fl: &FastLoop<Ask>) -> Result<(), HostError> {
    let mut state = fl.load(ctx)?;
    state.pending = None;
    state.plan = None;
    ctx.write_file(LOOP_PATH, &state.to_bytes()?)
}
/// Runtime transaction must atomically commit state and staged effects. Config is
/// trusted provisioning, not an authorization token. Missing config stages nothing.
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    many::wake(ctx, events)?;
    mission::wake(ctx, events)?;
    let Some(raw) = ctx.read_file(CONFIG_PATH)? else {
        // Removal fences old work, including restoration of the same config.
        if let Some(raw) = ctx.read_file(STATE_PATH)? {
            if raw.len() > 32768 {
                return Err(HostError::ResourceExhausted);
            }
            let mut state: State =
                serde_json::from_slice(&raw).map_err(|_| HostError::InvalidArgument)?;
            if let Some(old) = &state.config {
                clear_loop(ctx, &engine(old))?;
            }
            state.pending = None;
            ctx.write_file(
                STATE_PATH,
                &serde_json::to_vec(&state).map_err(|_| HostError::InvalidArgument)?,
            )?;
        }
        return Ok(());
    };
    if raw.len() > 2048 {
        return Err(HostError::InvalidArgument);
    }
    let c: Config = serde_json::from_slice(&raw).map_err(|_| HostError::InvalidArgument)?;
    if !c.valid() {
        return Err(HostError::InvalidArgument);
    }
    let mut state: State = match ctx.read_file(STATE_PATH)? {
        Some(raw) if raw.len() <= 32768 => {
            serde_json::from_slice(&raw).map_err(|_| HostError::InvalidArgument)?
        }
        Some(_) => return Err(HostError::ResourceExhausted),
        None => State::default(),
    };
    if state.ledger.len() > 128 || state.ledger.iter().any(|id| !hex(id, 32)) {
        return Err(HostError::InvalidArgument);
    }
    // Do not let changed provisioning rebind pending work or erase replay fences.
    if state.config.as_ref().is_some_and(|old| old != &c) {
        return Err(HostError::PermissionDenied);
    }
    state.config = Some(c.clone());
    let fl = engine(&c);
    let rollback = state
        .last_time
        .is_some_and(|previous| ctx.logical_time < previous);
    state.last_time = Some(state.last_time.unwrap_or(0).max(ctx.logical_time));
    // Presence selects request-bound mode, even when malformed or empty. Never
    // fall back to a legacy global calibration for a missing/rejected row.
    let raw_projection = ctx.read_file(PROJECTION_PATH)?;
    let switched = !state.projection_mode && raw_projection.is_some();
    state.projection_mode |= raw_projection.is_some();
    let projections = state.projection_mode.then(|| {
        raw_projection
            .as_deref()
            .and_then(RequestClocks::decode)
            .unwrap_or_default()
    });
    let mut mapping = if projections.is_some() {
        None
    } else {
        match ctx.read_file(CLOCK_PATH)? {
            Some(raw) if raw.len() <= 4096 => serde_json::from_slice::<ClockMapping>(&raw)
                .ok()
                .filter(ClockMapping::valid),
            Some(_) | None => None,
        }
    };
    if let Some(p) = &state.pending
        && let Some(bound) = &p.projection
    {
        mapping = projections
            .as_ref()
            .and_then(|t| t.requests.get(&p.request))
            .filter(|current| *current == bound)
            .map(|p| p.mapping.clone());
    }
    let quarantine = rollback
        || state.pending.as_ref().is_some_and(|p| {
            (p.projection.is_none() && projections.is_some())
                || p.execution
                    .as_ref()
                    .is_none_or(|e| mapping.as_ref() != Some(&e.mapping))
        });
    if quarantine {
        mapping = None;
    }
    let mut dirty = quarantine || switched;
    if quarantine
        || state.pending.as_ref().is_some_and(|p| {
            p.execution.as_ref().is_none_or(|execution| {
                !execution.current(mapping.as_ref(), p.deadline, ctx.logical_time)
            })
        })
    {
        state.pending = None;
        clear_loop(ctx, &fl)?;
        dirty = true;
    }
    // Only runtime inbox wakes reach the genuine SDK reply consumer. Untrusted
    // callers cannot inject the private observation kind as a routed event.
    let inbox: Vec<_> = events
        .iter()
        .filter(|e| e.kind == "runtime.inbox")
        .cloned()
        .collect();
    dirty |= !inbox.is_empty();
    fl.wake(ctx, &inbox)?;
    let terminal = fl.controller.result.borrow_mut().take();
    if let Some(result) = terminal {
        if let Some(p) = state.pending.take() {
            complete(ctx, &p, mapping.as_ref(), result)?;
        }
        clear_loop(ctx, &fl)?;
    }
    for event in events {
        let Some((mut p, kind, body)) = assignment(event, &c) else {
            continue;
        };
        if state.ledger.contains(&p.request) {
            continue;
        }
        if state.ledger.len() == 128 {
            // A capacity refusal must not roll back a quarantine or an earlier
            // admitted/refused ID. Full ledgers permanently refuse all new IDs.
            if dirty {
                continue;
            }
            return Err(HostError::ResourceExhausted);
        }
        state.ledger.push(p.request.clone());
        dirty = true;
        // Never reinterpret an original delivery when a mapping is installed
        // or restored later. Mapping refusals consume the same replay fence.
        let selected = if quarantine {
            None
        } else if let Some(table) = &projections {
            let body = json!({"request":p.request,"owner":p.owner,"executor":p.executor,
                "turn":p.turn,"call":p.call,"epoch":p.epoch,"deadline":p.deadline,
                "kind":kind,"text":body});
            p.projection = table
                .requests
                .get(&p.request)
                .filter(|entry| entry.body == body && entry.correlation == p.correlation)
                .cloned();
            p.projection.as_ref().map(|entry| entry.mapping.clone())
        } else {
            mapping.clone()
        };
        p.execution = selected
            .as_ref()
            .filter(|m| m.owner == c.owner && m.executor == c.executor && m.work_epoch == p.epoch)
            .and_then(|m| m.deadline(p.deadline, ctx.logical_time));
        if p.execution.is_none() {
            continue;
        }
        if kind != "ask" {
            handle_memory_work(ctx, &c, &p, selected.as_ref(), &kind, &body)?;
            continue;
        }
        if state.pending.is_some() {
            complete(ctx, &p, selected.as_ref(), Err("resource_exhausted"))?;
            continue;
        }
        let mut observation = event.clone();
        observation.kind = fl.controller.observation_kind().into();
        observation.payload = BTreeMap::from([("text".into(), Cbor::Text(body))]);
        fl.wake(ctx, &[observation])?;
        if fl.controller.attempt.borrow_mut().take() != Some(true) {
            complete(ctx, &p, selected.as_ref(), Err("unavailable"))?;
        } else {
            ctx.timer(&p.request, p.execution.as_ref().unwrap().local_deadline)?;
            state.pending = Some(p);
        }
    }
    save_state(ctx, &state)
}
fn save_state<H: Host>(ctx: &mut Context<'_, H>, state: &State) -> Result<(), HostError> {
    let raw = serde_json::to_vec(state).map_err(|_| HostError::InvalidArgument)?;
    if raw.len() > 32768 {
        return Err(HostError::ResourceExhausted);
    }
    ctx.write_file(STATE_PATH, &raw)
}
#[cfg(any(
    all(feature = "guest-ask", feature = "guest-mission"),
    all(feature = "guest-ask", feature = "guest-many-bodies"),
    all(feature = "guest-ask", feature = "guest-body-worker"),
    all(feature = "guest-mission", feature = "guest-many-bodies"),
    all(feature = "guest-mission", feature = "guest-body-worker"),
    all(feature = "guest-many-bodies", feature = "guest-body-worker"),
))]
compile_error!("enable exactly one guest-* feature: one .wasm exports one handle entrypoint");

/// ADR-0051 ask consumer (`coglet_fast_loop_work.wasm`, manifest.json).
#[cfg(feature = "guest-ask")]
#[coglet]
fn guest_handle<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    wake(ctx, events)
}
/// Slow-loop mission guest (`mission-manifest.json`).
#[cfg(feature = "guest-mission")]
#[coglet]
fn guest_handle<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    mission::wake(ctx, events)
}
/// Many-bodies dispatcher (`many-bodies-manifest.json`). A provisioned worker
/// config is a role conflict: a dispatcher binary never executes the worker role.
#[cfg(feature = "guest-many-bodies")]
#[coglet]
fn guest_handle<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    many::dispatcher_wake(ctx, events)
}
/// Body worker (`body-worker-manifest.json`). A provisioned dispatcher config is
/// a role conflict: a worker binary never executes the dispatcher role.
#[cfg(feature = "guest-body-worker")]
#[coglet]
fn guest_handle<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    many::worker_wake(ctx, events)
}
