//! Passes lines between runtimes. On a page it sends what the person submits as
//! `PATH LINE` to the coglet at `PATH` and draws what it receives. Where its
//! manifest gives it no page, it sends every line back.
use crate::{act, manifest};
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use serde_json::{Value, json};

/// The id of the last message sent, to know its outcome from a drawing's.
const SENT: &str = "/data/sent";

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let manifest = manifest(ctx)?;
    let capabilities = manifest["required_capabilities"].as_array();
    let has_page = capabilities.is_some_and(|c| c.contains(&json!("page.render")));
    for event in events {
        let payload = serde_json::to_value(&event.payload).unwrap_or_default();
        let text = |name: &str| payload[name].as_str().unwrap_or_default();
        let shown = match event.kind.as_str() {
            "page.submit" => {
                let Some((path, line)) = text("text").split_once(' ') else {
                    continue;
                };
                let sent = act(ctx, &manifest, "router.send", message(path, line), event)?;
                ctx.write_file(SENT, sent.as_bytes())?;
                continue;
            }
            "router.message" => {
                let said: Value = serde_json::from_str(text("payload_json")).unwrap_or_default();
                let line = said["line"].as_str().unwrap_or_default();
                let from = text("sender_path");
                if !has_page {
                    let back = message(from, &format!("echo: {line}"));
                    act(ctx, &manifest, "router.send", back, event)?;
                    continue;
                }
                format!("{from}: {line}")
            }
            "runtime.inbox" if has_page => {
                let outcome = inbox(ctx, payload["index"].as_u64())?;
                let id = outcome["id"].as_str().unwrap_or_default();
                if outcome["status"] != "failed"
                    || ctx.read_file(SENT)?.as_deref() != Some(id.as_bytes())
                {
                    continue;
                }
                let why = outcome["error"]["code"].as_str().unwrap_or_default();
                format!("not delivered: {why}")
            }
            _ => continue,
        };
        let args = json!({"target": "chat", "text": shown});
        act(ctx, &manifest, "page.render", args, event)?;
    }
    Ok(())
}

/// The payload of the `action.outcome` at line `index` of the inbox.
fn inbox<H: Host>(ctx: &mut Context<'_, H>, index: Option<u64>) -> Result<Value, HostError> {
    let lines = ctx.read_file("/data/inbox.jsonl")?.unwrap_or_default();
    let line = index.and_then(|i| lines.split(|b| *b == b'\n').nth(i as usize));
    let entry: Value = serde_json::from_slice(line.unwrap_or_default()).unwrap_or_default();
    Ok(entry["event"]["payload"].clone())
}

fn message(path: &str, line: &str) -> Value {
    json!({
        "target_path": path, "kind": "chat.line", "correlation_id": "",
        "payload_json": json!({"line": line}).to_string(),
    })
}
