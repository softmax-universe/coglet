//! `coglets/echo` written with `#[coglet(raw)]`, so test_wasm.py can compare the two.
use coglet_guest_rust::{Context, Host, HostError, cbor, coglet};

const ID: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[coglet(raw)]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[u8]) -> Result<(), HostError> {
    for event in cbor::events(events) {
        let event = event?;
        if event.kind == "test.echo" {
            let deadline = ctx.logical_time + 1_000_000;
            let args = event.payload.as_bytes();
            ctx.emit_raw(ID, "test.echo", args, deadline, event.correlation_id)?;
        }
    }
    Ok(())
}
