//! Optional ADR-0051 publication mapping. No request/answer text is persisted.
use super::*;
use coglet_types::browser_work::{BrowserBinding, INTENT_PIN, SUMMARY, command_url};
const PATH: &str = "/code/face/work.json";
const PIN: &str = "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346";
/// Longest opt-in background lifetime of an admitted `ask` (ADR-0077).
const MAX_DETACHED_US: u64 = 600_000_000;
/// `interaction.inject_context` summary bound (interaction_session catalog).
const MAX_NOTE_BYTES: usize = 2048;
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    catalog_sha256: String,
    speech_source: String,
    router_source: String,
    executor: String,
    timeout_us: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    browser: Option<BrowserBinding>,
    /// Absent (the default) keeps every call synchronous.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detached_timeout_us: Option<u64>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkState {
    config: Option<Config>,
    seq: Option<u64>,
    epoch: u64,
    turn: Option<String>,
    fenced: bool,
    ledger: Vec<String>,
    pending: BTreeMap<String, Binding>,
    /// Admitted background asks: no turn, barge-in or admission-timer fence.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    detached: BTreeMap<String, Binding>,
}
impl WorkState {
    /// Only original browser request receipts from the configured router may
    /// join host-materialized inbox wakes. Other work owners are unchanged.
    pub(super) fn browser_receipt(&self, own: &str, raw: &serde_json::Value) -> Option<Event> {
        let config = self.config.as_ref()?;
        let id = raw["payload"]["id"].as_str()?;
        let binding = if raw["kind"] == "runtime.action_rejected" && raw["source"] == own {
            self.pending
                .values()
                .find(|p| p.result_action.as_deref() == Some(id))?
        } else if raw["kind"] == "action.outcome" && raw["source"] == config.router_source {
            self.pending.get(id)?
        } else {
            return None;
        };
        if binding.browser.is_none() || raw["correlation_id"] != binding.correlation {
            return None;
        }
        serde_json::from_value(raw.clone()).ok()
    }
    pub(super) fn is_empty(&self) -> bool {
        self.config.is_none() && self.ledger.is_empty()
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    request: String,
    turn: String,
    call: String,
    epoch: u64,
    correlation: String,
    deadline: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    browser: Option<BrowserBinding>,
    /// Original unpublished result ID, not result data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result_action: Option<String>,
    /// May detach on admission; only an opted-in `ask`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    detachable: bool,
    /// Background expiry. `deadline` stays the immutable admission tuple.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires: Option<u64>,
}
fn executor<'a>(p: &'a Binding, c: &'a Config) -> &'a str {
    p.browser
        .as_ref()
        .map_or(c.executor.as_str(), |b| b.browser_executor.as_str())
}
fn tuple(p: &Binding, own: &str, c: &Config) -> BTreeMap<String, Value> {
    BTreeMap::from([
        ("request".into(), Value::Text(p.request.clone())),
        ("owner".into(), Value::Text(own.into())),
        ("executor".into(), Value::Text(executor(p, c).into())),
        ("turn".into(), Value::Text(p.turn.clone())),
        ("call".into(), Value::Text(p.call.clone())),
        ("epoch".into(), Value::Integer(p.epoch.into())),
        ("deadline".into(), Value::Integer(p.deadline.into())),
    ])
}
fn finish<H: Host>(
    ctx: &mut Context<'_, H>,
    own: &str,
    p: &Binding,
    status: &str,
    value: Value,
) -> Result<(), HostError> {
    emit_action(
        ctx,
        own,
        "speech.work_result",
        work_result(&p.turn, &p.call, p.epoch, status, value),
        &p.correlation,
    )
}
fn cancel<H: Host>(
    ctx: &mut Context<'_, H>,
    own: &str,
    c: &Config,
    p: &Binding,
) -> Result<(), HostError> {
    emit_action(ctx, own, "intent.cancel", tuple(p, own, c), &p.correlation)
}
fn unknown() -> Value {
    Value::Map(vec![
        (
            Value::Text("code".into()),
            Value::Text("deadline_exceeded".into()),
        ),
        (
            Value::Text("message".into()),
            Value::Text("work deadline elapsed; effect unknown".into()),
        ),
        (Value::Text("retryable".into()), Value::Bool(false)),
        (
            Value::Text("details".into()),
            Value::Map(vec![(
                Value::Text("effect".into()),
                Value::Text("unknown".into()),
            )]),
        ),
    ])
}
fn error_valid(v: &Value, status: &str) -> bool {
    let Some(m) = v.as_map() else {
        return false;
    };
    if m.len() != 3 && !(status == "failed" && m.len() == 4) {
        return false;
    }
    if m.len() == 4 {
        let expected = Value::Map(vec![(
            Value::Text("effect".into()),
            Value::Text("unknown".into()),
        )]);
        if !m
            .iter()
            .any(|(k, v)| k.as_text() == Some("details") && *v == expected)
        {
            return false;
        }
    }
    let get = |key: &str| {
        m.iter()
            .find(|(k, _)| k.as_text() == Some(key))
            .map(|(_, v)| v)
    };
    let Some(code) = get("code").and_then(Value::as_text) else {
        return false;
    };
    matches!(
        code,
        "invalid_argument"
            | "unsupported_version"
            | "unauthenticated"
            | "not_found"
            | "conflict"
            | "permission_denied"
            | "resource_exhausted"
            | "unavailable"
            | "deadline_exceeded"
            | "cancelled"
            | "internal"
    ) && (status != "cancelled" || code == "cancelled")
        && (status != "needs_help" || code == "unavailable")
        && get("message")
            .and_then(Value::as_text)
            .is_some_and(|s| !s.is_empty() && s.len() <= 4096)
        && matches!(get("retryable"), Some(Value::Bool(_)))
}
fn browser_error(v: &Value) -> Value {
    let mut redacted = v.clone();
    if let Value::Map(fields) = &mut redacted {
        for (k, val) in fields {
            if k.as_text() == Some("message") {
                *val = Value::Text("Browser work did not complete.".into());
            }
            if k.as_text() == Some("retryable") {
                *val = Value::Bool(false);
            }
        }
    }
    redacted
}
/// The admitted realtime session after this wake's lifecycle and route changes.
/// A replacement opened later in `wake` is not admitted yet: drop the note.
/// Room mode has no realtime session.
fn live_session<H: Host>(
    ctx: &mut Context<'_, H>,
    source: &str,
    events: &[Event],
) -> Result<Option<String>, HostError> {
    if ctx.read_file(room::CONFIG)?.is_some() {
        return Ok(None);
    }
    let mut state = load(ctx)?;
    let default = ctx
        .read_file("/code/face/realtime.json")?
        .map(|raw| serde_json::from_slice::<BTreeMap<String, String>>(&raw))
        .transpose()
        .map_err(|_| HostError::InvalidArgument)?;
    // route_tools runs before the speech handler. Project its source sequence
    // and utterance fences in event order, not just the last start in the batch.
    // Once replaced, an old session must never be resurrected by another start.
    let capture = state.sources.entry(source.into()).or_default();
    for e in events.iter().filter(|e| {
        e.source == source
            && matches!(
                e.kind.as_str(),
                "speech.start" | "speech.partial" | "speech.end" | "speech.barge_in"
            )
    }) {
        if capture.seq.is_some_and(|seq| e.seq <= seq) {
            continue;
        }
        capture.seq = Some(e.seq);
        if e.kind != "speech.start" {
            continue;
        }
        let utterance = text(&e.payload, "utterance")?;
        if capture.utterance.as_deref() == Some(utterance) {
            continue;
        }
        capture.utterance = Some(utterance.into());
        let requested = text(&e.payload, "route").ok();
        if let Some(route) = default
            .as_ref()
            .and_then(|c| c.get("route"))
            .map(|route| requested.unwrap_or(route))
        {
            state.sessions.retain(|_, live| {
                live.source.as_deref() != Some(source)
                    || (!live.closing && live.route.as_deref() == Some(route))
            });
        }
    }
    let lifecycle = || events.iter().filter(|e| e.source == source);
    Ok(state
        .sessions
        .into_iter()
        .find(|(id, live)| {
            let outcome = |wanted: &[&str]| {
                lifecycle().any(|e| {
                    e.kind == "action.outcome"
                        && text(&e.payload, "id").ok() == Some(id.as_str())
                        && text(&e.payload, "status").is_ok_and(|v| wanted.contains(&v))
                })
            };
            live.source.as_deref() == Some(source)
                && !live.closing
                && (!live.pending || outcome(&["succeeded"]))
                && !outcome(&["failed", "cancelled", "expired"])
                && !lifecycle().any(|e| {
                    e.kind == "interaction.session_closed"
                        && text(&e.payload, "session").ok() == Some(live.session.as_str())
                })
        })
        .map(|(_, live)| live.session))
}
/// Add a background outcome to the current session. It is context, not a
/// provider result. Without a session the text is dropped, never persisted.
fn inject<H: Host>(
    ctx: &mut Context<'_, H>,
    own: &str,
    c: &Config,
    p: &Binding,
    events: &[Event],
    mut note: String,
) -> Result<(), HostError> {
    let Some(session) = live_session(ctx, &c.speech_source, events)? else {
        return Ok(());
    };
    let mut end = note.len().min(MAX_NOTE_BYTES);
    while !note.is_char_boundary(end) {
        end -= 1;
    }
    note.truncate(end);
    let event_id = ctx.next_id()?;
    let args = BTreeMap::from([
        ("session".into(), Value::Text(session)),
        ("event_id".into(), Value::Text(event_id)),
        ("urgency".into(), Value::Text("when_idle".into())),
        ("summary".into(), Value::Text(note)),
        ("source_kind".into(), Value::Text("intent_report".into())),
    ]);
    emit_action(ctx, own, "interaction.inject_context", args, &p.correlation)
}
/// Status, summary and error of a well-formed report for this exact binding.
fn report<'a>(
    e: &'a Event,
    p: &Binding,
    own: &str,
    c: &Config,
) -> Option<(&'a str, &'a str, Option<&'a Value>)> {
    if tuple(p, own, c)
        .iter()
        .any(|(k, v)| e.payload.get(k) != Some(v))
    {
        return None;
    }
    let status = text(&e.payload, "status").ok()?;
    let summary = text(&e.payload, "summary").ok()?;
    let error = e.payload.get("error");
    let bad = matches!(status, "failed" | "cancelled" | "needs_help");
    if summary.len() > 4096
        || !matches!(
            status,
            "working" | "succeeded" | "failed" | "cancelled" | "needs_help"
        )
        || e.payload.len() != if bad { 10 } else { 9 }
        || (bad && !error.is_some_and(|v| error_valid(v, status)))
        || (!bad && error.is_some())
    {
        return None;
    }
    Some((status, summary, error))
}
pub(super) fn route<H: Host>(
    ctx: &mut Context<'_, H>,
    own: &str,
    s: &mut WorkState,
    events: &[Event],
) -> Result<bool, HostError> {
    let config = ctx
        .read_file(PATH)?
        .map(|raw| {
            if raw.len() > 2048 {
                return Err(HostError::ResourceExhausted);
            }
            if raw.iter().find(|b| !b" \t\r\n".contains(b)) != Some(&b'{') {
                return Err(HostError::InvalidArgument);
            }
            let c: Config = serde_json::from_slice(&raw).map_err(|_| HostError::InvalidArgument)?;
            if !matches!(c.catalog_sha256.as_str(), PIN | INTENT_PIN)
                || c.browser
                    .as_ref()
                    .is_some_and(|b| c.catalog_sha256 != INTENT_PIN || !b.valid())
                || !valid_source(&c.speech_source)
                || !valid_source(&c.router_source)
                || c.speech_source == c.router_source
                || !c
                    .executor
                    .strip_prefix("coglet:")
                    .is_some_and(|v| hex_id(v, 64))
                || c.timeout_us == 0
                || c.timeout_us > 30_000_000
                || c.detached_timeout_us
                    .is_some_and(|t| t == 0 || t > MAX_DETACHED_US)
            {
                return Err(HostError::InvalidArgument);
            }
            Ok(c)
        })
        .transpose()?;
    if s.pending.len() > 4
        || s.detached.len() > 4
        || s.ledger.len() > 128
        || s.ledger.iter().any(|v| !hex_id(v, 32))
    {
        return Err(HostError::InvalidArgument);
    }
    if config != s.config {
        // Re-provisioning fences return authority before ordinary cancellation.
        s.fenced = true;
        if let Some(old) = &s.config {
            for p in s.pending.values().chain(s.detached.values()) {
                cancel(ctx, own, old, p)?;
            }
        }
        s.pending.clear();
        s.detached.clear();
        s.config = config.clone();
    }
    let Some(c) = config else {
        return Ok(false);
    };
    // Fence before processing any report, even a report earlier in this batch.
    let fence = events.iter().any(|e| {
        e.source == c.speech_source
            && s.seq.is_none_or(|n| e.seq > n)
            && (matches!(e.kind.as_str(), "speech.start" | "speech.barge_in")
                || (e.kind == "speech.work_intent"
                    && epoch(&e.payload).is_ok_and(|ep| ep > s.epoch)))
    });
    if fence {
        for p in s.pending.values() {
            cancel(ctx, own, &c, p)?;
        }
        s.pending.clear();
        s.fenced = true;
    }
    for e in events {
        if e.source == c.speech_source
            && e.kind == "speech.work_done"
            && s.seq.is_none_or(|n| e.seq > n)
        {
            let calls: Vec<_> = s
                .pending
                .iter()
                .filter(|(_, p)| {
                    text(&e.payload, "call").ok() == Some(p.call.as_str())
                        && text(&e.payload, "turn").ok() == Some(p.turn.as_str())
                        // work_done is a fresh SDK lifecycle observation, not
                        // a reply: Session.swift assigns a NEW correlation ID.
                        // Its authenticated source and exact work tuple fence it.
                        && epoch(&e.payload).ok() == Some(p.epoch)
                })
                .map(|(k, _)| k.clone())
                .collect();
            for k in calls {
                let p = s.pending.remove(&k).unwrap();
                cancel(ctx, own, &c, &p)?;
            }
        }
    }
    if let Some(n) = events
        .iter()
        .filter(|e| {
            e.source == c.speech_source
                && matches!(
                    e.kind.as_str(),
                    "speech.start" | "speech.barge_in" | "speech.work_done"
                )
        })
        .map(|e| e.seq)
        .max()
    {
        s.seq = Some(s.seq.map_or(n, |v| v.max(n)));
    }
    let expired: Vec<_> = s
        .pending
        .iter()
        .filter(|(_, p)| p.result_action.is_none() && ctx.logical_time >= p.deadline)
        .map(|(k, _)| k.clone())
        .collect();
    for k in expired {
        let p = s.pending.remove(&k).unwrap();
        cancel(ctx, own, &c, &p)?;
        finish(ctx, own, &p, "failed", unknown())?;
    }
    let lapsed: Vec<_> = s
        .detached
        .iter()
        .filter(|(_, p)| p.expires.is_none_or(|at| ctx.logical_time >= at))
        .map(|(k, _)| k.clone())
        .collect();
    for k in lapsed {
        let p = s.detached.remove(&k).unwrap();
        cancel(ctx, own, &c, &p)?;
        let note = "A background request timed out. Its outcome is unknown.";
        inject(ctx, own, &c, &p, events, note.into())?;
    }
    for e in events {
        if e.kind == "face.work_cancel" && e.source == c.speech_source {
            if e.payload.len() == 1
                && let Ok(id) = text(&e.payload, "request")
                && let Some(p) = s.detached.remove(id)
            {
                cancel(ctx, own, &c, &p)?;
            }
            continue;
        }
        if e.kind == "runtime.action_rejected" && e.source == own {
            let key = s
                .pending
                .iter()
                .find(|(_, p)| {
                    p.browser.is_some()
                        && p.result_action.as_deref() == text(&e.payload, "id").ok()
                        && e.correlation_id == p.correlation
                        && text(&e.payload, "correlation_id").ok() == Some(p.correlation.as_str())
                        && e.payload.get("accepted") == Some(&Value::Bool(false))
                        && e.payload
                            .get("error")
                            .is_some_and(|error| error == &tools::error_value("permission_denied"))
                })
                .map(|(id, _)| id.clone());
            if let Some(key) = key {
                let p = s.pending.remove(&key).unwrap();
                finish(
                    ctx,
                    own,
                    &p,
                    "failed",
                    tools::error_value("permission_denied"),
                )?;
            }
            continue;
        }
        if e.kind == "speech.work_intent" {
            if e.source != c.speech_source || s.seq.is_some_and(|n| e.seq <= n) {
                continue;
            }
            s.seq = Some(e.seq);
            let turn = text(&e.payload, "turn")?;
            let call = text(&e.payload, "call")?;
            let ep = epoch(&e.payload)?;
            if !hex_id(turn, 32) || !hex_id(call, 32) || !hex_id(&e.correlation_id, 32) {
                return Err(HostError::InvalidArgument);
            }
            if ep < s.epoch
                || (ep == s.epoch && (s.fenced || s.turn.as_deref() != Some(turn)))
                || s.ledger.iter().any(|id| id == call)
            {
                continue;
            }
            if ep > s.epoch {
                for p in s.pending.values() {
                    cancel(ctx, own, &c, p)?;
                }
                s.pending.clear();
                s.epoch = ep;
                s.turn = Some(turn.into());
                // The monotonic epoch itself fences older calls. Retain all
                // call IDs within this epoch, without exhausting future turns.
                s.ledger.clear();
                s.fenced = false;
            }
            // Never evict an in-epoch replay fence, including rejected calls.
            if s.ledger.len() == 128 {
                return Err(HostError::ResourceExhausted);
            }
            s.ledger.push(call.into());
            let mut p = Binding {
                browser: None,
                result_action: None,
                detachable: false,
                expires: None,
                request: ctx.next_id()?,
                turn: turn.into(),
                call: call.into(),
                epoch: ep,
                correlation: e.correlation_id.clone(),
                deadline: ctx
                    .logical_time
                    .checked_add(c.timeout_us)
                    .ok_or(HostError::InvalidArgument)?,
            };
            let normalized = e
                .payload
                .get("arguments")
                .and_then(|a| tools::normalize(text(&e.payload, "name").unwrap_or(""), a));
            let (kind, body) = match normalized {
                Some(tools::FaceTool::Ask { question }) => ("ask", question),
                Some(tools::FaceTool::Remember { note }) => ("remember", note),
                Some(tools::FaceTool::Recall { query }) => ("recall", query),
                Some(tools::FaceTool::Do { app, request }) => {
                    if c.catalog_sha256 == PIN {
                        finish(ctx, own, &p, "failed", tools::error_value("unavailable"))?;
                        continue;
                    }
                    if app != "browser" || command_url(&request).is_none() {
                        finish(
                            ctx,
                            own,
                            &p,
                            "failed",
                            tools::error_value("invalid_argument"),
                        )?;
                        continue;
                    }
                    let Some(binding) = c
                        .browser
                        .as_ref()
                        .filter(|_| c.catalog_sha256 == INTENT_PIN)
                    else {
                        finish(ctx, own, &p, "failed", tools::error_value("unavailable"))?;
                        continue;
                    };
                    p.browser = Some(binding.clone());
                    ("do", request)
                }
                None => {
                    finish(
                        ctx,
                        own,
                        &p,
                        "failed",
                        tools::error_value("invalid_argument"),
                    )?;
                    continue;
                }
            };
            p.detachable = kind == "ask" && c.detached_timeout_us.is_some();
            if s.pending.len() == 4 {
                finish(
                    ctx,
                    own,
                    &p,
                    "failed",
                    tools::error_value("resource_exhausted"),
                )?;
                continue;
            }
            let mut args = tuple(&p, own, &c);
            args.insert("kind".into(), Value::Text(kind.into()));
            args.insert("text".into(), Value::Text(body));
            if p.browser.is_some() {
                args.insert("app".into(), Value::Text("browser".into()));
            }
            ctx.emit(&Action {
                id: p.request.clone(),
                coglet: own.into(),
                capability: "intent.request".into(),
                args,
                deadline: p.deadline,
                correlation_id: p.correlation.clone(),
            })?;
            ctx.timer(&p.request, p.deadline)?;
            s.pending.insert(p.request.clone(), p);
        } else if e.source == c.router_source
            && matches!(e.kind.as_str(), "intent.report" | "action.outcome")
        {
            let key = if e.kind == "action.outcome" {
                "id"
            } else {
                "request"
            };
            let Ok(id) = text(&e.payload, key) else {
                continue;
            };
            let Some(p) = s.pending.get(id) else {
                // A late report for an admitted background ask.
                if e.kind == "intent.report"
                    && let Some(p) = s.detached.get(id)
                    && e.correlation_id == p.correlation
                    && let Some((status, summary, error)) = report(e, p, own, &c)
                    && status != "working"
                {
                    let unknown = error.and_then(Value::as_map).is_some_and(|m| m.len() == 4);
                    let note = match status {
                        "succeeded" => format!("A background request finished: {summary}"),
                        "cancelled" => "A background request was cancelled.".into(),
                        "needs_help" => "A background request needs help to continue.".into(),
                        _ if unknown => {
                            "A background request failed. Its outcome is unknown.".into()
                        }
                        _ => "A background request failed.".into(),
                    };
                    let p = s.detached.remove(id).unwrap();
                    inject(ctx, own, &c, &p, events, note)?;
                }
                continue;
            };
            if p.result_action.is_some()
                || e.correlation_id != p.correlation
                || ctx.logical_time >= p.deadline
            {
                continue;
            }
            if e.kind == "action.outcome" {
                // A successful admission is NOT task success. Rejected admission releases the slot.
                // An opted-in ask detaches here, if a session can take its report
                // and a slot is free; otherwise it stays synchronous.
                if text(&e.payload, "status").ok() == Some("succeeded")
                    && p.detachable
                    && s.detached.len() < 4
                    && let Some(timeout) = c.detached_timeout_us
                    && live_session(ctx, &c.speech_source, events)?.is_some()
                {
                    let mut p = s.pending.remove(id).unwrap();
                    let expires = ctx
                        .logical_time
                        .checked_add(timeout)
                        .ok_or(HostError::InvalidArgument)?;
                    let receipt = Value::Map(vec![
                        (Value::Text("accepted".into()), Value::Bool(true)),
                        (
                            Value::Text("request".into()),
                            Value::Text(p.request.clone()),
                        ),
                    ]);
                    finish(ctx, own, &p, "succeeded", receipt)?;
                    let timer = ctx.next_id()?;
                    ctx.timer(&timer, expires)?;
                    p.expires = Some(expires);
                    s.detached.insert(p.request.clone(), p);
                    continue;
                }
                if text(&e.payload, "status").ok() != Some("failed") {
                    continue;
                }
                let err = if p.browser.is_some() {
                    e.payload
                        .get("error")
                        .filter(|v| error_valid(v, "failed"))
                        .map(browser_error)
                        .unwrap_or_else(|| tools::error_value("unavailable"))
                } else {
                    tools::error_value("unavailable")
                };
                let p = s.pending.remove(id).unwrap();
                finish(ctx, own, &p, "failed", err)?;
                continue;
            }
            let Some((status, summary, error)) = report(e, p, own, &c) else {
                continue;
            };
            let bad = matches!(status, "failed" | "cancelled" | "needs_help");
            if p.browser.is_some()
                && ((status == "succeeded" && summary != SUMMARY)
                    || (status != "succeeded" && !summary.is_empty()))
            {
                continue;
            }
            if status == "working" {
                continue;
            }
            let value = if bad {
                if p.browser.is_some() {
                    browser_error(error.unwrap())
                } else {
                    error.unwrap().clone()
                }
            } else {
                Value::Map(vec![
                    (
                        Value::Text("status".into()),
                        Value::Text("succeeded".into()),
                    ),
                    (Value::Text("summary".into()), Value::Text(summary.into())),
                ])
            };
            let mut p = s.pending.remove(id).unwrap();
            if p.browser.is_some() && !bad {
                let result_id = ctx.next_id()?;
                ctx.emit(&Action {
                    id: result_id.clone(),
                    coglet: own.into(),
                    capability: "speech.work_result".into(),
                    args: work_result(&p.turn, &p.call, p.epoch, "succeeded", value),
                    deadline: ctx
                        .logical_time
                        .checked_add(30_000_000)
                        .ok_or(HostError::InvalidArgument)?,
                    correlation_id: p.correlation.clone(),
                })?;
                p.result_action = Some(result_id);
                s.pending.insert(p.request.clone(), p);
            } else {
                finish(
                    ctx,
                    own,
                    &p,
                    if bad { "failed" } else { "succeeded" },
                    value,
                )?;
            }
        }
    }
    // All trusted lifecycle events advance the source sequence fence.
    if let Some(n) = events
        .iter()
        .filter(|e| {
            e.source == c.speech_source
                && matches!(
                    e.kind.as_str(),
                    "speech.start" | "speech.barge_in" | "speech.work_done"
                )
        })
        .map(|e| e.seq)
        .max()
    {
        s.seq = Some(s.seq.map_or(n, |v| v.max(n)));
    }
    Ok(true)
}
