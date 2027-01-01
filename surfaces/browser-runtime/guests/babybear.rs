//! Babybear on a page. The person talks to it with `page.submit`. A cogent answers,
//! if the page names one, and else a model through the `chat` adapter of Cogora. The
//! coglet says with `page.render` what the page should do:
//!
//! - `{"show": NAME}` shows an expression. A poke when clicked, and whatever
//!   another coglet asks for with a `{"line": NAME}` message, as page-chat sends.
//! - `{"say": TEXT, "do": [ACTION, ...]}` is the answer, and what to do on the page.
//!   `{"trouble": TEXT}` says why there is none. `news_tail` says how long the news at
//!   the end of `say` is, which the page tells later if somebody has the word.
//! - `{"tools": [{"id", "name", "args"}]}` are page tools that the cogent wants run before it
//!   answers, for a page that submits `"tools": true` with its questions. The page submits
//!   `{"tool_result": {"results": [{"id", "result"}]}}`, which asks nothing new.
//! - `{"chrome_task": {"id": ID, "task": TEXT}}` is what the cogent wants done in Chrome,
//!   if the question held `chrome`. The page submits `chrome_task_result` when it is over,
//!   to this Babybear or one launched later. That is a question too, and only the newest
//!   question gets its answer.
//! - `{"news": TEXT}` is what the cogent tells without a question, such as what a helper of
//!   it wrote late.
//! - `{"place": TEXT}` is what the cogent keeps for the page, once the page asked for it.
//! - `{"app_ask": {"id": N, "from": PATH, "text": TEXT, "voice": BOOL}}` is a question for this app from the
//!   person's cogent. The page submits `{"app_answer": {"id": N, "say": TEXT}}`. Without
//!   `text` it only asks whether the page answers such questions, and `say` is left out.
//!
//! A picture is more than one submit takes, so its base64 comes first, in pieces:
//! `{"image_part": {"at": N, "data": TEXT}}`, where `at` counts from 0. The question then
//! holds `"image": {"type": MIME}`. Only a cogent looks at pictures, see `cogent.rs`, and
//! the answer to such a question has `"saw": true`. A page takes an answer without it to be
//! from a coglet that did not see the picture, unless it has `"late": true`: that one is to
//! an earlier question, as a form's can be. The pieces are dropped with the question.
//!
//! `cogent.rs` says what it exchanges with a cogent.
use crate::talk::{
    MAX_IMAGE, NOT_A_PICTURE, Past, Turn, answer, ask_model, cut, data_url, keep, split,
};
use crate::{act, inbox, manifest};
#[cfg(not(feature = "audit_observer"))]
use coglet_guest_rust::coglet;
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Exchanges the model is reminded of.
const HISTORY: usize = 8;
/// The most bytes of JSON for the page. The runtime takes 16 KiB for a text.
const MAX_SHOWN: usize = crate::talk::MAX_SHOWN;
/// Of these, what the words get at least if there is also a lot to do.
const MIN_SAY: usize = 1_000;
/// The pieces of the picture for the next question: their number, a newline, their text.
const PICTURE: &str = "/data/picture";
const NEEDS_COGENT: &str = "I can look at pictures only with my Cogent, so I did not see yours.";
/// The most bytes of news. Escaped as JSON they still fit for the page.
const MAX_NEWS: usize = 2_500;
const INSTRUCTIONS: &str = "You are Babybear, a warm, concise spoken desktop companion. Speak naturally and helpfully. You run in a browser tab now, because the Softmax app is not running on this computer. You cannot see the screen or act on the computer from here; if the user asks for that, say that the Softmax app for Mac can. Give a concise grounded result.";

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Talk {
    /// Page-only exchanges; a reachable cogent keeps its own conversation.
    past: Past,
    /// Questions so far.
    pub(crate) asked: u64,
    /// The answer to an older question is ignored.
    pub(crate) open: Option<Open>,
    /// The cogent that was asked what it keeps for the page.
    #[serde(default)]
    recalls: Option<String>,
    /// The cogent that was asked last, which may send news.
    #[serde(default)]
    news_from: Option<String>,
    /// Cogent currently asking for structured form details (not ordinary chat).
    #[serde(default)]
    details_from: Option<(String, u64)>,
    /// Cogent last asked with an explicit `chrome.form`.
    #[serde(default)]
    form_from: Option<String>,
    /// Form answers already shown, the latest last.
    #[serde(default)]
    form_deliveries: Vec<String>,
    /// Questions from a cogent that the page has not answered: their id and its path.
    #[serde(default)]
    app_asks: Vec<(u64, String)>,
    /// The page already explained that its answer has no Cogent memory.
    #[serde(default)]
    away_told: bool,
}

