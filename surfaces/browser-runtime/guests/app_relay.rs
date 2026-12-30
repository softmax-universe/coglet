//! Owner-face requests are relayed by the owner's Cogent, never by app presence.
use crate::{act, app_question::Question};
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
const FILE: &str = "/data/app-relay.json";
#[derive(Deserialize, Serialize)]
struct Pending {
    question: Question,
    from: String,
    number: u64,
    until: u64,
}
pub fn receive<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    event: &Event,
    payload: &Value,
) -> Result<bool, HostError> {
    if event.kind != "router.message" {
        return Ok(false);
    }
    let body: Value = serde_json::from_str(payload["payload_json"].as_str().unwrap_or_default())
        .unwrap_or_default();
    let kind = payload["kind"].as_str().unwrap_or_default();
    let from = payload["sender_path"].as_str().unwrap_or_default();
    let mut pending: Vec<Pending> =
        serde_json::from_slice(&ctx.read_file(FILE)?.unwrap_or_default()).unwrap_or_default();
    pending.retain(|p| ctx.logical_time < p.until);
    if matches!(kind, "cogent.ask" | "babybear.ask") && body.get("app_question").is_some() {
        let (Ok(q), Some(number)) = (
            serde_json::from_value::<Question>(body["app_question"].clone()),
            body["number"].as_u64(),
        ) else {
            return Ok(true);
        };
        let owner = |path: &str| {
            path.strip_prefix("/user/")
                .and_then(|p| p.split('/').next())
                .map(str::to_owned)
        };
        if !q.valid()
            || (!from.starts_with("/sys/session/")
                && (owner(from).is_none() || owner(from) != owner(&q.target_path)))
            || from.is_empty()
            || pending.len() >= 16
            || pending.iter().any(|p| p.question.id == q.id)
        {
            return Ok(true);
        }
        let args = json!({"target_path":q.target_path,"kind":"athena.question","correlation_id":"","payload_json":serde_json::to_string(&q).map_err(|_| HostError::InvalidArgument)?});
        act(ctx, manifest, "router.send", args, event)?;
        pending.push(Pending {
            question: q,
            from: from.into(),
            number,
            until: ctx.logical_time.saturating_add(120_000_000),
        });
    } else if kind == "athena.answer" {
        let Some(at) = pending.iter().position(|p| {
            body["id"] == p.question.id
                && body["runtime_id"] == p.question.runtime_id
                && from == p.question.target_path
        }) else {
            return Ok(true);
        };
        let Some(say) = body["say"].as_str().filter(|s| s.len() <= 8000) else {
            return Ok(true);
        };
        let p = pending.remove(at);
        let args = json!({"target_path":p.from,"kind":"cogent.answer","correlation_id":"","payload_json":json!({"number":p.number,"id":p.question.id,"runtime_id":p.question.runtime_id,"say":say}).to_string()});
        act(ctx, manifest, "router.send", args, event)?;
    } else {
        return Ok(false);
    }
    ctx.write_file(
        FILE,
        &serde_json::to_vec(&pending).map_err(|_| HostError::InvalidArgument)?,
    )?;
    Ok(true)
}
