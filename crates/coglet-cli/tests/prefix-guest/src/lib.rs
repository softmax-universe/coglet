//! Guest for `tests/prefix_compaction_replay.rs`. It keeps a `PrefixController`
//! in `/data` and puts its prefix in the `llm.complete` and `llm.chat` requests
//! of every wake. Compaction is off unless the start event asks for it.
use coglet_guest_rust::{
    Context, Event, Host, HostError, LlmRequest, LogEntry,
    chat::{
        ChatConfig, Message, SystemBlock, build_request, cbor_to_json, json_object_to_profile_map,
    },
    coglet,
};
use coglet_memory::context::pre_expiry::{Occupancy, PrefixController, ProducedSummary};
use serde_json::{Value, json};

const STATE: &str = "/data/prefix.json";
const OLD: &str = "old turn one\nold turn two\n";
const KEPT: &str = "KEEP newest turn\n";

#[coglet]
fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let encoding = |e: serde_json::Error| HostError::Encoding(e.to_string());
    let invalid = |_| HostError::InvalidArgument;
    let now = ctx.logical_time;
    for event in events {
        let payload = event
            .payload
            .iter()
            .map(|(key, value)| Ok((key.clone(), cbor_to_json(value)?)))
            .collect::<Result<serde_json::Map<String, Value>, HostError>>()?;
        let mut controller = ctx
            .read_file(STATE)?
            .map(|bytes| serde_json::from_slice::<PrefixController>(&bytes))
            .transpose()
            .map_err(encoding)?;
        if let Some(setting) = payload.get("compaction") {
            let expires = setting["expires"]
                .as_u64()
                .ok_or(HostError::InvalidArgument)?;
            let prefix = format!("{OLD}{KEPT}");
            let mut new =
                PrefixController::new(prefix, OLD.len(), now, expires, 9000).map_err(invalid)?;
            // The summary is produced elsewhere; the event only carries it.
            if let Some(text) = setting["summary"].as_str() {
                let job = ProducedSummary::new(new.binding(), text).map_err(invalid)?;
                new.stage(now, job).map_err(invalid)?;
            }
            controller = Some(new);
        }
        let prefix = match &mut controller {
            None => format!("{OLD}{KEPT}"),
            Some(controller) => {
                let used = payload
                    .get("used")
                    .and_then(Value::as_u64)
                    .ok_or(HostError::InvalidArgument)?;
                let occupancy = Occupancy {
                    used,
                    capacity: 100,
                };
                let decision = controller.observe(now, occupancy).map_err(invalid)?;
                ctx.log(&LogEntry {
                    level: "info".into(),
                    message: format!("{decision:?}"),
                    fields: Default::default(),
                })?;
                ctx.write_file(STATE, &serde_json::to_vec(controller).map_err(encoding)?)?;
                controller.prefix().to_owned()
            }
        };

        let tail = format!("turn {}\n", ctx.step);
        let complete = LlmRequest {
            id: ctx.next_id()?,
            correlation_id: event.correlation_id.clone(),
            capability: "llm.complete".into(),
            model: "complete-route".into(),
            input: json_object_to_profile_map(&json!({ "prompt": format!("{prefix}{tail}") }))?,
        };
        ctx.llm(&complete)?;
        let mut config = ChatConfig::new("chat-route");
        config.system = vec![SystemBlock::text(prefix)];
        let id = ctx.next_id()?;
        let chat = build_request(id, &event.correlation_id, &config, &[Message::user(tail)])?;
        ctx.llm(&chat)?;
    }
    Ok(())
}