/// The question that waits for an answer.
#[derive(Deserialize, Serialize)]
pub(crate) struct Open {
    #[serde(default)]
    pub(crate) number: Option<u64>,
    /// Of the action that asked.
    id: String,
    said: String,
    /// The path of the cogent that was asked.
    cogent: Option<String>,
    /// Whether the page can do tasks in Chrome.
    #[serde(default)]
    chrome: bool,
    /// Only an ordinary page question may go to the fallback. Never private details,
    /// pictures, Chrome context or task results. Old saved questions have none.
    #[serde(default)]
    fallback: Option<Turn>,
    #[serde(default)]
    without_cogent: bool,
}

/// A piece of a picture.
#[derive(Deserialize)]
struct Part {
    at: u32,
    data: String,
}

/// What the page submits as JSON.
#[derive(Deserialize)]
struct Submitted {
    #[serde(flatten)]
    turn: Turn,
    cogent: Option<String>,
    /// For the cogent, see `cogent.rs`: with the question, or in place of one.
    chrome: Option<Value>,
    chrome_task_result: Option<Value>,
    /// What the page tools returned, for the question that is open.
    tool_result: Option<Value>,
    /// What the page answers to `app_ask`: `{"id": N, "say": TEXT}`. Asks nothing.
    app_answer: Option<Value>,
    /// Also for the cogent. Such a submit asks nothing.
    keep: Option<String>,
    #[serde(default)]
    recall: bool,
    /// Asks nothing either.
    image_part: Option<Part>,
    /// Whether the page shows `news`. Not every page that runs this coglet does.
    #[serde(default)]
    news: bool,
}

