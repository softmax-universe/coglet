//! Application-local, read-only mission projection. This is not ADR-0051 Work admission.
use coglet_fast_loop::{face_prose as prose, face_reply, goal_title};
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const CONFIG: &str = "/code/face/projection.json";
pub const SNAPSHOT: &str = "/data/face-projection.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    mission_source: String,
    router_source: String,
    speech_source: String,
    voice: Voice,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Voice {
    Off,
    Ptt,
    FullDuplex,
}

/// Router-selected user focus is separate from background reports. The producer
/// has no audience field, so guessing user intent from its free text is unsafe.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Focus {
    mission: String,
    intent: String,
    audience: String,
    #[serde(default)]
    feature_request: Option<String>,
    /// Application request identity; never an authority or Work envelope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    pub unit: String,
    pub phase: String,
}
/// Matches FSF-3's emitted mission report, not the frozen Work result envelope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntentReport {
    pub mission: String,
    pub intent: String,
    pub status: String,
    pub progress: Progress,
    pub question: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub concierge_acked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grounding: Option<crate::grounding::Grounding>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeatureUpdate {
    pub to: String,
    pub request: String,
    pub state: String,
    pub summary: String,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Projection {
    config: Option<Config>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    injections: std::collections::BTreeMap<String, String>,
    router_seq: Option<u64>,
    mission_seq: Option<u64>,
    focus: Option<Focus>,
    report: Option<IntentReport>,
    feature: Option<FeatureUpdate>,
    #[serde(default)]
    speech_seq: Option<u64>,
    #[serde(default)]
    utterance: Option<String>,
    #[serde(default)]
    revision: u64,
    #[serde(default)]
    muted: bool,
    #[serde(default)]
    active_speech: Option<String>,
    #[serde(default)]
    waiting: Option<SpeechReply>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SpeechReply {
    text: String,
    correlation: String,
    deadline: u64,
}
impl Projection {
    pub(crate) fn dead_sessions(&mut self, events: &[Event]) -> Vec<String> {
        let mut dead = Vec::new();
        for event in events {
            if event.kind != "action.outcome"
                || !self
                    .config
                    .as_ref()
                    .is_some_and(|c| c.speech_source == event.source)
            {
                continue;
            }
            let Some(id) = event.payload.get("id").and_then(|v| v.as_text()) else {
                continue;
            };
            if let Some(session) = self.injections.remove(id) {
                if event.payload.get("error").and_then(|v| v.as_text()) == Some("not_found")
                    || event
                        .payload
                        .get("error")
                        .and_then(|v| v.as_map())
                        .is_some_and(|m| {
                            m.iter().any(|(k, v)| {
                                k.as_text() == Some("code") && v.as_text() == Some("not_found")
                            })
                        })
                {
                    dead.push(session);
                }
            }
        }
        dead
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.config.is_none()
    }
}
fn bad() -> HostError {
    HostError::InvalidArgument
}
fn id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)
}
fn source(s: &str) -> bool {
    ["coglet:", "hub:", "surface:"]
        .iter()
        .any(|p| s.strip_prefix(p).is_some_and(|v| super::hex_id(v, 64)))
}
fn payload<T: serde::de::DeserializeOwned>(e: &Event) -> Option<T> {
    // serde's Event payload map preserves CBOR values as application JSON.
    serde_json::from_value(serde_json::to_value(&e.payload).ok()?).ok()
}
fn progress_text(p: &Progress) -> String {
    let pct = if p.total == 0 {
        "—".into()
    } else {
        format!("{}%", u128::from(p.done) * 100 / u128::from(p.total))
    };
    format!("{pct} · {}/{}", p.done, p.total)
}
fn reply(f: &Focus, r: &IntentReport) -> String {
    match r.status.as_str() {
        "needs_help" if r.grounding.is_some() => r
            .grounding
            .as_ref()
            .and_then(|g| g.question())
            .unwrap_or_default(),
        "needs_help" => r
            .question
            .as_deref()
            .and_then(|q| prose(q, 240))
            .unwrap_or_else(|| "What would you like me to do next?".into()),
        "done" => format!("Done: {}.", f.intent.trim_end_matches(['.', '?', '!'])),
        "failed" => format!(
            "I couldn't finish: {}. What should I try next?",
            f.intent.trim_end_matches(['.', '?', '!'])
        ),
        _ => format!(
            "Working on: {}.",
            f.intent.trim_end_matches(['.', '?', '!'])
        ),
    }
}
fn emit<H: Host>(
    ctx: &mut Context<'_, H>,
    own: &str,
    cap: &str,
    value: Value,
    corr: &str,
) -> Result<(), HostError> {
    let args = serde_json::from_value(value).map_err(|_| bad())?;
    super::emit_action(ctx, own, cap, args, corr)
}
fn render<H: Host>(
    ctx: &mut Context<'_, H>,
    own: &str,
    s: &Projection,
    corr: &str,
    chat: Option<String>,
) -> Result<(), HostError> {
    let r = s.report.as_ref();
    let status = r.map_or("idle", |r| r.status.as_str());
    let factory = s.feature.as_ref().map_or("idle", |f| f.state.as_str());
    let intent = s.focus.as_ref().map_or("", |f| f.intent.as_str());
    let hud = r.map_or_else(String::new, |r| {
        format!("{intent} ({})", progress_text(&r.progress))
    });
    // Fast is a routing summary, not a claim about physical lease/actuation.
    let fast = if s.focus.is_some() { "ready" } else { "idle" };
    let deck = json!({"strip":format!("Fast: {fast} | Slow: {status} | Factory: {factory}"),
        "inspectors":[
            {"id":"fast","title":"Fast","status":fast},
            {"id":"slow","title":"Slow","status":status,"intent":intent,
                "progress":r.map(|r| json!({"done":r.progress.done,"total":r.progress.total,
                    "unit":prose(&r.progress.unit,48).unwrap_or_else(|| "items".into()),
                    "phase":prose(&r.progress.phase,64).unwrap_or_else(|| "working".into())}))},
            {"id":"factory","title":"Factory","status":factory}],
        "chat":chat});
    let mut deck = deck;
    if let Some(g) = r.and_then(|r| r.grounding.as_ref()) {
        deck["grounding"] = serde_json::to_value(g).map_err(|_| bad())?;
    }
    let snapshot = json!({"hud":hud,"deck":deck});
    ctx.write_file(SNAPSHOT, &serde_json::to_vec(&snapshot).map_err(|_| bad())?)?;
    emit(ctx, own, "face.hud", json!({"text":hud}), corr)?;
    emit(ctx, own, "face.deck", deck, corr)?;
    if let Some(text) = chat {
        emit(ctx, own, "face.chat", json!({"text":text}), corr)?;
    }
    Ok(())
}

