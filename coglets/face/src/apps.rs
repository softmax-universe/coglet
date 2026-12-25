//! Opt-in app routing: one Choice question per final utterance, sent as a typed
//! `llm.complete` request until `decide.ask` has an ABI. No transcript persists.
use super::*;
use coglet_guest_rust::LlmRequest;

pub const CONFIG: &str = "/code/face/apps.json";
/// `input.kind` of the Choice request.
pub const KIND: &str = "decide.choice";
const MAX_APPS: usize = 16;
const SCALE: u64 = 1_000_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    apps: Vec<String>,
    model: String,
    /// The only inbox sender whose `llm.reply` may answer.
    llm_sender: String,
    min_confidence_millionths: u64,
}

/// The one outstanding question of a speech source.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ask {
    request: String,
    correlation: String,
    utterance: String,
    offered: Vec<String>,
}

/// Absent = no app routing; present but malformed fails closed.
pub(super) fn config<H: Host>(ctx: &mut Context<'_, H>) -> Result<Option<Config>, HostError> {
    let Some(bytes) = ctx.read_file(CONFIG)? else {
        return Ok(None);
    };
    if bytes.len() > 2048 {
        return Err(HostError::ResourceExhausted);
    }
    let cfg: Config = serde_json::from_slice(&bytes).map_err(|_| HostError::InvalidArgument)?;
    let unique: std::collections::BTreeSet<_> = cfg.apps.iter().collect();
    if !(2..=MAX_APPS).contains(&cfg.apps.len())
        || unique.len() != cfg.apps.len()
        || !cfg.apps.iter().all(|app| tools::app_name(app))
        || cfg.model.is_empty()
        || !router_source(&cfg.llm_sender)
        || cfg.min_confidence_millionths > SCALE
    {
        return Err(HostError::InvalidArgument);
    }
    Ok(Some(cfg))
}

pub(super) fn ask<H: Host>(
    ctx: &mut Context<'_, H>,
    cfg: &Config,
    transcript: &str,
    utterance: &str,
    correlation: &str,
) -> Result<Ask, HostError> {
    let id = ctx.next_id()?;
    let options = cfg.apps.iter().cloned().map(Value::Text).collect();
    ctx.llm(&LlmRequest {
        id: id.clone(),
        correlation_id: correlation.into(),
        capability: "llm.complete".into(),
        model: cfg.model.clone(),
        input: BTreeMap::from([
            ("kind".into(), Value::Text(KIND.into())),
            (
                "instructions".into(),
                Value::Text("Which app is this utterance for?".into()),
            ),
            ("state".into(), Value::Text(transcript.into())),
            ("options".into(), Value::Array(options)),
        ]),
    })?;
    Ok(Ask {
        request: id,
        correlation: correlation.into(),
        utterance: utterance.into(),
        offered: cfg.apps.clone(),
    })
}

/// Consume one `llm.reply` inbox row. A confident, offered choice emits
/// `face.route`; every other answer to a pending question asks the user.
/// Rows from other senders and unmatched or superseded requests do nothing.
pub(super) fn reply<H: Host>(
    ctx: &mut Context<'_, H>,
    own: &str,
    cfg: &Config,
    asks: &mut BTreeMap<String, Ask>,
    row: &serde_json::Value,
) -> Result<(), HostError> {
    if row["sender"].as_str() != Some(cfg.llm_sender.as_str()) {
        return Ok(());
    }
    let event = &row["event"];
    let payload = &event["payload"];
    let Some(source) = asks.iter().find_map(|(source, ask)| {
        (payload["request_id"].as_str() == Some(&ask.request)
            && event["correlation_id"].as_str() == Some(&ask.correlation))
        .then(|| source.clone())
    }) else {
        return Ok(());
    };
    let Some(ask) = asks.remove(&source) else {
        return Ok(());
    };
    let output = &payload["output"];
    let chosen = output["choice"].as_str().filter(|choice| {
        payload["status"] == "succeeded"
            && ask.offered.iter().any(|app| app == choice)
            && output["confidence"]
                .as_u64()
                .is_some_and(|c| (cfg.min_confidence_millionths..=SCALE).contains(&c))
    });
    if let Some(app) = chosen {
        let args = BTreeMap::from([
            ("app".into(), Value::Text(app.into())),
            ("source".into(), Value::Text(source)),
            ("utterance".into(), Value::Text(ask.utterance)),
        ]);
        return emit_action(ctx, own, "face.route", args, &ask.correlation);
    }
    let question = format!("Which app should handle that: {}?", ask.offered.join(", "));
    let stream = ctx.next_id()?;
    let args = BTreeMap::from([
        ("stream".into(), Value::Text(stream)),
        ("chunk".into(), Value::Integer(0.into())),
        ("text".into(), Value::Text(question)),
        ("final".into(), Value::Bool(true)),
    ]);
    emit_action(ctx, own, "speech.speak_chunk", args, &ask.correlation)
}
