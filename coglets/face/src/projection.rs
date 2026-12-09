//! Application-local, read-only mission projection. This is not ADR-0051 Work admission.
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
    router_seq: Option<u64>,
    mission_seq: Option<u64>,
    focus: Option<Focus>,
    report: Option<IntentReport>,
    feature: Option<FeatureUpdate>,
}
impl Projection {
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
/// No raw operation tokens, paths, markup or multi-line control text. Unsafe
/// producer prose gets a natural fallback, never a partially leaked tool name.
fn prose(s: &str, max: usize) -> Option<String> {
    if s.len() > 4096 || s.chars().any(|c| c.is_control() && !c.is_whitespace()) {
        return None;
    }
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty()
        || line.contains(['_', '`', '/', '\\', '{', '}', '<', '>'])
        || line.split_whitespace().any(|word| {
            let word = word.trim_matches(|c: char| !c.is_alphanumeric());
            word.contains(':')
                || word.as_bytes().windows(3).any(|w| {
                    w[0].is_ascii_alphabetic() && w[1] == b'.' && w[2].is_ascii_alphabetic()
                })
        })
    {
        return None;
    }
    Some(line.chars().take(max).collect())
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
    interrupted: bool,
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
    let snapshot = json!({"hud":hud,"deck":deck});
    ctx.write_file(SNAPSHOT, &serde_json::to_vec(&snapshot).map_err(|_| bad())?)?;
    emit(ctx, own, "face.hud", json!({"text":hud}), corr)?;
    emit(ctx, own, "face.deck", deck, corr)?;
    if let Some(text) = chat {
        emit(ctx, own, "face.chat", json!({"text":text}), corr)?;
        if !interrupted && s.config.as_ref().is_some_and(|c| c.voice != Voice::Off) {
            let stream = ctx.next_id()?;
            emit(
                ctx,
                own,
                "speech.speak_chunk",
                json!({"stream":stream,"chunk":0,"text":text,"final":true}),
                corr,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn route<H: Host>(
    ctx: &mut Context<'_, H>,
    own: &str,
    s: &mut Projection,
    events: &[Event],
) -> Result<(), HostError> {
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
    // Native adapter performs stop/duck. Only suppress new speech here; there is
    // deliberately no reference to WorkState, body leases, slow.cancel or jobs.
    let interrupted = events.iter().any(|e| {
        e.source == c.speech_source && matches!(e.kind.as_str(), "speech.start" | "speech.barge_in")
    });
    for e in events {
        let router = e.source == c.router_source
            && matches!(e.kind.as_str(), "face.focus" | "feature.update");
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
            "face.focus" => {
                let Some(mut f) = payload::<Focus>(e) else {
                    continue;
                };
                if f.audience != "user"
                    || !id(&f.mission)
                    || f.feature_request.as_ref().is_some_and(|v| !id(v))
                {
                    continue;
                }
                let Some(intent) = prose(&f.intent, 96) else {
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
                // Only the pinned user-facing focus label may reach surfaces.
                r.intent = f.intent.clone();
                r.question = r.question.as_deref().and_then(|q| prose(q, 240));
                if s.report.as_ref() == Some(&r) {
                    continue;
                }
                let changed = s
                    .report
                    .as_ref()
                    .is_none_or(|old| old.status != r.status || old.question != r.question);
                if changed {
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
        render(ctx, own, s, &e.correlation_id, chat, interrupted)?;
    }
    Ok(())
}