pub(crate) fn route<H: Host>(
    ctx: &mut Context<'_, H>,
    own: &str,
    s: &mut Projection,
    words: &mut super::words::Words,
    events: &[Event],
    mode: (bool, bool, Option<&str>),
) -> Result<(), HostError> {
    let (awake, room, live_session) = mode;
    let Some(raw) = ctx.read_file(CONFIG)? else {
        if s.config.is_some() {
            return Err(HostError::Conflict);
        }
        return Ok(());
    };
    if raw.len() > 2048 {
        return Err(HostError::ResourceExhausted);
    }
    let value: Value = serde_json::from_slice(&raw).map_err(|_| bad())?;
    if !value.is_object() {
        return Err(bad());
    }
    let c: Config = serde_json::from_value(value).map_err(|_| bad())?;
    if !source(&c.mission_source)
        || !source(&c.router_source)
        || c.mission_source == c.router_source
        || !super::valid_source(&c.speech_source)
    {
        return Err(bad());
    }
    if s.config.as_ref().is_some_and(|old| old != &c) {
        return Err(HostError::Conflict);
    }
    s.config = Some(c.clone());
    // Native stop/duck is independent of mission custody. Retain the input fence
    // until its matching final, and discard all unheard pending speech on barge.
    let mut interrupted = false;
    for e in events {
        let terminal = (e.kind == "action.outcome"
            && (e.source == c.speech_source || e.source == own)
            && matches!(
                e.payload.get("status").and_then(|v| v.as_text()),
                Some("succeeded" | "failed" | "cancelled" | "expired")
            ))
            || (e.kind == "runtime.action_rejected"
                && e.source == own
                && e.payload.get("accepted") == Some(&ciborium::Value::Bool(false)));
        if terminal && s.active_speech.as_deref() == e.payload.get("id").and_then(|v| v.as_text()) {
            s.active_speech = None;
        }
        if e.source != c.speech_source {
            continue;
        }
        if !matches!(
            e.kind.as_str(),
            "speech.start" | "speech.partial" | "speech.end" | "speech.barge_in"
        ) || s.speech_seq.is_some_and(|seq| e.seq <= seq)
        {
            continue;
        }
        s.speech_seq = Some(e.seq);
        if e.kind == "speech.start" {
            if let Some(u) = e
                .payload
                .get("utterance")
                .and_then(|v| v.as_text())
                .filter(|v| super::hex_id(v, 32))
            {
                s.utterance = Some(u.into());
                s.revision = 0;
                s.muted = true;
                interrupted = true;
            }
        } else if e.kind == "speech.barge_in" {
            s.muted = true;
            interrupted = true;
        } else if s.utterance.as_deref() == e.payload.get("utterance").and_then(|v| v.as_text())
            && let Ok(rev) = super::revision(&e.payload)
            && rev > s.revision
        {
            s.revision = rev;
            if e.kind == "speech.end" {
                s.muted = false;
            }
        }
    }
    if interrupted || s.muted || !awake {
        s.waiting = None;
    }
    let mut spoken = None;
    for e in events {
        let router = e.source == c.router_source
            && (e.kind != super::SAY_KIND || super::router_source(&e.source))
            && matches!(
                e.kind.as_str(),
                "face.focus" | "feature.update" | super::SAY_KIND | "face.human_turn"
            );
        let mission = e.source == c.mission_source && e.kind == "intent.report";
        if !router && !mission {
            continue;
        }
        let seq = if router {
            &mut s.router_seq
        } else {
            &mut s.mission_seq
        };
        if seq.is_some_and(|n| e.seq <= n) {
            continue;
        }
        *seq = Some(e.seq);
        let mut chat = None;
        match e.kind.as_str() {
            "face.human_turn" => {
                words.human_replied();
            }
            super::SAY_KIND => {
                let payload = serde_json::to_value(&e.payload).map_err(|_| bad())?;
                let Some((text, keep)) = super::words::reply(&payload) else {
                    continue;
                };
                let text = if room {
                    (text.len() <= super::MAX_TEXT_BYTES && !text.trim().is_empty())
                        .then(|| super::room::egress(text, 0))
                        .flatten()
                        .and_then(|safe| {
                            if safe.starts_with('/') {
                                (safe.len() <= 512).then_some(safe)
                            } else {
                                face_reply(&safe)
                            }
                        })
                } else {
                    face_reply(text)
                };
                let Some(text) = text else {
                    continue;
                };
                super::record_keep(ctx, keep)?;
                chat = Some(text);
            }
            "face.focus" => {
                let Some(mut f) = payload::<Focus>(e) else {
                    continue;
                };
                if f.audience != "user"
                    || !id(&f.mission)
                    || f.feature_request.as_ref().is_some_and(|v| !id(v))
                    || f.request.as_ref().is_some_and(|v| !super::hex_id(v, 32))
                {
                    continue;
                }
                // The application handoff may carry private concierge markers.
                let title = goal_title(&f.intent);
                let Some(intent) = prose(&title, 96) else {
                    continue;
                };
                f.intent = intent;
                if s.focus.as_ref() == Some(&f) {
                    continue;
                }
                s.focus = Some(f);
                // Focus changes never re-use a different mission's counters.
                s.report = None;
                s.feature = None;
                s.waiting = None;
                spoken = None;
            }
            "intent.report" => {
                let Some(mut r) = payload::<IntentReport>(e) else {
                    continue;
                };
                let Some(f) = s.focus.as_ref().filter(|f| f.mission == r.mission) else {
                    continue;
                };
                if !matches!(
                    r.status.as_str(),
                    "working" | "done" | "failed" | "needs_help"
                ) || r.progress.done > r.progress.total
                    || r.intent.len() > 4096
                    || r.progress.unit.len() > 128
                    || r.progress.phase.len() > 128
                {
                    continue;
                }
                // The optional application gate is read-only and scoped to the
                // router-pinned mission/request, never free speech or Work IDs.
                let previous = s.report.as_ref().and_then(|r| r.grounding.as_ref());
                if let Some(g) = &r.grounding {
                    if !g.valid()
                        || f.request.as_deref() != Some(g.request())
                        || !g.follows(previous)
                    {
                        continue;
                    }
                    // Producer prose is never a question on the grounded path.
                    r.question = g.question();
                    if r.question.is_some() {
                        r.status = "needs_help".into();
                    } else if r.status == "needs_help" {
                        continue;
                    }
                } else if f.request.is_some() {
                    // A legacy/fixed-schema report cannot replace a typed request.
                    continue;
                }
                // Only the pinned user-facing focus label may reach surfaces.
                r.intent = f.intent.clone();
                if r.grounding.is_none() {
                    r.question = r.question.as_deref().and_then(|q| prose(q, 240));
                }
                // Acknowledgement is a delivery hint, not mission state.
                let acked = std::mem::take(&mut r.concierge_acked);
                if s.report.as_ref() == Some(&r) {
                    continue;
                }
                let changed = s
                    .report
                    .as_ref()
                    .is_none_or(|old| old.status != r.status || old.question != r.question);
                if changed && !(acked && r.status == "working") {
                    chat = Some(reply(f, &r));
                }
                s.report = Some(r);
            }
            "feature.update" => {
                let Some(mut f) = payload::<FeatureUpdate>(e) else {
                    continue;
                };
                if f.to != own
                    || !id(&f.request)
                    || !matches!(
                        f.state.as_str(),
                        "received" | "building" | "shipped" | "failed"
                    )
                {
                    continue;
                }
                f.summary = prose(&f.summary, 240).unwrap_or_else(|| {
                    match f.state.as_str() {
                        "shipped" => "The new ability is ready.",
                        "failed" => "I couldn't add that ability.",
                        _ => "I'm preparing that ability.",
                    }
                    .into()
                });
                if s.feature.as_ref() == Some(&f) {
                    continue;
                }
                // Background Factory state is visible only as a loop status;
                // it cannot replace the HUD or become unsolicited chat/voice.
                if s.focus.as_ref().and_then(|v| v.feature_request.as_deref()) == Some(&f.request) {
                    chat = Some(f.summary.clone());
                }
                s.feature = Some(f);
            }
            _ => unreachable!(),
        }
        // The bound applies to all unsolicited chat, including mission and
        // feature summaries. Status/HUD rendering continues when chat is capped.
        if !awake || (chat.is_some() && !words.say()) {
            chat = None;
        }
        if let Some(session) = live_session
            .filter(|_| awake && matches!(e.kind.as_str(), "intent.report" | "feature.update"))
        {
            let summary = chat.clone().or_else(|| {
                s.report
                    .as_ref()
                    .filter(|_| e.kind == "intent.report")
                    .map(|r| {
                        format!(
                            "{}: {} ({})",
                            r.intent,
                            r.status,
                            progress_text(&r.progress)
                        )
                    })
            });
            if let Some(summary) = summary {
                if s.injections.len() < 16 {
                    let event_id = ctx.next_id()?;
                    let action_id = ctx.next_id()?;
                    let args = serde_json::from_value(json!({"session":session, "event_id":event_id,
                        "urgency": if chat.is_some() { "when_idle" } else { "passive" },
                        "summary":summary, "source_kind":if e.kind == "intent.report" { "intent_report" } else { "feature_update" }})).map_err(|_| bad())?;
                    ctx.emit(&coglet_guest_rust::Action {
                        id: action_id.clone(),
                        coglet: own.into(),
                        capability: "interaction.inject_context".into(),
                        args,
                        deadline: ctx.logical_time.checked_add(30_000_000).ok_or_else(bad)?,
                        correlation_id: e.correlation_id.clone(),
                    })?;
                    s.injections.insert(action_id, session.into());
                }
            }
        }
        if let Some(text) = &chat {
            spoken = Some(SpeechReply {
                text: text.clone(),
                correlation: e.correlation_id.clone(),
                deadline: ctx.logical_time.checked_add(30_000_000).ok_or_else(bad)?,
            });
        }
        render(ctx, own, s, &e.correlation_id, chat)?;
    }
    // Coalesce a batch to the latest reply, and never open a second stream until
    // the previous action's terminal outcome (not mere synthesis/admission).
    if live_session.is_some() {
        s.waiting = None;
    }
    if live_session.is_none() && c.voice != Voice::Off && !s.muted && !interrupted && awake {
        if spoken.is_some() {
            s.waiting = spoken;
        }
        if s.active_speech.is_none()
            && let Some(reply) = s.waiting.take().filter(|r| ctx.logical_time < r.deadline)
        {
            let id = ctx.next_id()?;
            let stream = ctx.next_id()?;
            let args = serde_json::from_value(
                json!({"stream":stream,"chunk":0,"text":reply.text,"final":true}),
            )
            .map_err(|_| bad())?;
            ctx.emit(&coglet_guest_rust::Action {
                id: id.clone(),
                coglet: own.into(),
                capability: "speech.speak_chunk".into(),
                args,
                deadline: reply.deadline,
                correlation_id: reply.correlation,
            })?;
            s.active_speech = Some(id);
        }
    }
    Ok(())
}
