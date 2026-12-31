//! Face control: never a turn, never a fallback, never replay an uncertain send.
use crate::{
    act,
    audit_report::{MAX_BYTES, Report},
    babybear::{Talk, read},
    talk::keep,
};
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
const FILE: &str = "/data/face-audit.json";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Control {
    audit_report: Report,
    // Stored observers use an optimistic, durable reservation. Browser controls
    // keep their original closed body; they are connection-local, not durable.
    #[serde(default)]
    expected_number: Option<u64>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    action: String,
    cogent: String,
    number: u64,
    routing: String,
    summary: Option<Value>,
}
fn state<H: Host>(ctx: &mut Context<'_, H>) -> Result<Option<Pending>, HostError> {
    match ctx.read_file(FILE)? {
        None => Ok(None),
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| HostError::InvalidArgument),
    }
}
fn save<H: Host>(ctx: &mut Context<'_, H>, s: &Pending) -> Result<(), HostError> {
    ctx.write_file(
        FILE,
        &serde_json::to_vec(s).map_err(|_| HostError::InvalidArgument)?,
    )
}
fn show<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    status: Value,
    event: &Event,
) -> Result<(), HostError> {
    // A stored observer has no page adapter. Its existing durable Pending is
    // the readback surface; do not introduce a status-forwarding capability.
    if cfg!(feature = "audit_observer")
        && (!cfg!(test) || !manifest["required_capabilities"]
            .as_array()
            .is_some_and(|caps| caps.iter().any(|c| c == "page.render")))
    {
        return Ok(());
    }
    act(
        ctx,
        manifest,
        "page.render",
        json!({"target":"babybear-audit", "text":status.to_string()}),
        event,
    )?;
    Ok(())
}
fn shown(s: &Pending) -> Value {
    json!({"number":s.number, "routing":s.routing, "audit_summary":s.summary})
}
fn busy(s: &Pending) -> bool {
    s.routing == "pending" || s.routing == "unknown" || (s.routing == "sent" && s.summary.is_none())
}
/// `page.submit` is a host event; the first-party client fences this reserved
/// target from generic emits and accepts no page/model/helper invocation.
pub fn heard<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    event: &Event,
) -> Result<bool, HostError> {
    heard_mode(ctx, manifest, event, false)
}
#[cfg(feature = "audit_observer")]
pub fn heard_stored<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    event: &Event,
) -> Result<bool, HostError> {
    heard_mode(ctx, manifest, event, true)
}
fn heard_mode<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    event: &Event,
    stored: bool,
) -> Result<bool, HostError> {
    let payload = serde_json::to_value(&event.payload).unwrap_or_default();
    if event.kind == "page.submit" && payload["target"] == "babybear-audit" {
        let raw = payload["text"].as_str().unwrap_or_default();
        if !stored
            && serde_json::from_str::<Value>(raw)
                .ok()
                .is_some_and(|v| v.get("expected_number").is_some())
        {
            show(ctx, manifest, json!({"error":"invalid_report"}), event)?;
            return Ok(true);
        }
        let control = serde_json::from_str::<Control>(raw)
            .ok()
            .filter(|c| raw.len() <= MAX_BYTES && c.audit_report.valid());
        let Some(control) = control else {
            show(ctx, manifest, json!({"error":"invalid_report"}), event)?;
            return Ok(true);
        };
        if let Some(s) = state(ctx)?
            && busy(&s)
        {
            show(
                ctx,
                manifest,
                json!({"error":"pending", "current":shown(&s)}),
                event,
            )?;
            return Ok(true);
        }
        let bytes = ctx
            .read_file_range("/code/settings.json", 0, 16385)?
            .unwrap_or_default();
        let settings: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        let Some(cogent) = settings["cogent"].as_str().filter(|p| {
            bytes.len() <= 16384
                && p.starts_with("/user/")
                && p.len() <= 256
                && p.split('/').skip(1).all(|s| {
                    !s.is_empty()
                        && s != "."
                        && s != ".."
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
                })
        }) else {
            show(ctx, manifest, json!({"error":"unconfigured"}), event)?;
            return Ok(true);
        };
        // Use the same durable counter, without replacing any open conversation.
        if stored && state(ctx)?.is_some() && ctx.read_file("/data/talk.json")?.is_none() {
            return Err(HostError::InvalidArgument);
        }
        let mut talk: Talk = read(ctx)?;
        if let Some(open) = &mut talk.open {
            open.number.get_or_insert(talk.asked);
        }
        talk.asked = talk
            .asked
            .checked_add(1)
            .ok_or(HostError::InvalidArgument)?;
        let number = talk.asked;
        // The check and reservation run in the stored coglet's serialized step,
        // not in the tab. Held/replayed controls cannot reserve a fresh number.
        if (stored && control.expected_number != Some(number))
            || (!stored && control.expected_number.is_some())
        {
            return Ok(true);
        }
        let body = json!({"number":number,"audit_report":control.audit_report});
        let action = act(
            ctx,
            manifest,
            "router.send",
            json!({"target_path":cogent,"kind":"cogent.ask","correlation_id":"","payload_json":body.to_string()}),
            event,
        )?;
        keep(ctx, &talk)?;
        let s = Pending {
            action,
            cogent: cogent.into(),
            number,
            routing: "pending".into(),
            summary: None,
        };
        save(ctx, &s)?;
        show(ctx, manifest, shown(&s), event)?;
        return Ok(true);
    }
    if event.kind == "router.message" {
        let raw = payload["payload_json"].as_str().unwrap_or_default();
        let body: Value = serde_json::from_str(raw).unwrap_or_default();
        if body.get("audit_summary").is_some() {
            if let Some(mut s) = state(ctx)?
                && payload["kind"] == "cogent.answer"
                && payload["sender_path"] == s.cogent
                && body["number"] == s.number
                && s.summary.is_none()
                && let Some(summary) = summary(&body, raw.len())
            {
                s.summary = Some(summary);
                save(ctx, &s)?;
                show(ctx, manifest, shown(&s), event)?;
            }
            return Ok(true);
        }
    }
    Ok(false)
}
fn summary(body: &Value, bytes: usize) -> Option<Value> {
    let fields = body.as_object()?;
    let s = body["audit_summary"].as_object()?;
    let status = s.get("status")?.as_str()?;
    if bytes > MAX_BYTES
        || fields.len() != 2
        || !matches!(status, "sent" | "failed" | "unknown" | "busy")
        || s.keys().any(|k| k != "status" && k != "seq")
    {
        return None;
    }
    if status == "busy" {
        if s.len() != 1 {
            return None;
        }
    } else if !s
        .get("seq")
        .is_some_and(|n| n.as_u64().is_some_and(|n| n > 0))
    {
        return None;
    }
    Some(body["audit_summary"].clone())
}
pub fn waiting<H: Host>(ctx: &mut Context<'_, H>) -> Result<Vec<String>, HostError> {
    Ok(state(ctx)?
        .filter(|s| s.routing == "pending")
        .into_iter()
        .map(|s| s.action)
        .collect())
}
pub fn settled<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    outcome: &Value,
    event: &Event,
) -> Result<bool, HostError> {
    let Some(mut s) = state(ctx)?.filter(|s| outcome["id"] == s.action) else {
        return Ok(false);
    };
    s.routing = match outcome["status"].as_str() {
        Some("ok" | "succeeded") => "sent",
        Some("error" | "failed" | "rejected" | "cancelled" | "expired")
            if outcome["error"]["details"]["effect"] != "unknown" =>
        {
            "failed"
        }
        _ => "unknown",
    }
    .into();
    save(ctx, &s)?;
    show(ctx, manifest, shown(&s), event)?;
    Ok(true)
}

#[cfg(test)]
#[path = "face_audit_tests.rs"]
mod tests;
