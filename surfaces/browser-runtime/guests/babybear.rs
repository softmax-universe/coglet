//! Decides which expression Babybear shows on the page: a poke when clicked, and
//! whatever another coglet asks for with a `{"line": NAME}` message, as page-chat
//! sends them. The page knows the names and does the drawing.
use crate::{act, manifest};
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use serde_json::{Value, json};

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let manifest = manifest(ctx)?;
    for event in events {
        let payload = serde_json::to_value(&event.payload).unwrap_or_default();
        let expression = match event.kind.as_str() {
            "page.click" if payload["target"] == "babybear" => json!("poke"),
            "router.message" => {
                let json = payload["payload_json"].as_str().unwrap_or_default();
                let mut said: Value = serde_json::from_str(json).unwrap_or_default();
                said["line"].take()
            }
            _ => continue,
        };
        let Some(name) = expression.as_str() else {
            continue;
        };
        let args = json!({"target": "babybear", "text": name});
        act(ctx, &manifest, "page.render", args, event)?;
    }
    Ok(())
}
