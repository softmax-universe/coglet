//! Demo coglet: counts clicks in its own `/data` and draws the total on the
//! page that hosts it.
use coglet_guest_rust::{Action, Context, Event, Host, HostError, LogEntry, coglet};

const COUNT: &str = "/data/count";

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let clicks = events.iter().filter(|e| e.kind == "page.click").count() as u64;
    let Some(last) = events.iter().rfind(|e| e.kind == "page.click") else {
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
    ctx.log(&LogEntry {
        level: "info".into(),
        message: format!("count={count}"),
        fields: Default::default(),
    })?;
    let id = ctx.next_id()?;
    ctx.emit(&Action {
        id,
        coglet: MANIFEST_ID.into(),
        capability: "page.render".into(),
        args: serde_json::from_value(serde_json::json!({
            "target": "output", "text": format!("{count} clicks, counted by a coglet in this tab")
        }))
        .map_err(|_| HostError::InvalidArgument)?,
        deadline: ctx
            .logical_time
            .checked_add(5_000_000)
            .ok_or(HostError::InvalidArgument)?,
        correlation_id: last.correlation_id.clone(),
    })
}

const MANIFEST_ID: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
