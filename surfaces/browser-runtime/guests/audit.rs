//! Deterministic audit control, separate from conversation and model tools.
use crate::{act, helpers};
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const STATE: &str = "/data/audit-summary.json";
use crate::audit_report::{MAX_BYTES, Report};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    owner: String,
    target: String,
    observers: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Report {
    measured_turns: u32,
    covered_sources: u16,
    unavailable_metrics: Vec<Unavailable>,
    patches_verified: u16,
    patches_unverified: u16,
    scheduled_receipts: u16,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Unavailable {
    TurnAge,
    PromptBytes,
    ModelRounds,
    ReplyClass,
    HeardShape,
    CogentSync,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct State {
    seq: u64,
    pending: Option<Pending>,
    #[serde(default)]
    requests: std::collections::BTreeMap<String, u64>,
}
#[derive(Deserialize, Serialize)]
struct Pending {
    action: String,
    from: String,
    number: u64,
}

fn state<H: Host>(ctx: &mut Context<'_, H>) -> Result<State, HostError> {
    match ctx.read_file(STATE)? {
        None => Ok(State::default()),
        // Never reset the monotonic sequence on corrupt state.
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| HostError::InvalidArgument),
    }
}
fn save<H: Host>(ctx: &mut Context<'_, H>, s: &State) -> Result<(), HostError> {
    ctx.write_file(
        STATE,
        &serde_json::to_vec(s).map_err(|_| HostError::InvalidArgument)?,
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    number: u64,
    audit_report: Report,
}

fn path(p: &str) -> bool {
    p.starts_with("/user/")
        && p.len() <= 256
        && p.split('/').skip(1).all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        })
}

/// Returns true for reserved audit controls, including invalid/unauthorized ones.
/// The host must already have authenticated router.message and admitted its kind.
pub fn heard<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    from: &str,
    kind: &str,
    raw: &str,
    event: &Event,
) -> Result<bool, HostError> {
    let body: Value = serde_json::from_str(raw).unwrap_or_default();
    if body.get("audit_report").is_none() {
        return Ok(false);
    }
    if kind != "cogent.ask" || raw.len() > MAX_BYTES {
        return Ok(true);
    }
    let bytes = ctx
        .read_file_range("/code/settings.json", 0, 16 * 1024 + 1)?
        .unwrap_or_default();
    if bytes.len() > 16 * 1024 {
        return Ok(true);
    }
    let settings: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let Ok(c) = serde_json::from_value::<Config>(settings["audit_summary"].clone()) else {
        return Ok(true);
    };
    // This is an additional restriction, not a routing grant. The target must
    // already be a configured helper and the direct child of the bound parent.
    if !path(&c.owner)
        || c.owner.len() > 240
        || c.owner.contains(char::is_whitespace)
        || c.owner.ends_with('/')
        || c.target != format!("{}/cogent-opt", c.owner)
        || c.observers.len() > 8
        || c.observers.iter().any(|p| !path(p))
        || !c.observers.iter().any(|p| p == from)
        || !helpers::configured(ctx)?.contains_key(&c.target)
        || helpers::configured(ctx)?.contains_key(from)
    {
        return Ok(true);
    }
    let Ok(r) = serde_json::from_str::<Request>(raw) else {
        return Ok(true);
    };
    let unavailable = &r.audit_report.unavailable_metrics;
    if unavailable.len() > 6
        || unavailable
            .iter()
            .enumerate()
            .any(|(i, m)| unavailable[..i].contains(m))
    {
        return Ok(true);
    }
    let mut s = state(ctx)?;
    if s.requests.get(from).is_some_and(|n| r.number <= *n) {
        return Ok(true);
    }
    if s.pending.is_some() {
        crate::cogent::reply(
            ctx,
            manifest,
            from,
            r.number,
            json!({"audit_summary":{"status":"busy"}}),
            event,
        )?;
        return Ok(true);
    }
    s.requests.retain(|p, _| c.observers.contains(p));
    s.requests.insert(from.into(), r.number);
    s.seq = s.seq.checked_add(1).ok_or(HostError::InvalidArgument)?;
    let mut summary =
        serde_json::to_value(r.audit_report).map_err(|_| HostError::InvalidArgument)?;
    summary["owner"] = json!(c.owner);
    summary["seq"] = json!(s.seq);
    let action = act(
        ctx,
        manifest,
        "router.send",
        json!({"target_path":c.target,
        "kind":"cogent_opt.audit_summary", "correlation_id":"", "payload_json":summary.to_string()}),
        event,
    )?;
    s.pending = Some(Pending {
        action,
        from: from.into(),
        number: r.number,
    });
    save(ctx, &s)?;
    Ok(true)
}

pub fn waiting<H: Host>(ctx: &mut Context<'_, H>) -> Result<Vec<String>, HostError> {
    Ok(state(ctx)?.pending.into_iter().map(|p| p.action).collect())
}

/// A routing success means accepted delivery, not independently verified metrics.
/// Record the actual bounded outcome, never retry or report a queued send as success.
pub fn settled<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    outcome: &Value,
    event: &Event,
) -> Result<(), HostError> {
    let mut s = state(ctx)?;
    if !s
        .pending
        .as_ref()
        .is_some_and(|p| outcome["id"] == p.action)
    {
        return Ok(());
    }
    let status = match outcome["status"].as_str() {
        Some("ok" | "succeeded") => "sent",
        Some("error" | "failed" | "rejected" | "cancelled" | "expired") => "failed",
        _ => "unknown",
    };
    let p = s.pending.take().unwrap();
    save(ctx, &s)?;
    crate::cogent::reply(
        ctx,
        manifest,
        &p.from,
        p.number,
        json!({"audit_summary":{"seq":s.seq,"status":status}}),
        event,
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "audit_tests.rs"]
mod tests;
