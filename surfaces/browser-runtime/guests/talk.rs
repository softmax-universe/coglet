//! What Babybear and the cogent behind it share: the exchanges so far, the prompt,
//! and what to say when there is no answer.
//!
//! The prompt and the limits follow the Softmax app, `crates/coglet-llm/src/computer.rs`,
//! without the tools that only the app has.
use crate::act;
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

const TALK: &str = "/data/talk.json";
const MAX_TEXT: usize = 4096;

/// What was said and answered, oldest first.
pub type Past = Vec<(String, String)>;

/// What the person says. Only the page knows the local time.
#[derive(Default, Deserialize, Serialize)]
pub struct Turn {
    pub text: String,
    #[serde(default)]
    pub voice: bool,
    #[serde(default)]
    pub time: String,
}

pub fn read<H: Host, T: DeserializeOwned + Default>(
    ctx: &mut Context<'_, H>,
) -> Result<T, HostError> {
    let bytes = ctx.read_file(TALK)?.unwrap_or_default();
    Ok(serde_json::from_slice(&bytes).unwrap_or_default())
}

pub fn keep<H: Host, T: Serialize>(ctx: &mut Context<'_, H>, talk: &T) -> Result<(), HostError> {
    let bytes = serde_json::to_vec(talk).map_err(|_| HostError::InvalidArgument)?;
    ctx.write_file(TALK, &bytes)
}

/// The start of `text` that the conversation has room for.
pub fn cut(text: &str) -> &str {
    &text[..text.floor_char_boundary(MAX_TEXT)]
}

/// Has the model answer `turn` as `instructions` say. Returns the id under which its answer comes.
pub fn ask_model<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    instructions: &str,
    past: &Past,
    turn: &Turn,
    cause: &Event,
) -> Result<String, HostError> {
    let request = json!({"messages": messages(instructions, past, turn)}).to_string();
    let args = json!({"request": request});
    act(ctx, manifest, "chat.complete", args, cause)
}

/// The model's answer in an outcome, or why there is none.
pub fn answer(outcome: &Value) -> Result<String, &'static str> {
    let made = outcome["result"]["payload_json"].as_str();
    let made: Value = serde_json::from_str(made.unwrap_or_default()).unwrap_or_default();
    match made["text"].as_str() {
        Some(text) => Ok(text.to_owned()),
        None => Err(trouble(&outcome["error"])),
    }
}

fn messages(instructions: &str, past: &Past, turn: &Turn) -> Vec<Value> {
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
        "{instructions} Your reply is shown on the page and may be spoken aloud via text-to-speech, so write plain sentences without formatting. Current host local wall-clock time: {time}. Use this context to answer date/time questions. {how}"
    );
    let mut all = vec![json!({"role": "system", "content": system})];
    for (user, assistant) in past {
        all.push(json!({"role": "user", "content": user}));
        all.push(json!({"role": "assistant", "content": assistant}));
    }
    all.push(json!({"role": "user", "content": cut(&turn.text)}));
    all
}

fn trouble(error: &Value) -> &'static str {
    match error["code"].as_str().unwrap_or_default() {
        "not_found" => {
            "I have no model to think with yet. My coglet is not bound to a chat adapter."
        }
        "resource_exhausted" => {
            "I have talked as much as I may for now. Please come back a little later."
        }
        "permission_denied" => "My model did not accept the key that the chat adapter has.",
        _ => "I could not get an answer. Please try again.",
    }
}
