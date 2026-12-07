//! Opt-in attended acceptance driver, not a general-purpose assistant.
//! Literal utterances select immutable operator-reviewed commands. No timers,
//! model tool dispatch, transcript persistence, raw OS or network access.
use ciborium::Value;
use coglet_guest_rust::{Action, Context, Event, Host, HostError, coglet};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const CONFIG: &str = "/code/acceptance/config.json";
const STATE: &str = "/data/acceptance-state.json";
pub const OPERATIONS: &[&str] = &[
    "speech.speak_chunk",
    "speech.session_open",
    "speech.session_close",
    "screen.capture",
    "screen.document",
    "overlay.point",
    "overlay.highlight",
    "overlay.card",
    "overlay.sketch",
    "overlay.figure",
    "overlay.edit",
    "overlay.pause",
    "overlay.resume",
    "overlay.clear",
    "browser.open",
    "browser.snapshot",
    "browser.extract",
    "browser.batch",
    "browser.screenshot",
    "browser.keep",
    "browser.close",
    "browser.commit",
    "mcp.call",
    "mcp.write_call",
    "macos.script",
    "macos.step",
];
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub profile: String,
    pub coglet: String,
    pub surface: String,
    pub operations: Vec<String>,
    pub commands: BTreeMap<String, Command>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub capability: String,
    pub args: BTreeMap<String, Value>,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct State {
    last_step: Option<u64>,
    seq: Option<u64>,
    utterance: Option<String>,
    closed: bool,
}
fn principal(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix)
        .is_some_and(|h| h.len() == 64 && hex(h))
}
fn hex(s: &str) -> bool {
    s.bytes()
        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn text<'a>(e: &'a Event, key: &str) -> Result<&'a str, HostError> {
    e.payload
        .get(key)
        .and_then(Value::as_text)
        .ok_or(HostError::InvalidArgument)
}
impl Config {
    pub fn validate(&self) -> Result<(), HostError> {
        if self.profile != "adr0049-attended-v1"
            || !principal(&self.coglet, "coglet:")
            || !principal(&self.surface, "surface:")
            || self.commands.len() > 32
            || self.operations.len() > OPERATIONS.len()
            || self
                .operations
                .iter()
                .any(|op| !OPERATIONS.contains(&op.as_str()))
            || self
                .operations
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != self.operations.len()
            || self.commands.iter().any(|(phrase, c)| {
                !phrase.starts_with("acceptance ")
                    || phrase.len() > 96
                    || phrase.trim() != phrase
                    || !phrase.is_ascii()
                    || !self.operations.contains(&c.capability)
            })
        {
            return Err(HostError::InvalidArgument);
        }
        Ok(())
    }
}
#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let raw = ctx.read_file(CONFIG)?.ok_or(HostError::PermissionDenied)?;
    if raw.len() > 65536 {
        return Err(HostError::ResourceExhausted);
    }
    let config: Config = serde_json::from_slice(&raw).map_err(|_| HostError::InvalidArgument)?;
    config.validate()?;
    let mut state: State = match ctx.read_file(STATE)? {
        None => State::default(),
        Some(raw) if raw.len() <= 1024 => {
            serde_json::from_slice(&raw).map_err(|_| HostError::InvalidArgument)?
        }
        _ => return Err(HostError::ResourceExhausted),
    };
    if state.last_step.is_some_and(|s| ctx.step <= s) {
        return Err(HostError::Conflict);
    }
    state.last_step = Some(ctx.step);
    for e in events {
        // Only this authenticated native speech source, never inbox/tool/model
        // content, can select a command. Partial transcripts never act.
        if e.source != config.surface || !matches!(e.kind.as_str(), "speech.start" | "speech.end") {
            continue;
        }
        if state.seq.is_some_and(|s| e.seq <= s) {
            continue;
        }
        state.seq = Some(e.seq);
        let utterance = text(e, "utterance")?;
        if utterance.len() != 32 || !hex(utterance) {
            return Err(HostError::InvalidArgument);
        }
        if e.kind == "speech.start" {
            if state.utterance.as_deref() != Some(utterance) {
                state.utterance = Some(utterance.into());
                state.closed = false;
            }
            continue;
        }
        if state.closed || state.utterance.as_deref() != Some(utterance) {
            continue;
        }
        state.closed = true;
        let phrase = text(e, "text")?;
        if let Some(command) = config.commands.get(phrase) {
            let id = ctx.next_id()?;
            ctx.emit(&Action {
                id,
                coglet: config.coglet.clone(),
                capability: command.capability.clone(),
                args: command.args.clone(),
                deadline: ctx
                    .logical_time
                    .checked_add(30_000_000)
                    .ok_or(HostError::InvalidArgument)?,
                correlation_id: e.correlation_id.clone(),
            })?;
        }
    }
    ctx.write_file(
        STATE,
        &serde_json::to_vec(&state).map_err(|_| HostError::InvalidArgument)?,
    )
}
