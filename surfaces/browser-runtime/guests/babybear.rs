//! Babybear on a page. The person talks to it with `page.submit`, and a model
//! answers through the `chat` adapter of Cogora. The coglet keeps the conversation
//! and says with `page.render` what the page should do:
//!
//! - `{"show": NAME}` shows an expression. A poke when clicked, and whatever
//!   another coglet asks for with a `{"line": NAME}` message, as page-chat sends.
//! - `{"say": TEXT}` is the answer. `{"trouble": TEXT}` says why there is none.
//!
//! The prompt and the limits follow the Softmax app, `crates/coglet-llm/src/computer.rs`,
//! without the tools that only the app has.
use crate::{act, inbox, manifest};
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const TALK: &str = "/data/talk.json";
/// Exchanges the model is reminded of.
const HISTORY: usize = 8;
const MAX_TEXT: usize = 4096;

#[derive(Default, Deserialize, Serialize)]
struct Talk {
    /// What was said and answered, oldest first.
    past: Vec<(String, String)>,
    /// The id of the question that waits for an answer, and what was said.
    /// The answer to an older question is ignored.
    open: Option<(String, String)>,
}

/// What the page submits as JSON. Only the page knows the local time.
#[derive(Default, Deserialize)]
struct Turn {
    text: String,
    #[serde(default)]
    voice: bool,
    #[serde(default)]
    time: String,
}

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let manifest = manifest(ctx)?;
    for event in events {
        let payload = serde_json::to_value(&event.payload).unwrap_or_default();
        let shown = match event.kind.as_str() {
            "page.click" if payload["target"] == "babybear" => json!({"show": "poke"}),
            "page.submit" if payload["target"] == "babybear" => {
                let turn = payload["text"].as_str().unwrap_or_default();
                let turn: Turn = serde_json::from_str(turn).unwrap_or_default();
                let said = cut(turn.text.trim());
                if said.is_empty() {
                    continue;
                }
                let mut talk = talk(ctx)?;
                let request = json!({"messages": messages(&talk, &turn, said)}).to_string();
                let args = json!({"request": request});
                let id = act(ctx, &manifest, "chat.complete", args, event)?;
                talk.open = Some((id, said.to_owned()));
                keep(ctx, &talk)?;
                json!({"show": "thinking"})
            }
            "runtime.inbox" => {
                let outcome = inbox(ctx, payload["index"].as_u64())?;
                let mut talk = talk(ctx)?;
                let Some((_, said)) = talk.open.take_if(|(id, _)| outcome["id"] == **id) else {
                    continue;
                };
                let answer = outcome["result"]["payload_json"].as_str();
                let answer: Value =
                    serde_json::from_str(answer.unwrap_or_default()).unwrap_or_default();
                let shown = match answer["text"].as_str() {
                    Some(text) => {
                        talk.past.push((said, cut(text).to_owned()));
                        let old = talk.past.len().saturating_sub(HISTORY);
                        talk.past.drain(..old);
                        json!({"say": text})
                    }
                    None => json!({"trouble": trouble(&outcome["error"])}),
                };
                keep(ctx, &talk)?;
                shown
            }
            "router.message" => {
                let json = payload["payload_json"].as_str().unwrap_or_default();
                let said: Value = serde_json::from_str(json).unwrap_or_default();
                match said["line"].as_str() {
                    Some(name) => json!({"show": name}),
                    None => continue,
                }
            }
            _ => continue,
        };
        let args = json!({"target": "babybear", "text": shown.to_string()});
        act(ctx, &manifest, "page.render", args, event)?;
    }
    Ok(())
}

fn talk<H: Host>(ctx: &mut Context<'_, H>) -> Result<Talk, HostError> {
    let bytes = ctx.read_file(TALK)?.unwrap_or_default();
    Ok(serde_json::from_slice(&bytes).unwrap_or_default())
}

fn keep<H: Host>(ctx: &mut Context<'_, H>, talk: &Talk) -> Result<(), HostError> {
    let bytes = serde_json::to_vec(talk).map_err(|_| HostError::InvalidArgument)?;
    ctx.write_file(TALK, &bytes)
}

/// The start of `text` that the conversation has room for.
fn cut(text: &str) -> &str {
    &text[..text.floor_char_boundary(MAX_TEXT)]
}

fn messages(talk: &Talk, turn: &Turn, said: &str) -> Vec<Value> {
    let time = match cut(&turn.time) {
        "" => "unavailable; do not guess the current time",
        time => time,
    };
    let how = if turn.voice {
        "The user spoke aloud into their microphone, and their browser transcribed their speech to text for this turn. If asked whether you can hear them, confirm yes, via live speech transcription. You do not receive raw audio: do not claim perception of raw tone, pitch, or ambient background noise."
    } else {
        "The user typed this turn. Do not describe this typed turn as microphone speech."
    };
    let system = format!(
        "You are Babybear, a warm, concise spoken desktop companion. Speak naturally and helpfully. Current host local wall-clock time: {time}. Use this context to answer date/time questions. You run in a browser tab now, because the Softmax app is not running on this computer. You cannot see the screen or act on the computer from here; if the user asks for that, say that the Softmax app for Mac can. Give a concise grounded result. Your reply is shown on the page and may be spoken aloud via text-to-speech, so write plain sentences without formatting. {how}"
    );
    let mut all = vec![json!({"role": "system", "content": system})];
    for (user, assistant) in &talk.past {
        all.push(json!({"role": "user", "content": user}));
        all.push(json!({"role": "assistant", "content": assistant}));
    }
    all.push(json!({"role": "user", "content": said}));
    all
}

fn trouble(error: &Value) -> &'static str {
    match error["code"].as_str().unwrap_or_default() {
        "not_found" => {
            "I have no model to think with yet. My coglet is not bound to a chat adapter."
        }
        "permission_denied" => "My model did not accept the key that the chat adapter has.",
        _ => "I could not get an answer. Please try again.",
    }
}
