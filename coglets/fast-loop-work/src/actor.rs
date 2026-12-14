//! Private receipt-driven Body Actor protocol. Host authenticates sources and
//! atomically commits checkpoint + effects. No LLM capability exists here.
//! body.cancel acknowledgment MUST mean physical drain, not cancel acceptance.
use super::many::{emit, parse, payload, save};
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const CONFIG: &str = "/code/body-actor.json";
pub const STATE: &str = "/data/body-actor.json";
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub coglet: String,
    pub body_id: String,
    pub fast: String,
    pub slow: String,
    /// Installed finite target programs; Factory scripts execute in ActorRunner.
    pub programs: BTreeMap<String, Vec<Value>>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub body_id: String,
    pub generation: u64,
    pub program: String,
    pub params: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Run {
    pub assignment: Assignment,
    pub step: usize,
    pub action: Option<String>,
    pub cancel: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct State {
    pub config: Config,
    pub high_water: u64,
    pub active: Option<Run>,
    pub queued: Option<Assignment>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Control {
    body_id: String,
    generation: u64,
    #[serde(default)]
    params: Value,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub body_id: String,
    pub generation: u64,
    pub action: String,
    /// completed | drained | surprise | refused | needs_help
    pub status: String,
}
fn cancel<H: Host>(ctx: &mut Context<'_, H>, s: &mut State) -> Result<(), HostError> {
    if let Some(r) = s.active.as_mut().filter(|r| r.cancel.is_none()) {
        r.cancel = Some(emit(
            ctx,
            &s.config.coglet,
            "body.cancel",
            &json!({
                "body_id":s.config.body_id,"generation":r.assignment.generation,"action":r.action
            }),
        )?);
    }
    Ok(())
}
fn advance<H: Host>(ctx: &mut Context<'_, H>, s: &mut State) -> Result<(), HostError> {
    if s.active.is_none() {
        s.active = s.queued.take().map(|assignment| Run {
            assignment,
            step: 0,
            action: None,
            cancel: None,
        });
    }
    let Some(r) = &mut s.active else {
        return Ok(());
    };
    if r.action.is_some() || r.cancel.is_some() {
        return Ok(());
    }
    let steps = &s.config.programs[&r.assignment.program];
    if r.step == steps.len() {
        emit(
            ctx,
            &s.config.coglet,
            "actor.escalate",
            &json!({"body_id":s.config.body_id,
            "generation":r.assignment.generation,"reason":"completed","steps":r.step}),
        )?;
        s.active = None;
    } else {
        r.action = Some(emit(
            ctx,
            &s.config.coglet,
            "body.work",
            &json!({
                "body_id":s.config.body_id,"generation":r.assignment.generation,
                "step":r.step,"command":steps[r.step],"params":r.assignment.params
            }),
        )?);
    }
    Ok(())
}
/// Returns true when this instance owns an Actor role (exclusive with old worker).
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<bool, HostError> {
    let Some(raw) = ctx.read_file(CONFIG)? else {
        return Ok(false);
    };
    if events.len() > 64 {
        return Err(HostError::ResourceExhausted);
    }
    let c: Config = parse(&raw)?;
    if !super::many::principal(&c.coglet, "coglet:")
        || !super::many::principal(&c.body_id, "surface:")
        || !super::many::principal(&c.fast, "coglet:")
        || !super::many::principal(&c.slow, "coglet:")
        || c.programs.is_empty()
        || c.programs.len() > 32
        || c.programs.iter().any(|(name, steps)| {
            name.is_empty() || name.len() > 128 || steps.is_empty() || steps.len() > 1024
        })
    {
        return Err(HostError::InvalidArgument);
    }
    let mut s: State = match ctx.read_file(STATE)? {
        Some(raw) => parse(&raw)?,
        None => State {
            config: c.clone(),
            high_water: 0,
            active: None,
            queued: None,
        },
    };
    if s.config != c {
        return Err(HostError::PermissionDenied);
    }
    // Brain controls win over all receipts in the same wake, independent of
    // delivery order. Thus no old continuation is emitted after a preemption.
    for e in events
        .iter()
        .filter(|e| e.source == c.fast || e.source == c.slow)
    {
        match e.kind.as_str() {
            "actor.assign_program" | "actor.replace_program" => {
                let a: Assignment = payload(e)?;
                if a.body_id != c.body_id
                    || a.generation <= s.high_water
                    || !c.programs.contains_key(&a.program)
                {
                    continue;
                }
                s.high_water = a.generation;
                s.queued = Some(a);
                cancel(ctx, &mut s)?;
            }
            "actor.interrupt" | "actor.stop" | "actor.steer" => {
                let p: Control = payload(e)?;
                if p.body_id != c.body_id {
                    continue;
                }
                if e.kind == "actor.steer" {
                    if let Some(a) = s.queued.as_mut().filter(|a| a.generation == p.generation) {
                        a.params = p.params;
                    } else if let Some(r) = s
                        .active
                        .as_mut()
                        .filter(|r| r.assignment.generation == p.generation && r.cancel.is_none())
                    {
                        r.assignment.params = p.params;
                    }
                    continue;
                }
                if let Some(r) = &mut s.active {
                    if p.generation != r.assignment.generation
                        && !s
                            .queued
                            .as_ref()
                            .is_some_and(|a| a.generation == p.generation)
                    {
                        continue;
                    }
                } else if p.generation != s.high_water {
                    continue;
                }
                s.queued = None;
                cancel(ctx, &mut s)?;
            }
            _ => (),
        }
    }
    for e in events
        .iter()
        .filter(|e| e.source == c.body_id && e.kind == "body.receipt")
    {
        let receipt: Receipt = payload(e)?;
        let Some(r) = &mut s.active else {
            continue;
        };
        if receipt.body_id != c.body_id || receipt.generation != r.assignment.generation {
            continue;
        }
        if let Some(cancel) = &r.cancel {
            if receipt.status == "drained" && receipt.action == *cancel {
                s.active = None;
            }
            continue;
        }
        if r.action.as_ref() != Some(&receipt.action) {
            continue;
        }
        match receipt.status.as_str() {
            "completed" => {
                r.step += 1;
                r.action = None;
                if r.step % 5 == 0 {
                    emit(
                        ctx,
                        &c.coglet,
                        "actor.progress",
                        &json!({"body_id":c.body_id,
                        "generation":r.assignment.generation,"steps":r.step}),
                    )?;
                }
            }
            "surprise" | "refused" | "needs_help" => {
                emit(
                    ctx,
                    &c.coglet,
                    "actor.escalate",
                    &json!({"body_id":c.body_id,
                    "generation":r.assignment.generation,"reason":receipt.status,"steps":r.step}),
                )?;
                s.active = None;
            }
            _ => (),
        }
    }
    advance(ctx, &mut s)?;
    save(ctx, STATE, &s)?;
    Ok(true)
}
