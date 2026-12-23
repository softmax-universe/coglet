//! Passes each request on to another coglet, or asks the host about it, and sends
//! the answer back to whoever asked. `after` answers when a timer fires, and `forever`
//! passes every message on.
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use coglet_kinds::step::{ReadCode, code_json};
use coglet_kinds::{Coglet, Cx, Input, run};
use serde_json::{Value, json};

struct Relay(Value);
impl Coglet for Relay {
    /// Who asked last.
    type State = String;
    fn open(read: &mut ReadCode<'_>) -> Result<Self, HostError> {
        Ok(Self(code_json(read, "/code/relay.json")?))
    }
    fn handle(&self, asker: &mut String, input: Input, cx: &mut Cx) -> Result<(), HostError> {
        match input {
            Input::Message(m) if self.0["forever"].is_string() => {
                cx.send(self.0["forever"].as_str().unwrap_or(""), "ask", m.body);
            }
            Input::Timer(_) => cx.send(asker, "answer", json!("time")),
            Input::Message(m) if m.kind == "ask" => {
                *asker = m.from;
                if let Some(to) = self.0["to"].as_str() {
                    cx.send(to, "ask", m.body);
                } else if let Some(capability) = self.0["ask"].as_str() {
                    let request = json!({"request_json": m.body.to_string()});
                    cx.call("asked", capability, request);
                } else if let Some(after) = self.0["after"].as_u64() {
                    cx.timer("after", after);
                }
            }
            Input::Message(m) => cx.send(asker, "answer", m.body),
            Input::Outcome { result, .. } => cx.send(
                asker,
                "answer",
                match result {
                    Ok(value) => json!({"ok": value}),
                    Err(failure) => json!({"failed": failure.code}),
                },
            ),
            Input::Undelivered { failure, .. } => {
                cx.send(asker, "answer", json!({"failed": failure.code}));
            }
            _ => {}
        }
        Ok(())
    }
}

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    run::<Relay, H>(ctx, events)
}
