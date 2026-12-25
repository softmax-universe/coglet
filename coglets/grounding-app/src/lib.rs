//! ADR-0059 reference App: resolves one pending slot from the pinned surface's
//! `grounding.answer` and reports the result with `grounding.report`.
use coglet_guest_rust::{Action, Context, Event, Host, HostError, coglet};
use coglet_types::Value;
use grounding::{Answer, Grounding, Slot};
use serde::Deserialize;

// Face's own slot rules, so the App cannot close a slot that Face would keep
// open. Face's crate exports its own guest entry, so it cannot be linked.
#[allow(dead_code)]
#[path = "../../face/src/grounding.rs"]
mod grounding;

fn hex_id(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Must equal `id` in `manifest.json`.
pub const ID: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
/// The pending slot, supplied at installation. `null` once resolved.
pub const STATE: &str = "/data/slot.json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    surface: String,
    request: String,
    slot: Slot,
}

fn resolves(pending: &Pending, event: &Event) -> Option<Answer> {
    if event.kind != "grounding.answer" || event.source != pending.surface {
        return None;
    }
    let payload = serde_json::to_value(&event.payload).ok()?;
    let answer = Answer {
        slot_name: payload["slot_name"].as_str()?.into(),
        value: payload["value"].clone(),
    };
    let grounded = Grounding::Grounded {
        request: payload["request"].as_str()?.into(),
        answer: Some(answer.clone()),
    };
    let asked = Grounding::Missing {
        request: pending.request.clone(),
        slot: pending.slot.clone(),
    };
    (grounded.valid() && grounded.follows(Some(&asked))).then_some(answer)
}

fn report<H: Host>(
    ctx: &mut Context<'_, H>,
    request: &str,
    answer: Option<Answer>,
) -> Result<(), HostError> {
    let grounding = Grounding::Grounded {
        request: request.into(),
        answer,
    };
    let args = serde_json::json!({"mission":"delivery","intent":"deliver","status":"working",
        "progress":{"done":0,"total":1,"unit":"items","phase":"ready"},
        "question":null,"grounding":grounding});
    let args = Value::serialized(&args)
        .and_then(|v| v.deserialized())
        .map_err(|e| HostError::Encoding(e.to_string()))?;
    let action = Action {
        id: ctx.next_id()?,
        coglet: ID.into(),
        capability: "grounding.report".into(),
        args,
        deadline: ctx
            .logical_time
            .checked_add(30_000_000)
            .ok_or(HostError::InvalidArgument)?,
        correlation_id: request.into(),
    };
    ctx.emit(&action)
}

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let raw = ctx.read_file(STATE)?.ok_or(HostError::InvalidArgument)?;
    let pending: Option<Pending> =
        serde_json::from_slice(&raw).map_err(|e| HostError::Encoding(e.to_string()))?;
    let Some(pending) = pending else {
        return Ok(());
    };
    let Some(answer) = events.iter().find_map(|e| resolves(&pending, e)) else {
        return Ok(());
    };
    // With the answer, then without it, so a focus round trip cannot leave Face
    // waiting for a slot the App has already closed.
    report(ctx, &pending.request, Some(answer))?;
    report(ctx, &pending.request, None)?;
    ctx.write_file(STATE, b"null")
}