#[cfg_attr(not(feature = "audit_observer"), coglet)]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let manifest = manifest(ctx)?;
    let mut inbox_read = false;
    for event in events {
        let payload = serde_json::to_value(&event.payload).unwrap_or_default();
        if crate::face_audit::heard(ctx, &manifest, event)? {
            continue;
        }
        let shown = match event.kind.as_str() {
            "page.click" if payload["target"] == "babybear" => json!({"show": "poke"}),
            "page.submit" if payload["target"] == "babybear" => {
                let text = payload["text"].as_str().unwrap_or_default();
                let Ok(submitted) = serde_json::from_str::<Submitted>(text) else {
                    // The newest question, though unreadable: an answer to the one
                    // before it would be taken for its answer.
                    let mut talk: Talk = read(ctx)?;
                    talk.asked = talk
                        .asked
                        .checked_add(1)
                        .ok_or(HostError::InvalidArgument)?;
                    talk.open = None;
                    keep(ctx, &talk)?;
                    let shown = json!({"trouble": "I could not read that. Please ask again."});
                    render(ctx, &manifest, shown, event)?;
                    continue;
                };
                let Submitted {
                    mut turn,
                    cogent,
                    chrome,
                    chrome_task_result,
                    keep: kept,
                    recall,
                    image_part,
                    app_answer,
                    news,
                    tool_result,
                } = submitted;
                if let Some(results) = tool_result {
                    let talk: Talk = read(ctx)?;
                    if let Some(open) = &talk.open
                        && let Some(path) = &open.cogent
                        && cogent.as_ref() == Some(path)
                    {
                        let number = open.number.unwrap_or(talk.asked);
                        let body = json!({"tool_result": results, "number": number});
                        let args = json!({"target_path": path, "kind": "cogent.ask",
                            "correlation_id": "", "payload_json": body.to_string()});
                        act(ctx, &manifest, "router.send", args, event)?;
                    }
                    continue;
                }
                if let Some(said) = app_answer {
                    let mut talk: Talk = read(ctx)?;
                    let id = said["id"].as_u64();
                    let Some(at) = talk.app_asks.iter().position(|(n, _)| Some(*n) == id) else {
                        continue;
                    };
                    let (_, to) = talk.app_asks.remove(at);
                    keep(ctx, &talk)?;
                    let args = json!({"target_path": to, "kind": "app.answer", "correlation_id": "",
                        "payload_json": json!({"app_answer": said}).to_string()});
                    act(ctx, &manifest, "router.send", args, event)?;
                    continue;
                }
                if let Some(part) = image_part {
                    collect(ctx, part)?;
                    continue;
                }
                if let (Some(path), true) = (&cogent, recall || kept.is_some()) {
                    let place = match kept {
                        Some(text) => json!({"keep": text}),
                        None => json!({"recall": true}),
                    };
                    let args = json!({"target_path": path, "kind": "cogent.place",
                        "correlation_id": "", "payload_json": place.to_string()});
                    act(ctx, &manifest, "router.send", args, event)?;
                    if recall {
                        let mut talk: Talk = read(ctx)?;
                        talk.recalls = cogent;
                        keep(ctx, &talk)?;
                    }
                    continue;
                }
                // Classify before cut(): even after a form closes or its wait expires,
                // truncation must not turn private details into a pictured model question.
                let waiting: Talk = read(ctx)?;
                let had_form = cogent.as_ref().is_some_and(|path| {
                    waiting.form_from.as_ref() == Some(path)
                        || waiting
                            .details_from
                            .as_ref()
                            .is_some_and(|(from, _)| from == path)
                });
                let pictured_details = turn.image.is_some()
                    && chrome_task_result.is_none()
                    && had_form
                    && crate::talk::detail_answer(&turn.text);
                let details = cogent.is_some()
                    && waiting.details_from.as_ref().is_some_and(|(from, until)| {
                        Some(from) == cogent.as_ref() && ctx.logical_time < *until
                    })
                    && !turn.seen
                    && crate::talk::detail_answer(&turn.text);
                if pictured_details || (details && turn.text.len() > crate::talk::MAX_DETAILS) {
                    let why = if pictured_details {
                        collected(ctx)?;
                        "Please send form details without a picture. Nothing was sent."
                    } else {
                        "Those details must fit within 8 KiB. Nothing was sent."
                    };
                    let mut talk: Talk = read(ctx)?;
                    talk.asked = talk
                        .asked
                        .checked_add(1)
                        .ok_or(HostError::InvalidArgument)?;
                    talk.open = None;
                    keep(ctx, &talk)?;
                    render(ctx, &manifest, json!({"trouble": why}), event)?;
                    continue;
                }
                // Decide on the original text, before cut() could hide a private marker.
                let can_fallback = turn.avatar.is_none()
                    && !crate::talk::detail_answer(&turn.text)
                    && turn.image.is_none()
                    && chrome.is_none()
                    && chrome_task_result.is_none();
                turn.text = if details {
                    turn.text.trim()
                } else {
                    cut(turn.text.trim())
                }
                .to_owned();
                if chrome_task_result.is_some() && cogent.is_none() {
                    continue;
                }
                let picture = turn.image.is_some() && chrome_task_result.is_none();
                if turn.text.is_empty() && chrome_task_result.is_none() && !picture {
                    continue;
                }
                if picture {
                    let data = collected(ctx)?;
                    if let Some(image) = &mut turn.image
                        && image.is_object()
                    {
                        image["data"] = data.into();
                    }
                    let why = match &cogent {
                        None => Some(NEEDS_COGENT),
                        Some(_) => (turn.image.as_ref().and_then(data_url))
                            .is_none()
                            .then_some(NOT_A_PICTURE),
                    };
                    if let Some(why) = why {
                        // The newest question, so no older answer stands for it.
                        let mut talk: Talk = read(ctx)?;
                        talk.asked = talk
                            .asked
                            .checked_add(1)
                            .ok_or(HostError::InvalidArgument)?;
                        talk.open = None;
                        keep(ctx, &talk)?;
                        render(ctx, &manifest, json!({"trouble": why}), event)?;
                        continue;
                    }
                }
                // Even an older cogent must not turn pictured words into a Chrome task.
                let chrome = chrome.filter(|_| !picture);
                let tasks = chrome.as_ref().is_some_and(|it| it["tasks"] == true);
                let mut talk: Talk = read(ctx)?;
                talk.asked = talk
                    .asked
                    .checked_add(1)
                    .ok_or(HostError::InvalidArgument)?;
                if tasks && chrome.as_ref().is_some_and(|it| it["form"].is_object()) {
                    talk.form_from.clone_from(&cogent);
                }
                let fallback = (cogent.is_some() && can_fallback).then(|| Turn {
                    text: turn.text.clone(),
                    voice: turn.voice,
                    time: turn.time.clone(),
                    page: turn.page.clone(),
                    seen: turn.seen,
                    tools: false,
                    image: None,
                    avatar: None,
                });
                let id = match &cogent {
                    Some(path) => {
                        let mut ask = json!({"number": talk.asked});
                        if let Some(done) = chrome_task_result {
                            ask["chrome_task_result"] = done;
                        } else {
                            ask["ask"] = json!(turn);
                            if news {
                                ask["ask"]["news"] = json!(true);
                            }
                            if let Some(chrome) = chrome {
                                ask["ask"]["chrome"] = chrome;
                            }
                        }
                        let args = json!({"target_path": path, "kind": "cogent.ask",
                            "correlation_id": "", "payload_json": ask.to_string()});
                        act(ctx, &manifest, "router.send", args, event)?
                    }
                    None => ask_model(ctx, &manifest, INSTRUCTIONS, &talk.past, &turn, event)?,
                };
                talk.news_from.clone_from(&cogent);
                // A cogent's answer is not paired with the words here, so details are not kept.
                let private = cogent.is_some() && crate::talk::detail_answer(&turn.text);
                talk.open = Some(Open {
                    number: Some(talk.asked),
                    id,
                    said: if private { String::new() } else { turn.text },
                    cogent,
                    chrome: tasks,
                    fallback,
                    without_cogent: false,
                });
                keep(ctx, &talk)?;
                json!({"show": "thinking"})
            }
            // The first one finds all that is new.
            "runtime.inbox" if !inbox_read => {
                inbox_read = true;
                let mut talk: Talk = read(ctx)?;
                let mut wanted: Vec<_> = talk.open.iter().map(|open| open.id.clone()).collect();
                wanted.extend(crate::face_audit::waiting(ctx)?);
                let mut outcome = Value::Null;
                for found in inbox::news(ctx, &wanted)? {
                    if !crate::face_audit::settled(ctx, &manifest, &found, event)? {
                        outcome = found;
                    }
                }
                // That a cogent got the question is not its answer.
                let Some(open) = talk.open.take_if(|open| {
                    outcome["id"] == *open.id
                        && (open.cogent.is_none() || outcome["status"] == "failed")
                }) else {
                    continue;
                };
                // Only a definite refusal/non-delivery may start a second answer.
                // A timeout/disconnect can have delivered: leave it uncertain, not acted twice.
                if open.cogent.is_some()
                    && definite_failure(&outcome)
                    && let Some(turn) = open.fallback
                {
                    let instructions = format!(
                        "{INSTRUCTIONS} The linked Cogent is unreachable. You have no access to its memory, stores, private details, pictures or Chrome tasks. Help only with this conversation and the listed page actions. Never pretend to remember or claim to have done anything for the Cogent; tasks outside this page need it."
                    );
                    let id = ask_model(ctx, &manifest, &instructions, &talk.past, &turn, event)?;
                    talk.open = Some(Open {
                        number: open.number,
                        id,
                        said: open.said,
                        cogent: None,
                        chrome: false,
                        fallback: None,
                        without_cogent: true,
                    });
                    let shown = json!({"show": "thinking"});
                    keep(ctx, &talk)?;
                    render(ctx, &manifest, shown, event)?;
                    continue;
                }
                let mut shown = match answer(&outcome) {
                    _ if open.cogent.is_some()
                        && outcome["error"]["code"] != "resource_exhausted" =>
                    {
                        json!({"trouble": "I cannot reach your Cogent. Pictures, private details and Chrome tasks need it. You can still use the page controls, or ask a page question again."})
                    }
                    Ok(text) => {
                        talk.past.push((open.said, cut(&text).to_owned()));
                        let old = talk.past.len().saturating_sub(HISTORY);
                        talk.past.drain(..old);
                        let (say, done) = split(&text);
                        json!({"say": say, "do": done})
                    }
                    Err(why) if open.without_cogent => {
                        json!({"trouble": format!("{why} You can still use the page controls and suggestion buttons.")})
                    }
                    Err(why) => json!({"trouble": why}),
                };
                if open.without_cogent && !talk.away_told {
                    talk.away_told = true;
                    let key = if shown["say"].is_string() {
                        "say"
                    } else {
                        "trouble"
                    };
                    shown[key] = format!(
                        "Your Cogent is away; I am answering without its memory. {}",
                        shown[key].as_str().unwrap_or_default()
                    )
                    .into();
                }
                keep(ctx, &talk)?;
                shown
            }
            "router.message" => {
                let json = payload["payload_json"].as_str().unwrap_or_default();
                let said: Value = serde_json::from_str(json).unwrap_or_default();
                // A question for this app, which only its page can answer.
                if payload["kind"] == "app.ask" {
                    let from = payload["sender_path"].as_str().unwrap_or_default();
                    let Some(id) = said["app_ask"]["id"].as_u64().filter(|_| !from.is_empty())
                    else {
                        continue;
                    };
                    let mut talk: Talk = read(ctx)?;
                    talk.app_asks.push((id, from.to_owned()));
                    let old = talk.app_asks.len().saturating_sub(HISTORY);
                    talk.app_asks.drain(..old);
                    keep(ctx, &talk)?;
                    let mut ask = json!({"id": id, "from": from});
                    if let Some(text) = said["app_ask"]["text"].as_str() {
                        ask["text"] = json!(cut(text));
                        ask["voice"] = json!(said["app_ask"]["voice"] == true);
                    }
                    json!({"app_ask": ask})
                } else if let Some(name) = said["line"].as_str() {
                    json!({"show": name})
                } else if let Some(place) = said["place"].as_str() {
                    let mut talk: Talk = read(ctx)?;
                    let from = payload["sender_path"].as_str();
                    if from.is_none() || talk.recalls.as_deref() != from {
                        continue;
                    }
                    talk.recalls = None;
                    keep(ctx, &talk)?;
                    json!({"place": place})
                } else if let Some(news) = said["news"].as_str() {
                    let talk: Talk = read(ctx)?;
                    let from = payload["sender_path"].as_str();
                    if from.is_none() || talk.news_from.as_deref() != from {
                        continue;
                    }
                    json!({"news": crate::talk::start(news, MAX_NEWS)})
                } else {
                    let mut talk: Talk = read(ctx)?;
                    let asked = talk.asked;
                    let from = payload["sender_path"].as_str();
                    let answers = |open: &mut Open| {
                        from.is_some()
                            && open.cogent.as_deref() == from
                            && said["number"] == open.number.unwrap_or(asked)
                    };
                    // Superseding a question must not discard helper news already on
                    // its way. Show only the news, never the stale answer or its actions,
                    // and leave the newest question open. The cogent budgets whole items
                    // against this same render shape before adding `helper_news`.
                    if from.is_some()
                        && talk.news_from.as_deref() == from
                        && !talk
                            .open
                            .as_ref()
                            .is_some_and(|open| said["number"] == open.number.unwrap_or(asked))
                        && said["number"].as_u64().is_some_and(|n| n < asked)
                        && let Some(news) = said["helper_news"].as_str()
                    {
                        let shown = json!({"news": news});
                        if shown.to_string().len() <= MAX_SHOWN {
                            render(ctx, &manifest, shown, event)?;
                        }
                        continue;
                    }
                    // Not an answer yet: the question stays open.
                    if said["tools"].is_array() {
                        if talk.open.as_mut().is_some_and(answers) {
                            let shown = json!({"tools": said["tools"]});
                            render(ctx, &manifest, shown, event)?;
                        }
                        continue;
                    }
                    let delivery = said["form_details_delivery"].as_str().map(str::to_owned);
                    if delivery
                        .as_ref()
                        .is_some_and(|id| talk.form_deliveries.contains(id))
                    {
                        continue;
                    }
                    let open = talk.open.take_if(answers);
                    let waits = said["form_details_waiting"].as_bool();
                    // One that answers no open question says nothing about a picture in it.
                    let late = open.is_none();
                    // A form's answer comes once, also after later questions, which stay open.
                    let chrome = match open {
                        Some(open) => open.chrome,
                        None if said.get("form_details_waiting").is_some()
                            && delivery.is_some()
                            && from.is_some()
                            && talk.form_from.as_deref() == from =>
                        {
                            true
                        }
                        None => continue,
                    };
                    talk.form_deliveries.extend(delivery);
                    let old = talk.form_deliveries.len().saturating_sub(16);
                    talk.form_deliveries.drain(..old);
                    // Other answers leave it: the form waits through unrelated questions.
                    match waits {
                        Some(true) => {
                            let until = ctx.logical_time.saturating_add(300_000_000);
                            talk.details_from = from.map(|path| (path.into(), until));
                        }
                        Some(false) => talk.details_from = None,
                        None => {}
                    }
                    keep(ctx, &talk)?;
                    match said["say"].as_str() {
                        Some(text) => {
                            let mut shown = json!({"say": text, "do": said["do"]});
                            if !late && said["avatar"].is_object() {
                                shown["avatar"] = said["avatar"].clone();
                            }
                            if late {
                                shown["late"] = true.into();
                            } else if said["saw"] == true {
                                shown["saw"] = true.into();
                            }
                            if let Some(news) = said["helper_news"].as_str()
                                && text.ends_with(news)
                            {
                                shown["news_tail"] = news.encode_utf16().count().into();
                            }
                            shown
                        }
                        None if chrome && said["chrome_task"].is_object() => {
                            json!({"chrome_task": said["chrome_task"]})
                        }
                        None => {
                            let why = said["trouble"].as_str();
                            let why = why.unwrap_or("I got an answer that I cannot use.");
                            let mut shown = json!({"trouble": why});
                            if late {
                                shown["late"] = true.into();
                            }
                            shown
                        }
                    }
                }
            }
            _ => continue,
        };
        render(ctx, &manifest, shown, event)?;
    }
    Ok(())
}

