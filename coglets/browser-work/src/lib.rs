//! Deterministic finite browser consumer. No model, shell, JS, extraction or logs.
//! Trusted configuration is not authority: the runtime must independently bind
//! this exact key/artifact/generation and guard EACH effect; WorkRouter joins its
//! authenticated retained operation receipts before accepting intent.complete.
use coglet_guest_rust::{Action, Context, Event, Host, HostError, coglet};
use coglet_types::{Value, browser_work::*};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const CONFIG_PATH: &str = "/code/browser-work/config.json";
pub const STATE_PATH: &str = "/data/browser-work.json";
const INBOX: &str = "/data/inbox.jsonl";
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub binding: BrowserBinding,
    pub router_source: String,
    pub owner: String,
    pub origins: Vec<String>,
}
impl Config {
    pub fn valid(&self) -> bool {
        self.binding.valid()
            && principal(&self.router_source, "surface:")
            && self.router_source != self.binding.browser_adapter
            && principal(&self.owner, "coglet:")
            && self.owner != self.binding.browser_executor
            && !self.origins.is_empty()
            && self.origins.len() <= 64
            && self.origins.iter().all(|o| {
                let s = format!("open {o}/");
                command_url(&s).is_some() && !o[8..].contains('/')
            })
    }
    fn permits_url(&self, url: &str) -> bool {
        // The command's path grammar does not constrain an authenticated final
        // redirect URL. Only its still-permitted HTTPS origin matters here;
        // the browser host independently applies its strict URL parser/policy.
        if !url.is_ascii()
            || url.len() > 2048
            || url.bytes().any(|b| b <= 0x20 || b == 0x7f || b == b'\\')
        {
            return false;
        }
        let Some(rest) = url.strip_prefix("https://") else {
            return false;
        };
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        command_url(&format!("open https://{host}/")).is_some()
            && self.origins.iter().any(|o| o == &format!("https://{host}"))
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    tuple: BTreeMap<String, Value>,
    correlation: String,
    deadline: u64,
    request_digest: String,
    action: String,
    phase: Phase,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Opening,
    Keeping,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigStamp {
    binding: BrowserBinding,
    digest: String,
}
fn stamp(c: &Config) -> Result<ConfigStamp, HostError> {
    let raw = serde_json::to_vec(c).map_err(|_| HostError::InvalidArgument)?;
    Ok(ConfigStamp {
        binding: c.binding.clone(),
        digest: Sha256::digest(raw)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    })
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    config: Option<ConfigStamp>,
    ledger: Vec<String>,
    pending: Option<Pending>,
    cursor: u64,
    byte_cursor: u64,
    router_seq: Option<u64>,
    stopped: bool,
}
fn text<'a>(e: &'a Event, k: &str) -> Option<&'a str> {
    e.payload.get(k)?.as_text()
}
fn num(e: &Event, k: &str) -> Option<u64> {
    u64::try_from(e.payload.get(k)?.as_integer()?).ok()
}
fn assignment(e: &Event, c: &Config, now: u64) -> Option<(Pending, String)> {
    if e.kind != "intent.assign"
        || e.source != c.router_source
        || e.payload.len() != 10
        || text(e, "owner")? != c.owner
        || text(e, "executor")? != c.binding.browser_executor
        || text(e, "kind")? != "do"
        || text(e, "app")? != "browser"
        || !hex(&e.correlation_id, 32)
        || !hex(text(e, "request")?, 32)
        || !hex(text(e, "turn")?, 32)
        || !hex(text(e, "call")?, 32)
        || num(e, "epoch")? == 0
    {
        return None;
    }
    let deadline = num(e, "deadline")?;
    if deadline <= now || deadline.saturating_sub(now) > 30_000_000 {
        return None;
    }
    let url = command_url(text(e, "text")?)?;
    let value = Value::Map(
        e.payload
            .iter()
            .map(|(k, v)| (Value::Text(k.clone()), v.clone()))
            .collect(),
    );
    let bytes = coglet_types::encode_profile(&value).ok()?;
    if bytes.len() > 8192 {
        return None;
    }
    let request_digest = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut tuple = e.payload.clone();
    for k in ["kind", "app", "text"] {
        tuple.remove(k);
    }
    Some((
        Pending {
            tuple,
            correlation: e.correlation_id.clone(),
            deadline,
            request_digest,
            action: String::new(),
            phase: Phase::Opening,
        },
        url.into(),
    ))
}
fn emit<H: Host>(
    ctx: &mut Context<'_, H>,
    c: &Config,
    p: &Pending,
    id: String,
    op: &str,
    args: BTreeMap<String, Value>,
) -> Result<(), HostError> {
    ctx.emit(&Action {
        id,
        coglet: c.binding.browser_executor.clone(),
        capability: op.into(),
        args,
        deadline: p.deadline,
        correlation_id: p.correlation.clone(),
    })
}
fn complete<H: Host>(
    ctx: &mut Context<'_, H>,
    c: &Config,
    p: &Pending,
    error: Option<(&str, bool)>,
) -> Result<(), HostError> {
    if ctx.logical_time >= p.deadline {
        return Ok(());
    }
    let mut args = p.tuple.clone();
    args.insert(
        "status".into(),
        Value::Text(
            if error.is_some() {
                "failed"
            } else {
                "succeeded"
            }
            .into(),
        ),
    );
    args.insert(
        "summary".into(),
        Value::Text(if error.is_some() { "" } else { SUMMARY }.into()),
    );
    if let Some((code, unknown)) = error {
        let mut fields = vec![
            (Value::Text("code".into()), Value::Text(code.into())),
            (
                Value::Text("message".into()),
                Value::Text("Browser work did not complete.".into()),
            ),
            (Value::Text("retryable".into()), Value::Bool(false)),
        ];
        if unknown {
            fields.push((
                Value::Text("details".into()),
                Value::Map(vec![(
                    Value::Text("effect".into()),
                    Value::Text("unknown".into()),
                )]),
            ));
        }
        args.insert("error".into(), Value::Map(fields));
    }
    let id = ctx.next_id()?;
    emit(ctx, c, p, id, "intent.complete", args)
}
fn failed_code(e: &Event) -> (&str, bool) {
    let Some(fields) = e.payload.get("error").and_then(Value::as_map) else {
        return ("unavailable", true);
    };
    let get = |k: &str| {
        fields
            .iter()
            .find(|(key, _)| key.as_text() == Some(k))
            .map(|(_, v)| v)
    };
    let code = get("code")
        .and_then(Value::as_text)
        .filter(|c| {
            matches!(
                *c,
                "invalid_argument"
                    | "unsupported_version"
                    | "unauthenticated"
                    | "permission_denied"
                    | "not_found"
                    | "conflict"
                    | "resource_exhausted"
                    | "unavailable"
                    | "deadline_exceeded"
                    | "cancelled"
                    | "internal"
            )
        })
        .unwrap_or("unavailable");
    let unknown = get("details").and_then(Value::as_map).is_some_and(|m| {
        m.iter()
            .any(|(k, v)| k.as_text() == Some("effect") && v.as_text() == Some("unknown"))
    });
    (code, unknown)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InboxLine {
    id: String,
    index: u64,
    sender: String,
    event: Event,
}
fn inbox<H: Host>(
    ctx: &mut Context<'_, H>,
    s: &mut State,
    events: &[Event],
) -> Result<Vec<Event>, HostError> {
    if !events.iter().any(|e| e.kind == "runtime.inbox") {
        return Ok(Vec::new());
    }
    // Cursor is in bytes: never re-read the accumulated private snapshot log.
    let mut out = Vec::new();
    let mut line = Vec::new();
    let mut read_at = s.byte_cursor;
    let mut total = 0usize;
    loop {
        let raw = ctx
            .read_file_range(INBOX, read_at, 64 * 1024)?
            .ok_or(HostError::InvalidArgument)?;
        if raw.is_empty() {
            break;
        }
        total = total
            .checked_add(raw.len())
            .ok_or(HostError::ResourceExhausted)?;
        if total > 64 * 1024 * 1024 {
            return Err(HostError::ResourceExhausted);
        }
        read_at = read_at
            .checked_add(raw.len() as u64)
            .ok_or(HostError::ResourceExhausted)?;
        for byte in raw {
            if byte != b'\n' {
                line.push(byte);
                if line.len() > 8 * 1024 * 1024 {
                    return Err(HostError::ResourceExhausted);
                }
                continue;
            }
            let mut m: InboxLine =
                serde_json::from_slice(&line).map_err(|_| HostError::InvalidArgument)?;
            if m.index != s.cursor || m.sender != m.event.source || !hex(&m.id, 32) {
                return Err(HostError::InvalidArgument);
            }
            s.byte_cursor = s
                .byte_cursor
                .checked_add(line.len() as u64 + 1)
                .ok_or(HostError::ResourceExhausted)?;
            s.cursor = s
                .cursor
                .checked_add(1)
                .ok_or(HostError::ResourceExhausted)?;
            // Page material is never an observation or retained consumer state.
            if let Some(Value::Map(fields)) = m.event.payload.get_mut("result")
                && fields.iter().any(|(k, _)| k.as_text() == Some("nodes"))
            {
                fields.retain(|(k, _)| matches!(k.as_text(), Some("tab_id" | "nav_seq" | "url")));
            }
            out.push(m.event);
            if out.len() > 1024 {
                return Err(HostError::ResourceExhausted);
            }
            line.clear();
        }
    }
    if !line.is_empty() {
        return Err(HostError::InvalidArgument);
    }
    Ok(out)
}
/// Actual guest implementation. State + emits MUST commit in one runtime step.
/// The exported Wasm has no default activation and stages nothing without config.
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let mut s: State = match ctx.read_file(STATE_PATH)? {
        None => State::default(),
        Some(raw) if raw.len() <= 32768 => {
            serde_json::from_slice(&raw).map_err(|_| HostError::InvalidArgument)?
        }
        _ => return Err(HostError::ResourceExhausted),
    };
    if s.ledger.len() > 128 || s.ledger.iter().any(|id| !hex(id, 32)) {
        return Err(HostError::InvalidArgument);
    }
    let c: Option<Config> = match ctx.read_file(CONFIG_PATH)? {
        None => None,
        Some(raw) if raw.len() <= 16384 => {
            if raw.iter().find(|b| !b" \t\r\n".contains(b)) != Some(&b'{') {
                return Err(HostError::InvalidArgument);
            }
            Some(serde_json::from_slice(&raw).map_err(|_| HostError::InvalidArgument)?)
        }
        _ => return Err(HostError::ResourceExhausted),
    };
    if c.as_ref().is_some_and(|c| !c.valid()) {
        return Err(HostError::InvalidArgument);
    }
    let config_stamp = c.as_ref().map(stamp).transpose()?;
    if s.config != config_stamp {
        if s.config.is_some() {
            s.stopped = true;
        }
        s.pending = None; // never retarget an old tuple; ledger survives removal
        s.config = config_stamp;
    }
    if let Some(c) = c {
        let received = inbox(ctx, &mut s, events)?;
        // Stop preempts earlier receipts in the SAME batch. Native Stop never
        // waits for this guest; runtime also fences prepared dispatches.
        if received
            .iter()
            .chain(events)
            .any(|e| e.kind == "browser.stopped" && e.source == c.binding.browser_adapter)
        {
            s.stopped = true;
            s.pending = None;
        }
        if s.pending
            .as_ref()
            .is_some_and(|p| ctx.logical_time >= p.deadline)
        {
            s.pending = None;
        }
        if !s.stopped {
            for e in received {
                let Some(p) = s.pending.as_ref() else {
                    continue;
                };
                if e.kind == "runtime.action_rejected"
                    && e.source == c.binding.browser_executor
                    && text(&e, "id") == Some(p.action.as_str())
                    && e.correlation_id == p.correlation
                    && text(&e, "correlation_id") == Some(p.correlation.as_str())
                    && e.payload.get("accepted") == Some(&Value::Bool(false))
                {
                    let p = s.pending.take().unwrap();
                    let (code, _) = failed_code(&e);
                    complete(ctx, &c, &p, Some((code, false)))?;
                    continue;
                }
                if e.source != c.binding.browser_adapter
                    || text(&e, "id") != Some(p.action.as_str())
                    || e.correlation_id != p.correlation
                    || text(&e, "correlation_id") != Some(p.correlation.as_str())
                {
                    continue;
                }
                if e.kind == "action.outcome" {
                    let mut p = s.pending.take().unwrap();
                    if text(&e, "status") == Some("failed") {
                        let (code, unknown) = failed_code(&e);
                        complete(ctx, &c, &p, Some((code, unknown)))?;
                    } else if text(&e, "status") == Some("succeeded") {
                        match p.phase {
                            Phase::Opening => {
                                let result = e.payload.get("result").and_then(Value::as_map);
                                let get = |k: &str| {
                                    result.and_then(|m| {
                                        m.iter()
                                            .find(|(key, _)| key.as_text() == Some(k))
                                            .map(|(_, v)| v)
                                    })
                                };
                                let tab = get("tab_id")
                                    .and_then(Value::as_integer)
                                    .and_then(|n| u64::try_from(n).ok());
                                let nav = get("nav_seq")
                                    .and_then(Value::as_integer)
                                    .and_then(|n| u64::try_from(n).ok());
                                let url = get("url").and_then(Value::as_text);
                                if let (Some(tab), Some(_), Some(url)) = (tab, nav, url)
                                    && c.permits_url(url)
                                {
                                    p.action = ctx.next_id()?;
                                    p.phase = Phase::Keeping;
                                    emit(
                                        ctx,
                                        &c,
                                        &p,
                                        p.action.clone(),
                                        "browser.keep",
                                        BTreeMap::from([
                                            ("tab_id".into(), Value::Integer(tab.into())),
                                            ("why".into(), Value::Text(KEEP_REASON.into())),
                                        ]),
                                    )?;
                                    s.pending = Some(p);
                                    continue;
                                }
                                complete(ctx, &c, &p, Some(("permission_denied", false)))?;
                            }
                            Phase::Keeping => {
                                if e.payload
                                    .get("result")
                                    .and_then(Value::as_map)
                                    .is_some_and(Vec::is_empty)
                                {
                                    complete(ctx, &c, &p, None)?;
                                } else {
                                    complete(ctx, &c, &p, Some(("unavailable", true)))?;
                                }
                            }
                        }
                    } else {
                        s.pending = Some(p);
                    }
                }
            }
            for e in events {
                if s.router_seq.is_some_and(|n| e.seq <= n) {
                    continue;
                }
                let Some((mut p, url)) = assignment(e, &c, ctx.logical_time) else {
                    continue;
                };
                s.router_seq = Some(e.seq);
                let id = p.tuple["request"].as_text().unwrap().to_owned();
                if s.ledger.contains(&id) {
                    continue;
                }
                if s.ledger.len() == 128 {
                    return Err(HostError::ResourceExhausted);
                }
                s.ledger.push(id);
                if s.pending.is_some() {
                    complete(ctx, &c, &p, Some(("resource_exhausted", false)))?;
                    continue;
                }
                if !c.permits_url(&url) {
                    complete(ctx, &c, &p, Some(("permission_denied", false)))?;
                    continue;
                }
                p.action = ctx.next_id()?;
                emit(
                    ctx,
                    &c,
                    &p,
                    p.action.clone(),
                    "browser.open",
                    BTreeMap::from([
                        ("url".into(), Value::Text(url)),
                        ("task_label".into(), Value::Text(TASK_LABEL.into())),
                    ]),
                )?;
                ctx.timer(p.tuple["request"].as_text().unwrap(), p.deadline)?;
                s.pending = Some(p);
            }
        }
    }
    let raw = serde_json::to_vec(&s).map_err(|_| HostError::InvalidArgument)?;
    if raw.len() > 32768 {
        return Err(HostError::ResourceExhausted);
    }
    ctx.write_file(STATE_PATH, &raw)
}
#[coglet]
fn guest_handle<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    wake(ctx, events)
}
