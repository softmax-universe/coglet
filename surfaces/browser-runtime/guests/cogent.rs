//! A cogent that Cogora runs, so that it is there when no tab is open. It keeps one
//! conversation with its owner, whichever Babybear they talk to. A Babybear sends it
//! `{"ask": TURN, "number": N}`, and it sends back `{"say": TEXT, "number": N}`, or
//! `trouble` with why there is no answer. If the question came with a page to act on, the
//! answer can have `"do": [ACTION, ...]` next to the words.
//!
//! It also keeps a text for its pages, so that they look the same in every browser:
//! `{"keep": TEXT}` replaces it, and `{"recall": true}` is answered with `{"place": TEXT}`.
//!
//! Who it is stands in `/code/instructions.md`, and what it remembers under `/data`.
//! It knows neither its owner nor its path, so both may change.
use crate::talk::{Past, Turn, answer, ask_model, cut, keep, read, split};
use crate::{act, inbox, manifest};
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Exchanges the model is reminded of. The adapter takes 64 messages.
const HISTORY: usize = 24;
/// The most text of them, in bytes. Cogora takes 240 KiB, escapes included.
const MAX_PAST: usize = 48 * 1024;
/// Questions that may wait at once. The oldest is given up.
const MAX_WAITING: usize = 16;
const PLACE: &str = "/data/place";
const MAX_PLACE: usize = 16 * 1024;

#[derive(Default, Deserialize, Serialize)]
struct Talk {
    past: Past,
    waiting: Vec<Waiting>,
}

#[derive(Deserialize, Serialize)]
struct Waiting {
    /// Of the action that asked the model.
    id: String,
    said: String,
    from: String,
    number: Value,
}

#[derive(Deserialize)]
struct Asked {
    ask: Turn,
    number: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Place {
    Keep(String),
    Recall(bool),
}

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let manifest = manifest(ctx)?;
    let instructions = ctx.read_file("/code/instructions.md")?.unwrap_or_default();
    let instructions = String::from_utf8_lossy(&instructions);
    for event in events {
        let payload = serde_json::to_value(&event.payload).unwrap_or_default();
        match event.kind.as_str() {
            "router.message" => {
                let json = payload["payload_json"].as_str().unwrap_or_default();
                let from = payload["sender_path"].as_str().unwrap_or_default();
                match serde_json::from_str(json) {
                    Ok(Place::Keep(text)) if text.len() <= MAX_PLACE => {
                        ctx.write_file(PLACE, text.as_bytes())?;
                    }
                    Ok(Place::Recall(true)) => {
                        let place = ctx.read_file(PLACE)?.unwrap_or_default();
                        let place = json!({"place": String::from_utf8_lossy(&place)});
                        let args = json!({"target_path": from, "kind": "cogent.place",
                            "correlation_id": "", "payload_json": place.to_string()});
                        act(ctx, &manifest, "router.send", args, event)?;
                    }
                    _ => {}
                }
                let Ok(Asked { mut ask, number }) = serde_json::from_str(json) else {
                    continue;
                };
                ask.text = cut(ask.text.trim()).to_owned();
                if ask.text.is_empty() {
                    continue;
                }
                let mut talk: Talk = read(ctx)?;
                let id = ask_model(ctx, &manifest, instructions.trim(), &talk.past, &ask, event)?;
                talk.waiting.push(Waiting {
                    id,
                    said: ask.text,
                    from: from.to_owned(),
                    number: number.into(),
                });
                let old = talk.waiting.len().saturating_sub(MAX_WAITING);
                talk.waiting.drain(..old);
                keep(ctx, &talk)?;
            }
            "runtime.inbox" => {
                let outcome = inbox(ctx, payload["index"].as_u64())?;
                let mut talk: Talk = read(ctx)?;
                let Some(at) = talk.waiting.iter().position(|w| outcome["id"] == *w.id) else {
                    continue;
                };
                let asked = talk.waiting.remove(at);
                let mut reply = match answer(&outcome) {
                    Ok(text) => {
                        talk.past.push((asked.said, cut(&text).to_owned()));
                        forget(&mut talk.past);
                        let (say, done) = split(&text);
                        json!({"say": say, "do": done})
                    }
                    Err(why) => json!({"trouble": why}),
                };
                keep(ctx, &talk)?;
                reply["number"] = asked.number;
                let args = json!({"target_path": asked.from, "kind": "cogent.answer",
                    "correlation_id": "", "payload_json": reply.to_string()});
                act(ctx, &manifest, "router.send", args, event)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn forget(past: &mut Past) {
    let size = |past: &Past| past.iter().map(|(a, b)| a.len() + b.len()).sum::<usize>();
    while past.len() > HISTORY || size(past) > MAX_PAST {
        past.remove(0);
    }
}