/// The router's hosted outcome distinguishes a known non-delivery from unknown effects.
/// Do not guess from a human-readable error message or treat an absent hint as safe.
fn definite_failure(outcome: &Value) -> bool {
    if outcome["error"]["details"]["effect"] == "unknown" {
        return false;
    }
    match outcome["error"]["code"].as_str() {
        Some("unavailable") => outcome["error"]["retryable"] == true,
        Some("not_found" | "permission_denied" | "invalid_argument") => true,
        _ => false,
    }
}

/// Keeps a piece of a picture. One that does not follow the last, or makes it too long, drops
/// it all, and then the question finds no picture.
fn collect<H: Host>(ctx: &mut Context<'_, H>, part: Part) -> Result<(), HostError> {
    let file = ctx.read_file(PICTURE)?.unwrap_or_default();
    let file = String::from_utf8(file).unwrap_or_default();
    let (count, mut data) = match file.split_once('\n') {
        Some((count, data)) if part.at > 0 => (count.parse().unwrap_or(0), data.to_owned()),
        _ => (0u32, String::new()),
    };
    let follows = part.at == count && data.len() + part.data.len() <= MAX_IMAGE;
    let kept = if follows {
        data.push_str(&part.data);
        format!("{}\n{data}", count + 1)
    } else {
        String::new()
    };
    ctx.write_file(PICTURE, kept.as_bytes())
}

