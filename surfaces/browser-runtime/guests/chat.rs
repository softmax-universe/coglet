//! Passes lines between runtimes. On a page it sends what the person submits as
//! `PATH LINE` to the coglet at `PATH` and draws what it receives. Where its
//! manifest gives it no page, it sends every line back.
use crate::{act, inbox, manifest};
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use serde_json::{Value, json};

/// The id of the last message sent, to know its outcome from a drawing's.
const SENT: &str = "/data/sent";

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let manifest = manifest(ctx)?;
    let capabilities = manifest["required_capabilities"].as_array();
    let has_page = capabilities.is_some_and(|c| c.contains(&json!("page.render")));
    let mut inbox_read = false;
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
            // The first one finds all that is new.
            "runtime.inbox" if has_page && !inbox_read => {
                inbox_read = true;
                let sent = ctx
                    .read_file(SENT)?
                    .and_then(|id| String::from_utf8(id).ok());
                let wanted: Vec<_> = sent.into_iter().collect();
                let outcome = inbox::news(ctx, &wanted)?.pop().unwrap_or_default();
                if outcome["status"] != "failed" {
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

fn message(path: &str, line: &str) -> Value {
    json!({
        "target_path": path, "kind": "chat.line", "correlation_id": "",
        "payload_json": json!({"line": line}).to_string(),
    })
}
