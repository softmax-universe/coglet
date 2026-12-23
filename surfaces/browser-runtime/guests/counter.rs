//! Counts clicks in its own `/data` and draws the total on the page.
use crate::{act, manifest};
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use serde_json::json;

const COUNT: &str = "/data/count";

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let add = |e: &&Event| {
        let payload = serde_json::to_value(&e.payload).unwrap_or_default();
        e.kind == "page.click" && payload["target"] == "add"
    };
    let clicks = events.iter().filter(add).count() as u64;
    let Some(last) = events.iter().rfind(add) else {
        return Ok(()); // Action outcomes wake us too. Drawing again would loop.
    };
    let before = match ctx.read_file(COUNT)? {
        Some(bytes) => String::from_utf8(bytes)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(HostError::InvalidArgument)?,
        None => 0,
    };
    let count = before
        .checked_add(clicks)
        .ok_or(HostError::ResourceExhausted)?;
    ctx.write_file(COUNT, count.to_string().as_bytes())?;
    let manifest = manifest(ctx)?;
    let text = format!("{count} clicks, counted by a coglet in this tab");
    let args = json!({"target": "count", "text": text});
    act(ctx, &manifest, "page.render", args, last).map(drop)
}
