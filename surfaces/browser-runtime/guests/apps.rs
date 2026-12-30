//! Questions for the person's other apps (ADR-0072, "Apps with a runtime"). A face
//! sends `{"app_ask": {"path": RUNTIME, "text": TEXT, "voice": BOOL}, "number": N}`. The
//! question goes on to the Babybear in that runtime, and only its answer to that question
//! comes back. Without `text` it asks whether the app answers at all.
use crate::act;
use crate::talk::cut;
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const FILE: &str = "/data/apps.json";
/// Questions that may wait at once. The oldest is given up.
const MAX_OPEN: usize = 8;
const UNREACHABLE: &str = "I could not reach that app.";

#[derive(Default, Deserialize, Serialize)]
struct Apps {
    asked: u64,
    open: Vec<Open>,
}

#[derive(Deserialize, Serialize)]
pub struct Open {
    id: u64,
    /// Of the `router.send` to the app, which may be refused.
    action: String,
    /// The only one whose answer counts.
    to: String,
    pub from: String,
    pub number: Value,
    /// Whether it asked something, and not only whether the app answers.
    pub asked: bool,
}

fn read<H: Host>(ctx: &mut Context<'_, H>) -> Result<Apps, HostError> {
    let bytes = ctx.read_file(FILE)?.unwrap_or_default();
    Ok(serde_json::from_slice(&bytes).unwrap_or_default())
}

fn keep<H: Host>(ctx: &mut Context<'_, H>, apps: &Apps) -> Result<(), HostError> {
    let bytes = serde_json::to_vec(apps).map_err(|_| HostError::InvalidArgument)?;
    ctx.write_file(FILE, &bytes)
}

/// A runtime of a person. Whether this coglet may send there, Cogora decides.
fn runtime(path: &str) -> bool {
    let parts: Vec<_> = path.split('/').collect();
    matches!(parts[..], ["", "user", who, "runtimes", name]
        if ![who, name].iter().any(|p| matches!(*p, "" | "." | "..")))
}

/// Sends the question on. False if it names no runtime.
pub fn ask<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    from: &str,
    asked: &Value,
    number: Value,
    cause: &Event,
) -> Result<bool, HostError> {
    let Some(path) = asked["path"].as_str().filter(|path| runtime(path)) else {
        return Ok(false);
    };
    let said = asked["text"]
        .as_str()
        .map(|text| cut(text.trim()).to_owned());
    let mut apps = read(ctx)?;
    apps.asked += 1;
    let id = apps.asked;
    let to = format!("{path}/babybear");
    let mut question = json!({"id": id});
    if let Some(text) = &said {
        question["text"] = json!(text);
        question["voice"] = json!(asked["voice"] == true);
    }
    let args = json!({"target_path": to, "kind": "app.ask", "correlation_id": "",
        "payload_json": json!({"app_ask": question}).to_string()});
    let action = act(ctx, manifest, "router.send", args, cause)?;
    apps.open.push(Open {
        id,
        action,
        to,
        from: from.to_owned(),
        number,
        asked: said.is_some(),
    });
    let old = apps.open.len().saturating_sub(MAX_OPEN);
    apps.open.drain(..old);
    keep(ctx, &apps)?;
    Ok(true)
}

/// The question that this answer is to, and what to tell its face. Nothing for a late
/// answer, or one from anywhere else.
pub fn answered<H: Host>(
    ctx: &mut Context<'_, H>,
    from: &str,
    answer: &Value,
) -> Result<Option<(Open, Value)>, HostError> {
    let mut apps = read(ctx)?;
    let id = answer["id"].as_u64();
    let Some(at) = apps
        .open
        .iter()
        .position(|o| Some(o.id) == id && o.to == from)
    else {
        return Ok(None);
    };
    let open = apps.open.remove(at);
    keep(ctx, &apps)?;
    let body = match (open.asked, answer["say"].as_str()) {
        (false, _) => json!({"app": "ready"}),
        (true, Some(say)) if !say.trim().is_empty() => json!({"say": cut(say.trim())}),
        _ => json!({"trouble": "That app gave no answer."}),
    };
    Ok(Some((open, body)))
}

/// The sends whose outcome matters.
pub fn waiting<H: Host>(ctx: &mut Context<'_, H>) -> Result<Vec<String>, HostError> {
    Ok(read(ctx)?.open.into_iter().map(|o| o.action).collect())
}

/// The question whose send was refused or never arrived, and what to tell its face.
pub fn refused<H: Host>(
    ctx: &mut Context<'_, H>,
    outcome: &Value,
) -> Result<Option<(Open, Value)>, HostError> {
    if outcome["status"] != "failed" {
        return Ok(None);
    }
    let mut apps = read(ctx)?;
    let Some(at) = apps.open.iter().position(|o| outcome["id"] == *o.action) else {
        return Ok(None);
    };
    let open = apps.open.remove(at);
    keep(ctx, &apps)?;
    Ok(Some((open, json!({"trouble": UNREACHABLE}))))
}
