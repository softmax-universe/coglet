//! Public ABI 1.2 example: retained request, exact reply, no negative resampling.
use coglet_guest_rust::read_reply::{Cursor, Reply};
use coglet_guest_rust::{Context, Event, Host, HostError, ReadRequest, coglet};
use coglet_types::Value;
const OWNER: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SURFACE: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const REQUEST: &str = "/data/original_read.cbor";

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    if ctx.step == 0 {
        let request = ReadRequest {
            id: "a".repeat(32),
            surface: SURFACE.into(),
            capability: "expression.state".into(),
            args: Default::default(),
            deadline: 50_000_000,
            correlation_id: "b".repeat(32),
        };
        ctx.write_file(REQUEST, &request.encode().map_err(HostError::Encoding)?)?;
        return ctx.read(&request);
    }
    // This example consumes one answer; the witness read is not sampled again.
    if ctx
        .read_file_range("/data/read_result.txt", 0, 64)?
        .is_some()
    {
        return Ok(());
    }
    for event in events {
        if event.kind != "runtime.inbox" {
            continue;
        }
        let bytes = ctx
            .read_file_range(REQUEST, 0, 65_537)?
            .ok_or(HostError::InvalidArgument)?;
        let request = ReadRequest::decode(&bytes).map_err(HostError::Encoding)?;
        let mut cursor = Cursor::load(ctx)?;
        let reply = cursor.consume(ctx, event, OWNER, &request)?;
        let recorded = match reply {
            Reply::Positive { snapshot, value } => {
                // The application-specific exact observation controls follow-up.
                // No effect is staged merely because a row claimed to be positive.
                if snapshot != 9
                    || value.get("expression") != Some(&Value::Text("happy".into()))
                    || value.get("intensity") != Some(&Value::Integer(123.into()))
                    || value.get("remaining_ms") != Some(&Value::Integer(456.into()))
                    || value.len() != 3
                {
                    return Err(HostError::InvalidArgument);
                }
                ctx.read(&ReadRequest {
                    id: "e".repeat(32),
                    correlation_id: "f".repeat(32),
                    ..request
                })?;
                "positive".to_owned()
            }
            Reply::Negative { code } => code,
        };
        ctx.write_file("/data/read_result.txt", recorded.as_bytes())?;
    }
    Ok(())
}