/// The picture's base64, which is then gone.
fn collected<H: Host>(ctx: &mut Context<'_, H>) -> Result<String, HostError> {
    let file = ctx.read_file(PICTURE)?.unwrap_or_default();
    ctx.write_file(PICTURE, b"")?;
    let file = String::from_utf8(file).unwrap_or_default();
    Ok(file
        .split_once('\n')
        .map(|(_, data)| data.to_owned())
        .unwrap_or_default())
}

fn render<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    shown: Value,
    event: &Event,
) -> Result<(), HostError> {
    let args = json!({"target": "babybear", "text": fit(shown)});
    act(ctx, manifest, "page.render", args, event)?;
    Ok(())
}

/// `shown` as JSON that the page can take. The words give way first, down to `MIN_SAY`,
/// then what comes last of what to do. A task is not done by halves.
fn fit(mut shown: Value) -> String {
    loop {
        let json = shown.to_string();
        let Some(over) = json.len().checked_sub(MAX_SHOWN).filter(|over| *over > 0) else {
            return json;
        };
        let say = shown["say"].as_str().unwrap_or_default();
        let takes = json!(say).to_string().len() - 2;
        if takes > MIN_SAY {
            let mut room = takes.saturating_sub(over).max(MIN_SAY) - "…".len();
            let fits = |c: &char| {
                let takes = match c {
                    '"' | '\\' | '\n' | '\r' | '\t' => 2,
                    '\0'..' ' => 6,
                    c => c.len_utf8(),
                };
                let left = room.checked_sub(takes);
                room = left.unwrap_or_default();
                left.is_some()
            };
            let start: String = say.chars().take_while(fits).collect();
            shown["say"] = (start + "…").into();
        } else if shown["do"].as_array_mut().and_then(Vec::pop).is_none() {
            shown = json!({"trouble": "That was too long for me to pass on. Please ask for less at once."});
        }
    }
}

