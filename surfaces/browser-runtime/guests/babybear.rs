//! Babybear on a page. The person talks to it with `page.submit`. A cogent answers,
//! if the page names one, and else a model through the `chat` adapter of Cogora. The
//! coglet says with `page.render` what the page should do:
//!
//! - `{"show": NAME}` shows an expression. A poke when clicked, and whatever
//!   another coglet asks for with a `{"line": NAME}` message, as page-chat sends.
//! - `{"say": TEXT}` is the answer. `{"trouble": TEXT}` says why there is none.
//!
//! `cogent.rs` says what it exchanges with a cogent.
use crate::talk::{Past, Turn, answer, ask_model, cut, keep, read};
use crate::{act, inbox, manifest};
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Exchanges the model is reminded of.
const HISTORY: usize = 8;
const INSTRUCTIONS: &str = "You are Babybear, a warm, concise spoken desktop companion. Speak naturally and helpfully. You run in a browser tab now, because the Softmax app is not running on this computer. You cannot see the screen or act on the computer from here; if the user asks for that, say that the Softmax app for Mac can. Give a concise grounded result.";

#[derive(Default, Deserialize, Serialize)]
struct Talk {
    /// Empty with a cogent, which keeps the conversation itself.
    past: Past,
    /// Questions so far.
    asked: u64,
    /// The answer to an older question is ignored.
    open: Option<Open>,
}

/// The question that waits for an answer.
#[derive(Deserialize, Serialize)]
struct Open {
    /// Of the action that asked.
    id: String,
    said: String,
    /// The path of the cogent that was asked.
    cogent: Option<String>,
}

/// What the page submits as JSON.
#[derive(Default, Deserialize)]
struct Submitted {
    #[serde(flatten)]
    turn: Turn,
    cogent: Option<String>,
}

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let manifest = manifest(ctx)?;
    for event in events {
        let payload = serde_json::to_value(&event.payload).unwrap_or_default();
        let shown = match event.kind.as_str() {
            "page.click" if payload["target"] == "babybear" => json!({"show": "poke"}),
            "page.submit" if payload["target"] == "babybear" => {
                let text = payload["text"].as_str().unwrap_or_default();
                let Submitted { mut turn, cogent } = serde_json::from_str(text).unwrap_or_default();
                turn.text = cut(turn.text.trim()).to_owned();
                if turn.text.is_empty() {
                    continue;
                }
                let mut talk: Talk = read(ctx)?;
                talk.asked += 1;
                let id = match &cogent {
                    Some(path) => {
                        let ask = json!({"ask": turn, "number": talk.asked}).to_string();
                        let args = json!({"target_path": path, "kind": "cogent.ask",
                            "correlation_id": "", "payload_json": ask});
                        act(ctx, &manifest, "router.send", args, event)?
                    }
                    None => ask_model(ctx, &manifest, INSTRUCTIONS, &talk.past, &turn, event)?,
                };
                let said = turn.text;
                talk.open = Some(Open { id, said, cogent });
                keep(ctx, &talk)?;
                json!({"show": "thinking"})
            }
            "runtime.inbox" => {
                let outcome = inbox(ctx, payload["index"].as_u64())?;
                let mut talk: Talk = read(ctx)?;
                // That a cogent got the question is not its answer.
                let Some(open) = talk.open.take_if(|open| {
                    outcome["id"] == *open.id
                        && (open.cogent.is_none() || outcome["status"] == "failed")
                }) else {
                    continue;
                };
                let shown = match answer(&outcome) {
                    _ if open.cogent.is_some()
                        && outcome["error"]["code"] != "resource_exhausted" =>
                    {
                        json!({"trouble": "I cannot reach your cogent. It may be stopped."})
                    }
                    Ok(text) => {
                        talk.past.push((open.said, cut(&text).to_owned()));
                        let old = talk.past.len().saturating_sub(HISTORY);
                        talk.past.drain(..old);
                        json!({"say": text})
                    }
                    Err(why) => json!({"trouble": why}),
                };
                keep(ctx, &talk)?;
                shown
            }
            "router.message" => {
                let json = payload["payload_json"].as_str().unwrap_or_default();
                let said: Value = serde_json::from_str(json).unwrap_or_default();
                if let Some(name) = said["line"].as_str() {
                    json!({"show": name})
                } else {
                    let mut talk: Talk = read(ctx)?;
                    let asked = talk.asked;
                    let from = payload["sender_path"].as_str();
                    let answers = |open: &mut Open| {
                        from.is_some() && open.cogent.as_deref() == from && said["number"] == asked
                    };
                    if talk.open.take_if(answers).is_none() {
                        continue;
                    }
                    keep(ctx, &talk)?;
                    match said["say"].as_str() {
                        Some(text) => json!({"say": text}),
                        None => json!({"trouble": said["trouble"].as_str().unwrap_or_default()}),
                    }
                }
            }
            _ => continue,
        };
        let args = json!({"target": "babybear", "text": shown.to_string()});
        act(ctx, &manifest, "page.render", args, event)?;
    }
    Ok(())
}
