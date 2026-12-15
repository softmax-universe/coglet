//! Opt-in one-brain/many-body private application path. Host grants remain the
//! authority. State, emitted actions and delivery must commit atomically; adapters
//! must implement terminal work receipts and cancel drain before acknowledging.
use coglet_guest_rust::{Action, Context, Event, Host, HostError};
use coglet_types::{Value as Cbor, parcels::*};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;

pub const CONFIG: &str = "/code/many-bodies.json";
pub const STATE: &str = "/data/many-bodies.json";
pub const WORKER_CONFIG: &str = "/code/body-worker.json";
pub const WORKER_STATE: &str = "/data/body-worker.json";
const MAX_BYTES: usize = 512 * 1024;
type Result<T> = std::result::Result<T, HostError>;
fn invalid() -> HostError {
    HostError::InvalidArgument
}
pub(super) fn principal(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix).is_some_and(|v| {
        v.len() == 64
            && v.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
pub(super) fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    if bytes.len() > MAX_BYTES {
        return Err(HostError::ResourceExhausted);
    }
    serde_json::from_slice(bytes).map_err(|_| invalid())
}
pub(super) fn payload<T: DeserializeOwned>(e: &Event) -> Result<T> {
    Cbor::Map(
        e.payload
            .iter()
            .map(|(k, v)| (Cbor::Text(k.clone()), v.clone()))
            .collect(),
    )
    .deserialized()
    .map_err(|_| invalid())
}
pub(super) fn save<H: Host, T: Serialize>(
    ctx: &mut Context<'_, H>,
    path: &str,
    s: &T,
) -> Result<()> {
    let bytes = serde_json::to_vec(s).map_err(|_| invalid())?;
    if bytes.len() > MAX_BYTES {
        return Err(HostError::ResourceExhausted);
    }
    ctx.write_file(path, &bytes)
}
pub(super) fn emit<H: Host, T: Serialize>(
    ctx: &mut Context<'_, H>,
    coglet: &str,
    cap: &str,
    p: &T,
) -> Result<String> {
    let Cbor::Map(fields) = Cbor::serialized(p).map_err(|_| invalid())? else {
        return Err(invalid());
    };
    let args = fields
        .into_iter()
        .map(|(k, v)| Ok((k.as_text().ok_or_else(invalid)?.to_owned(), v)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let id = ctx.next_id()?;
    ctx.emit(&Action {
        id: id.clone(),
        coglet: coglet.into(),
        capability: cap.into(),
        args,
        deadline: ctx
            .logical_time
            .checked_add(30_000_000)
            .ok_or_else(invalid)?,
        correlation_id: id.clone(),
    })?;
    Ok(id)
}
/// Exactly one set of shared services; limbs carry only a reference to memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Brain {
    pub fast: String,
    pub slow: String,
    pub face: String,
    pub factory: String,
    pub memory: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Worker {
    pub coglet: String,
    pub body: String,
    pub skills: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub brain: Brain,
    pub workers: Vec<Worker>,
}
impl Config {
    fn valid(&self) -> bool {
        [
            &self.brain.fast,
            &self.brain.slow,
            &self.brain.face,
            &self.brain.factory,
            &self.brain.memory,
        ]
        .iter()
        .all(|s| principal(s, "coglet:"))
            && self.brain.fast != self.brain.slow
            && (1..=MAX_WORKERS).contains(&self.workers.len())
            && self.workers.iter().enumerate().all(|(i, w)| {
                principal(&w.coglet, "coglet:")
                    && principal(&w.body, "surface:")
                    && valid_skills(&w.skills)
                    && ![
                        &self.brain.fast,
                        &self.brain.slow,
                        &self.brain.face,
                        &self.brain.factory,
                        &self.brain.memory,
                    ]
                    .contains(&&w.coglet)
                    && self.workers[..i]
                        .iter()
                        .all(|p| p.coglet != w.coglet && p.body != w.body)
            })
    }
}
fn valid_skills(skills: &[String]) -> bool {
    (1..=32).contains(&skills.len())
        && skills
            .iter()
            .enumerate()
            .all(|(i, s)| bounded(s) && !skills[..i].contains(s))
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub config: Config,
    pub parcels: Parcels,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submit {
    parcels: Vec<Parcel>,
}
// Bounded augmenting matching avoids stranding a specialized idle limb behind
// a flexible parcel. Installed order and parcel order are the only tie-breakers.
fn place(i: usize, s: &State, slots: &mut [Option<usize>], seen: &mut [bool]) -> bool {
    for occupied in [false, true] {
        for (j, w) in s.config.workers.iter().enumerate() {
            if seen[j]
                || slots[j].is_some() != occupied
                || !s.parcels.idle(&w.coglet)
                || !w.skills.contains(&s.parcels.entries[i].parcel.skill)
            {
                continue;
            }
            seen[j] = true;
            if slots[j].is_none_or(|old| place(old, s, slots, seen)) {
                slots[j] = Some(i);
                return true;
            }
        }
    }
    false
}
fn dispatch<H: Host>(ctx: &mut Context<'_, H>, s: &mut State) -> Result<()> {
    let mut slots = vec![None; s.config.workers.len()];
    for (i, e) in s.parcels.entries.iter().enumerate() {
        if e.phase == Phase::Pending {
            place(i, s, &mut slots, &mut vec![false; s.config.workers.len()]);
        }
    }
    for i in 0..s.parcels.entries.len() {
        if let Some(j) = slots.iter().position(|slot| *slot == Some(i)) {
            let w = &s.config.workers[j];
            let a = s
                .parcels
                .assign(i, &w.coglet, &w.body, &s.config.brain.memory)
                .ok_or_else(invalid)?;
            emit(ctx, &s.config.brain.fast, "worker.assign", &a)?;
        }
    }
    Ok(())
}
fn dispatcher<H: Host>(ctx: &mut Context<'_, H>, events: &[Event], raw: &[u8]) -> Result<()> {
    let c: Config = parse(raw)?;
    if !c.valid() {
        return Err(invalid());
    }
    let mut s: State = match ctx.read_file(STATE)? {
        Some(raw) => parse(&raw)?,
        None => State {
            config: c.clone(),
            parcels: Parcels::default(),
        },
    };
    if s.config != c {
        return Err(HostError::PermissionDenied);
    }
    if s.parcels.entries.len() > MAX_PARCELS {
        return Err(invalid());
    }
    for e in events {
        match e.kind.as_str() {
            "actor.assign_program"
            | "actor.replace_program"
            | "actor.interrupt"
            | "actor.stop"
            | "actor.steer"
                if e.source == c.brain.fast || e.source == c.brain.slow =>
            {
                let p: serde_json::Value = payload(e)?;
                if c.workers.iter().any(|w| p["body_id"] == w.body) {
                    // Host routes the body_id to its installed Actor Coglet;
                    // the Fast Brain remains the authenticated action issuer.
                    emit(ctx, &c.brain.fast, &e.kind, &p)?;
                }
            }
            "many.submit" if e.source == c.brain.slow => {
                let p: Submit = payload(e)?;
                if p.parcels
                    .iter()
                    .any(|p| !c.workers.iter().any(|w| w.skills.contains(&p.skill)))
                    || !s.parcels.submit(p.parcels)
                {
                    return Err(HostError::Conflict);
                }
            }
            "many.cancel" if e.source == c.brain.slow => {
                let a: Assignment = payload(e)?;
                if s.parcels.cancel(&a) {
                    emit(ctx, &c.brain.fast, "worker.cancel", &a)?;
                }
            }
            "worker.receipt" if c.workers.iter().any(|w| w.coglet == e.source) => {
                let r: Receipt = payload(e)?;
                if r.assignment.worker == e.source && s.parcels.receipt(&r.assignment, r.outcome) {
                    #[derive(Serialize)]
                    struct Report<'a> {
                        memory: &'a str,
                        completed: usize,
                        receipt: &'a Receipt,
                    }
                    emit(
                        ctx,
                        &c.brain.fast,
                        "many.report",
                        &Report {
                            memory: &c.brain.memory,
                            completed: s.parcels.completed(),
                            receipt: &r,
                        },
                    )?;
                }
            }
            _ => (),
        }
    }
    dispatch(ctx, &mut s)?;
    save(ctx, STATE, &s)
}
/// One installed body and one dispatcher per worker instance. All skill names
/// execute the adapter's `body.work`; the adapter validates the bounded parcel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerConfig {
    pub coglet: String,
    pub dispatcher: String,
    pub memory: String,
    pub body: String,
    pub skills: Vec<String>,
}
impl WorkerConfig {
    fn valid(&self) -> bool {
        [&self.coglet, &self.dispatcher, &self.memory]
            .iter()
            .all(|s| principal(s, "coglet:"))
            && self.coglet != self.dispatcher
            && principal(&self.body, "surface:")
            && valid_skills(&self.skills)
    }
    fn accepts(&self, a: &Assignment) -> bool {
        a.worker == self.coglet
            && a.body == self.body
            && a.memory == self.memory
            && a.lease > 0
            && a.parcel.valid()
            && self.skills.contains(&a.parcel.skill)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flight {
    pub assignment: Assignment,
    pub action: String,
    pub cancel: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerState {
    pub config: WorkerConfig,
    pub high_water: u64,
    pub flight: Option<Flight>,
    // Retain the last terminal flight until reassignment: a cancellation can
    // cross its completion receipt in transit and still needs its own drain.
    #[serde(default)]
    pub retired: Option<Flight>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyReceipt {
    pub receipt: Receipt,
    pub action: String,
}
#[derive(Serialize)]
struct BodyCommand<'a> {
    body: &'a str,
    assignment: &'a Assignment,
}
fn worker<H: Host>(ctx: &mut Context<'_, H>, events: &[Event], raw: &[u8]) -> Result<()> {
    let c: WorkerConfig = parse(raw)?;
    if !c.valid() {
        return Err(invalid());
    }
    let mut s: WorkerState = match ctx.read_file(WORKER_STATE)? {
        Some(raw) => parse(&raw)?,
        None => WorkerState {
            config: c.clone(),
            high_water: 0,
            flight: None,
            retired: None,
        },
    };
    if s.config != c {
        return Err(HostError::PermissionDenied);
    }
    for e in events {
        match e.kind.as_str() {
            "worker.assign" if e.source == c.dispatcher => {
                let a: Assignment = payload(e)?;
                if !c.accepts(&a) || a.lease <= s.high_water || s.flight.is_some() {
                    continue;
                }
                let action = emit(
                    ctx,
                    &c.coglet,
                    "body.work",
                    &BodyCommand {
                        body: &c.body,
                        assignment: &a,
                    },
                )?;
                s.high_water = a.lease;
                s.retired = None;
                s.flight = Some(Flight {
                    assignment: a,
                    action,
                    cancel: None,
                });
            }
            "worker.cancel" if e.source == c.dispatcher => {
                let a: Assignment = payload(e)?;
                if s.flight.is_none() && s.retired.as_ref().is_some_and(|f| f.assignment == a) {
                    s.flight = s.retired.take();
                }
                if let Some(f) = &mut s.flight
                    && f.assignment == a
                    && f.cancel.is_none()
                {
                    f.cancel = Some(emit(
                        ctx,
                        &c.coglet,
                        "body.cancel",
                        &BodyCommand {
                            body: &c.body,
                            assignment: &a,
                        },
                    )?);
                }
            }
            "body.receipt" if e.source == c.body => {
                let r: BodyReceipt = payload(e)?;
                let Some(f) = &s.flight else {
                    continue;
                };
                let expected = match r.receipt.outcome {
                    Outcome::Drained => f.cancel.as_ref(),
                    Outcome::Completed | Outcome::Failed if f.cancel.is_none() => Some(&f.action),
                    _ => None,
                };
                if r.receipt.assignment != f.assignment || expected != Some(&r.action) {
                    continue;
                }
                emit(ctx, &c.coglet, "worker.receipt", &r.receipt)?;
                s.retired = s
                    .flight
                    .take()
                    .filter(|_| r.receipt.outcome != Outcome::Drained);
            }
            _ => (),
        }
    }
    save(ctx, WORKER_STATE, &s)
}
/// Standalone dispatcher entrypoint; never falls through to another role.
pub fn dispatcher_wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<()> {
    if ctx.read_file(WORKER_CONFIG)?.is_some() {
        return Err(HostError::Conflict);
    }
    let Some(raw) = ctx.read_file(CONFIG)? else {
        return Ok(());
    };
    if events.len() > 64 {
        return Err(HostError::ResourceExhausted);
    }
    dispatcher(ctx, events, &raw)
}
/// Standalone worker entrypoint; never falls through to another role.
pub fn worker_wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<()> {
    if ctx.read_file(CONFIG)?.is_some() {
        return Err(HostError::Conflict);
    }
    let Some(raw) = ctx.read_file(WORKER_CONFIG)? else {
        return Ok(());
    };
    if events.len() > 64 {
        return Err(HostError::ResourceExhausted);
    }
    worker(ctx, events, &raw)
}
/// Install exactly one role. With neither config this path has no effects.
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<()> {
    if super::actor::wake(ctx, events)? {
        if ctx.read_file(CONFIG)?.is_some() || ctx.read_file(WORKER_CONFIG)?.is_some() {
            return Err(HostError::Conflict);
        }
        return Ok(());
    }
    let brain = ctx.read_file(CONFIG)?;
    let limb = ctx.read_file(WORKER_CONFIG)?;
    if brain.is_none() && limb.is_none() {
        return Ok(());
    }
    if events.len() > 64 {
        return Err(HostError::ResourceExhausted);
    }
    match (brain, limb) {
        (Some(raw), None) => dispatcher(ctx, events, &raw),
        (None, Some(raw)) => worker(ctx, events, &raw),
        _ => Err(HostError::Conflict),
    }
}
