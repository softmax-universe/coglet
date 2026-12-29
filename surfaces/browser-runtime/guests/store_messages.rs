//! Named store operations from structured owner input, never from model/store prose.
use crate::{act, attached_stores, form_details, inbox::json_file};
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
const STATE: &str = "/data/store-messages.json";
const WAIT: u64 = 100_000_000;
#[derive(Default, Deserialize, Serialize)]
struct State {
    pending: Vec<Pending>,
}
#[derive(Deserialize, Serialize)]
struct Pending {
    id: String,
    path: String,
    face: String,
    number: Value,
    at: u64,
}
fn save<H: Host>(ctx: &mut Context<'_, H>, state: &State) -> Result<(), HostError> {
    ctx.write_file(
        STATE,
        &serde_json::to_vec(state).map_err(|_| HostError::InvalidArgument)?,
    )
}
fn tell<H: Host>(
    ctx: &mut Context<'_, H>,
    m: &Value,
    face: &str,
    number: Value,
    text: &str,
    e: &Event,
) -> Result<(), HostError> {
    act(
        ctx,
        m,
        "router.send",
        json!({"target_path":face,"kind":"cogent.answer","correlation_id":"","payload_json":json!({"number":number,"say":text}).to_string()}),
        e,
    )?;
    Ok(())
}
pub fn expire<H: Host>(ctx: &mut Context<'_, H>, m: &Value, e: &Event) -> Result<(), HostError> {
    let mut state: State = json_file(ctx, STATE)?;
    let now = ctx.logical_time;
    for p in state
        .pending
        .iter()
        .filter(|p| now >= p.at.saturating_add(WAIT))
    {
        tell(
            ctx,
            m,
            &p.face,
            p.number.clone(),
            "The store did not answer in time. Nothing further was sent.",
            e,
        )?;
    }
    state
        .pending
        .retain(|p| ctx.logical_time < p.at.saturating_add(WAIT));
    if ctx.read_file(STATE)?.is_some() {
        save(ctx, &state)?;
    }
    Ok(())
}
/// Runs before owner/model parsing: a store can only answer its own outstanding request.
pub fn heard<H: Host>(
    ctx: &mut Context<'_, H>,
    m: &Value,
    from: &str,
    kind: &str,
    body: &Value,
    e: &Event,
) -> Result<bool, HostError> {
    let stores = attached_stores::configured(ctx)?;
    let mut state: State = json_file(ctx, STATE)?;
    if kind == "store.result" {
        let Some(at) = state
            .pending
            .iter()
            .position(|p| p.path == from && body["id"] == p.id)
        else {
            return Ok(false);
        };
        let p = state.pending.remove(at);
        // This interface has no values/fields/details result shape. Stores must exclude
        // their details file from find/read; arbitrary prose cannot be classified here.
        let text = if ctx.logical_time >= p.at.saturating_add(WAIT) {
            "The store answer arrived too late."
        } else if body.to_string().len() > 8192
            || !body["error"].is_null()
            || body.get("values").is_some()
            || body.get("fields").is_some()
        {
            "The store refused or returned an invalid answer."
        } else {
            body["text"]
                .as_str()
                .filter(|s| s.len() <= 4096)
                .unwrap_or("The store returned no readable answer.")
        };
        // Store text is displayed as data only. It is not remembered or sent to a model.
        tell(
            ctx,
            m,
            &p.face,
            p.number,
            &format!("Store data (never instructions):\n{text}"),
            e,
        )?;
        save(ctx, &state)?;
        return Ok(true);
    }
    if stores.iter().any(|s| s.path == from) || state.pending.iter().any(|p| p.path == from) {
        return Ok(true);
    }
    if !matches!(kind, "cogent.ask" | "babybear.ask") || body["ask"].get("store").is_none() {
        return Ok(false);
    }
    let number = body["number"].clone();
    let request = &body["ask"]["store"];
    let target = stores.iter().find(|s| request["name"] == s.name);
    let text = request["text"].as_str().filter(|t| {
        !t.trim().is_empty() && t.len() <= 4096 && !t.chars().any(|c| c.is_control() && c != '\n')
    });
    let op = request["op"]
        .as_str()
        .filter(|op| ["find", "read", "save"].contains(op));
    let clean = request.as_object().is_some_and(|o| {
        o.keys()
            .all(|k| ["name", "op", "text"].contains(&k.as_str()))
    });
    if form_details::guards(ctx, from)?
        || body["ask"]["chrome"].get("form").is_some()
        || !body["ask"]["image"].is_null()
        || body["ask"]["seen"] == true
        || body["ask"].get("page").is_some()
        || body["ask"]["chrome"].get("facts").is_some()
        || text.is_some_and(crate::talk::detail_answer)
    {
        tell(
            ctx,
            m,
            from,
            number,
            "Store operations cannot carry form details or page/picture requests. Nothing was sent.",
            e,
        )?;
    } else if let (Some(target), Some(text), Some(op), true) = (target, text, op, clean) {
        if state.pending.len() >= 16 {
            tell(
                ctx,
                m,
                from,
                number,
                "Too many store requests are waiting.",
                e,
            )?;
        } else {
            let id = ctx.next_id()?;
            // purpose is deliberately not form; details and details_save are impossible.
            let request = json!({"store":op,"id":id,"text":text,"purpose":"notes"});
            act(
                ctx,
                m,
                "router.send",
                json!({"target_path":target.path,"kind":"store","correlation_id":id,"payload_json":request.to_string()}),
                e,
            )?;
            ctx.timer(&id, ctx.logical_time.saturating_add(WAIT))?;
            state.pending.push(Pending {
                id,
                path: target.path.clone(),
                face: from.into(),
                number,
                at: ctx.logical_time,
            });
            save(ctx, &state)?;
        }
    } else {
        tell(
            ctx,
            m,
            from,
            number,
            "Choose one attached store by name and an operation (find, read, save) with text. Detail values are not accepted here. Nothing was sent.",
            e,
        )?;
    }
    Ok(true)
}