/// Request numbers must never reset on damaged face conversation state.
pub(crate) fn read<H: Host>(ctx: &mut Context<'_, H>) -> Result<Talk, HostError> {
    match ctx.read_file("/data/talk.json")? {
        None => Ok(Talk::default()),
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| HostError::InvalidArgument),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_too_long_for_the_page_is_cut_where_it_does_least_harm() {
        let short = json!({"say": "Hi", "do": ["hop"]});
        assert_eq!(fit(short.clone()), short.to_string());
        let long = fit(json!({"say": "\"é\n".repeat(9000), "do": ["hop"]}));
        let read: Value = serde_json::from_str(&long).unwrap();
        assert!((MAX_SHOWN - 2..=MAX_SHOWN).contains(&long.len()));
        assert_eq!(read["do"], json!(["hop"]));
        let many = fit(json!({"say": "Hi", "do": vec!["x".repeat(4096); 16]}));
        let read: Value = serde_json::from_str(&many).unwrap();
        assert_eq!(read["do"].as_array().unwrap().len(), 3);
        let both = fit(json!({"say": "é".repeat(5000), "do": vec!["x".repeat(4096); 16]}));
        let read: Value = serde_json::from_str(&both).unwrap();
        assert!(read["say"].as_str().unwrap().ends_with("é…"));
        assert!((MIN_SAY - 1..=MIN_SAY).contains(&read["say"].as_str().unwrap().len()));
        assert_eq!(read["do"].as_array().unwrap().len(), 3);
        let task = json!({"chrome_task": {"id": "1", "task": "é".repeat(8000)}});
        assert!(fit(task).contains("trouble"));
    }
}
