//! `AgentLoop` guest for `tests/trim_chat_replay.rs`. Tool results are local.
use coglet_guest_rust::{
    Context, Event, Host, HostError,
    chat::{AgentLoop, ChatConfig, ContentBlock, ToolDispatch, ToolResultTrim, cbor_to_json},
    coglet,
};

const STATE: &str = "/data/agent.json";
const SETTING: &str = "/data/trim.json";

#[coglet]
fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let encoding = |e: serde_json::Error| HostError::Encoding(e.to_string());
    let mut agent = AgentLoop::load(ctx, STATE)?;
    let mut config = ChatConfig::new("chat-route");
    for event in events {
        // The start event picks the setting; it is kept for later wakes.
        if event.kind == "chat.start"
            && let Some(value) = event.payload.get("trim")
        {
            let bytes = serde_json::to_vec(&cbor_to_json(value)?).map_err(encoding)?;
            ctx.write_file(SETTING, &bytes)?;
        }
        config.trim = ctx
            .read_file(SETTING)?
            .map(|bytes| serde_json::from_slice::<ToolResultTrim>(&bytes))
            .transpose()
            .map_err(encoding)?;
        if event.kind == "chat.start" {
            let text = vec![ContentBlock::text("go")];
            agent.start_turn(ctx, &config, &event.correlation_id, text)?;
        } else {
            agent.on_event(ctx, &config, event, |ctx, call, _| {
                let line = match call.name.as_str() {
                    "read" => "the same file line\n".to_owned(),
                    _ => format!("status observed at step {}\n", ctx.step),
                };
                Ok(ToolDispatch::LocalResult {
                    content: vec![ContentBlock::text(line.repeat(20))],
                    is_error: false,
                })
            })?;
        }
    }
    agent.save(ctx, STATE)
}
