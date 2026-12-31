//! Opt-in bounded form disclosure. Page prose and model text cannot request fields.
use crate::{act, inbox::json_file};
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
const STATE: &str = "/data/form-details.json";
const LIMIT: usize = 8192;
/// The store gives each of its repository calls 45 seconds, and a save makes two.
const STORE_WAIT: u64 = 100_000_000;
const CLOSED_WAIT: u64 = 300_000_000;
const STILL_MISSING: &str = "Those details are still missing. I will not guess or ask again.";
const FACTS_TOO_LARGE: &str =
    "The form details exceed the 8 KiB limit. Nothing was sent to Chrome.";
const TASK_TOO_LARGE: &str = "The form task is too large to pass to Chrome. Nothing was sent.";
const STORE_REFUSED: &str =
    "Your form-details store refused or could not provide the details. Nothing was sent to Chrome.";
const SAVE_FAILED: &str = "Your store did not confirm saving the details.";
const INVALID_DETAILS: &str = "Your store returned invalid form details. Nothing was shared.";
const OUT_OF_SCOPE: &str =
    "The page requested details outside this form's approved scope. Nothing more was shared.";
const NOT_WAITING: &str = "This form is not waiting for details. Nothing more was saved or sent.";
const AWAY: &str = "Your form-details store is unavailable. No details were sent to Chrome.";
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Form {
    pub origin: String,
    pub fields: Vec<String>,
    pub allowed_fields: Vec<String>,
}
#[derive(Default, Deserialize, Serialize)]
struct State {
    pending: Vec<Pending>,
    #[serde(default)]
    /// Faces whose last form closed, newest last.
    expired_faces: Vec<String>,
    /// Close times only; older saved closures without times are not guarded.
    #[serde(default)]
    closed_at: std::collections::BTreeMap<String, u64>,
}
impl State {
    fn close(&mut self, at: usize, now: u64) -> Pending {
        let p = self.pending.remove(at);
        self.close_face(&p.to, now);
        p
    }
    fn close_face(&mut self, to: &str, now: u64) {
        self.expired_faces.retain(|face| face != to);
        self.expired_faces.push(to.into());
        let old = self.expired_faces.len().saturating_sub(16);
        self.expired_faces.drain(..old);
        self.closed_at
            .retain(|face, _| self.expired_faces.contains(face));
        self.closed_at.insert(to.into(), now);
    }
}
#[derive(Deserialize, Serialize)]
struct Pending {
    id: String,
    to: String,
    number: Value,
    task: String,
    form: Form,
    store: String,
    request: String,
    #[serde(default)]
    send: String,
    at: u64,
    values: serde_json::Map<String, Value>,
    asked: Vec<String>,
    missing: Vec<String>,
    saving: bool,
    /// Times the browser asked for more, which it does twice at most.
    rounds: u8,
    #[serde(default)]
    stores: Vec<crate::attached_stores::Store>,
    #[serde(default)]
    queries: Vec<Query>,
    #[serde(default)]
    conflicts: std::collections::BTreeMap<String, Vec<(String, Value)>>,
}
#[derive(Deserialize, Serialize)]
struct Query {
    #[serde(default)]
    send: String,
    #[serde(default)]
    failed: bool,
    name: String,
    path: String,
    id: String,
    done: bool,
    values: serde_json::Map<String, Value>,
}
/// The fields of the store that `store: details` reads and writes.
#[rustfmt::skip]
const FIELDS: [&str; 14] = [
    "name.legal", "name.preferred", "birthday", "email.personal", "email.work", "phone.mobile",
    "phone.work", "address.home", "address.work", "address.shipping", "address.billing",
    "employer", "job_title", "emergency_contact",
];
fn fields(fs: &[String]) -> bool {
    fs.iter()
        .enumerate()
        .all(|(i, f)| FIELDS.contains(&f.as_str()) && !fs[..i].contains(f))
}
pub fn valid(f: &Form) -> bool {
    let host = f.origin.strip_prefix("https://").unwrap_or_default();
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
        && fields(&f.fields)
        && fields(&f.allowed_fields)
        && f.fields.iter().all(|s| f.allowed_fields.contains(s))
}
/// The store's shapes, so that it seldom refuses what the person typed.
fn canonical(f: &str, v: &Value) -> bool {
    let text = |v: &Value| {
        v.as_str().is_some_and(|s| {
            !s.trim().is_empty() && s.len() <= 300 && !s.chars().any(char::is_control)
        })
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let phone = |v: &Value| {
        v.as_str()
            .and_then(|s| s.strip_prefix('+'))
            .is_some_and(|d| (7..=15).contains(&d.len()) && !d.starts_with('0') && digits(d))
    };
    // Exactly these keys.
    let object = |keys: &[&str]| {
        v.as_object()
            .filter(|o| o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k)))
    };
    match f {
        "birthday" => v.as_str().is_some_and(|s| {
            let parts: Vec<&str> = s.split('-').collect();
            parts.iter().map(|p| p.len()).eq([4, 2, 2])
                && parts.iter().all(|p| digits(p))
                && ("01"..="12").contains(&parts[1])
                && ("01"..="31").contains(&parts[2])
        }),
        "phone.mobile" | "phone.work" => phone(v),
        "email.personal" | "email.work" => {
            text(v)
                && v.as_str().is_some_and(|s| {
                    !s.contains(char::is_whitespace)
                        && s.split('@').count() == 2
                        && s.split('@').all(|p| !p.is_empty())
                })
        }
        "emergency_contact" => object(&["name", "relation", "phone"])
            .is_some_and(|o| text(&o["name"]) && text(&o["relation"]) && phone(&o["phone"])),
        f if f.starts_with("address.") => {
            object(&["line1", "line2", "city", "region", "postal_code", "country"]).is_some_and(
                |o| {
                    o.iter()
                        .all(|(k, v)| (k == "line2" && v.is_null()) || text(v))
                        && o["country"].as_str().is_some_and(|c| {
                            c.len() == 2 && c.bytes().all(|b| b.is_ascii_uppercase())
                        })
                },
            )
        }
        _ => text(v),
    }
}
/// Store fields that can answer a browser's autocomplete name, the preferred one first.
fn stored(field: &str, part: Option<&str>) -> &'static [&'static str] {
    const ADDRESSES: [&str; 4] = [
        "address.home",
        "address.work",
        "address.shipping",
        "address.billing",
    ];
    match field {
        "name" | "given-name" | "additional-name" | "family-name" => {
            &["name.legal", "name.preferred"]
        }
        "email" => &["email.personal", "email.work"],
        "tel" | "tel-national" => &["phone.mobile", "phone.work"],
        "street-address" | "address-line1" | "address-line2" | "address-level1"
        | "address-level2" | "postal-code" | "country" | "country-name" => match part {
            Some("shipping") => &ADDRESSES[2..3],
            Some("billing") => &ADDRESSES[3..],
            _ => &ADDRESSES,
        },
        "bday" | "bday-day" | "bday-month" | "bday-year" => &["birthday"],
        "organization" => &["employer"],
        "organization-title" => &["job_title"],
        _ => &[],
    }
}
/// The approved fields for what the browser left empty, without those the person skipped.
fn wanted(p: &Pending, rows: &[Value]) -> Vec<String> {
    let mut found: Vec<String> = vec![];
    for row in rows {
        let field = row["field"].as_str().unwrap_or_default();
        let names = stored(field, row["part"].as_str()).iter();
        let approved: Vec<String> = names
            .map(|f| f.to_string())
            .filter(|f| p.form.allowed_fields.contains(f))
            .collect();
        let known = approved.iter().find(|f| p.values.contains_key(*f));
        let unasked = || {
            approved
                .first()
                .filter(|_| !approved.iter().any(|f| p.asked.contains(f)))
        };
        if let Some(f) = known.or_else(unasked)
            && !found.contains(f)
        {
            found.push(f.clone());
        }
    }
    found
}
fn save<H: Host>(ctx: &mut Context<'_, H>, s: &State) -> Result<(), HostError> {
    ctx.write_file(
        STATE,
        &serde_json::to_vec(s).map_err(|_| HostError::InvalidArgument)?,
    )
}
fn reply<H: Host>(
    ctx: &mut Context<'_, H>,
    m: &Value,
    p: &Pending,
    mut b: Value,
    e: &Event,
) -> Result<(), HostError> {
    b["number"] = p.number.clone();
    b["form_details_delivery"] = json!(ctx.next_id()?);
    // Tells Babybear whether this form now waits for a structured answer.
    if b.get("form_details_waiting").is_none() {
        b["form_details_waiting"] = json!(false);
    }
    act(
        ctx,
        m,
        "router.send",
        json!({"target_path":p.to,"kind":"cogent.answer","correlation_id":"","payload_json":b.to_string()}),
        e,
    )?;
    Ok(())
}
fn say<H: Host>(
    ctx: &mut Context<'_, H>,
    m: &Value,
    p: &Pending,
    text: &str,
    e: &Event,
) -> Result<(), HostError> {
    reply(ctx, m, p, json!({"say":text}), e)
}
fn request<H: Host>(
    ctx: &mut Context<'_, H>,
    m: &Value,
    p: &mut Pending,
    mut b: Value,
    e: &Event,
) -> Result<(), HostError> {
    let id = ctx.next_id()?;
    b["id"] = json!(id);
    p.request = id.clone();
    p.at = ctx.logical_time;
    p.send = act(
        ctx,
        m,
        "router.send",
        json!({"target_path":p.store,"kind":"store.ask","correlation_id":id,"payload_json":b.to_string()}),
        e,
    )?;
    ctx.timer(&id, ctx.logical_time.saturating_add(STORE_WAIT))
}
fn lookup<H: Host>(
    ctx: &mut Context<'_, H>,
    m: &Value,
    p: &mut Pending,
    e: &Event,
) -> Result<(), HostError> {
    p.queries.clear();
    p.conflicts.clear();
    let fit = |s: &crate::attached_stores::Store| {
        let usage = s.usage.to_ascii_lowercase();
        p.form
            .fields
            .iter()
            .filter(|field| {
                field.split(['.', '_']).any(|word| {
                    usage
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|w| w == word)
                })
            })
            .count()
    };
    let mut ordered: Vec<_> = p.stores.iter().collect();
    ordered.sort_by_key(|s| std::cmp::Reverse(fit(s)));
    // Old pending forms keep their original destination when resumed.
    if p.stores.is_empty() {
        let body = json!({"store":"details","fields":p.form.fields,"purpose":"form"});
        return request(ctx, m, p, body, e);
    }
    for store in ordered {
        let id = ctx.next_id()?;
        let body = json!({"store":"details","id":id,"fields":p.form.fields,"purpose":"form"});
        let send = act(
            ctx,
            m,
            "router.send",
            json!({"target_path":store.path,"kind":"store.ask","correlation_id":id,"payload_json":body.to_string()}),
            e,
        )?;
        p.queries.push(Query {
            send,
            failed: false,
            name: store.name.clone(),
            path: store.path.clone(),
            id,
            done: false,
            values: Default::default(),
        });
    }
    p.at = ctx.logical_time;
    p.request = p.queries[0].id.clone();
    ctx.timer(&p.request, p.at.saturating_add(STORE_WAIT))
}
#[allow(clippy::too_many_arguments)]
pub fn start<H: Host>(
    ctx: &mut Context<'_, H>,
    m: &Value,
    to: &str,
    number: Value,
    task: &Value,
    form: Form,
    e: &Event,
) -> Result<Value, HostError> {
    if !valid(&form) {
        return Ok(json!({"say":"Those form fields or that destination are not allowed."}));
    }
    let stores: Vec<_> = crate::attached_stores::configured(ctx)?
        .into_iter()
        .filter(|s| s.details)
        .collect();
    let Some(store) = stores.first().map(|s| s.path.clone()) else {
        return Ok(
            json!({"say":"No form-details store is configured. Please choose a store in your Cogent settings."}),
        );
    };
    let mut state: State = json_file(ctx, STATE)?;
    if state.pending.iter().any(|p| p.to == to) {
        return Ok(json!({"say":"Please finish or cancel the current form first."}));
    }
    if state.pending.len() >= 16 {
        return Ok(json!({"say":"Too many forms are waiting. Please finish one first."}));
    }
    state.expired_faces.retain(|face| face != to);
    state.closed_at.remove(to);
    let mut p = Pending {
        id: task["id"].as_str().unwrap_or_default().into(),
        // Keep the destination, form selection and owner constraints across continuations.
        // Store and owner-supplied detail values are added only to facts in ready().
        task: task["task"].as_str().unwrap_or_default().into(),
        to: to.into(),
        number,
        form,
        store,
        request: String::new(),
        send: String::new(),
        at: 0,
        values: Default::default(),
        asked: vec![],
        missing: vec![],
        saving: false,
        rounds: 0,
        stores,
        queries: vec![],
        conflicts: Default::default(),
    };
    lookup(ctx, m, &mut p, e)?;
    state.pending.push(p);
    save(ctx, &state)?;
    Ok(Value::Null)
}
#[derive(PartialEq)]
enum Ready {
    Pending,
    Terminal,
}
fn ready<H: Host>(
    ctx: &mut Context<'_, H>,
    m: &Value,
    p: &mut Pending,
    e: &Event,
) -> Result<Ready, HostError> {
    p.request.clear();
    p.send.clear();
    p.at = ctx.logical_time;
    let timer = ctx.next_id()?;
    ctx.timer(&timer, p.at.saturating_add(300_000_000))?;
    p.missing = p
        .form
        .fields
        .iter()
        .filter(|f| !p.values.contains_key(*f) || p.conflicts.contains_key(*f))
        .cloned()
        .collect();
    if !p.missing.is_empty() {
        if p.missing.iter().any(|f| p.asked.contains(f)) {
            say(ctx, m, p, STILL_MISSING, e)?;
            return Ok(Ready::Terminal);
        }
        p.asked.extend(p.missing.clone());
        reply(
            ctx,
            m,
            p,
            json!({"form_details_waiting":true,"say":format!("Please provide {} as canonical JSON values. May I keep them in your store? Reply with a JSON object containing values and keep (true or false); for retention also name one store with store. Conflicting fields need your choice: use choices mapping each field to a store name, or supply your own value. Available stores and conflict sources: {}; omit fields to skip them. Dates are YYYY-MM-DD and phones like +12025550123; an address has line1, line2 (or null), city, region, postal_code and a two-letter country; an emergency contact has name, relation and phone. Say Cancel to stop. This form expires after five minutes. Journal copies cannot reliably be removed.",p.missing.join(", "), choices(p))}),
            e,
        )?;
        return Ok(Ready::Pending);
    }
    let values: serde_json::Map<String, Value> = p
        .values
        .iter()
        .filter(|(f, _)| p.form.fields.contains(f))
        .map(|(f, v)| (f.clone(), v.clone()))
        .collect();
    let facts = json!({"form_details":{"origin":p.form.origin,"values":values}});
    if facts.to_string().len() > LIMIT {
        say(ctx, m, p, FACTS_TOO_LARGE, e)?;
        return Ok(Ready::Terminal);
    }
    let body = json!({"chrome_task":{"id":p.id,"task":p.task,"facts":facts,"form":{"origin":p.form.origin,"allowed_fields":p.form.allowed_fields}}});
    // Babybear forwards exactly this object to page.render (16,000 bytes).
    if body.to_string().len() > 16_000 {
        say(ctx, m, p, TASK_TOO_LARGE, e)?;
        return Ok(Ready::Terminal);
    }
    reply(ctx, m, p, body, e)?;
    Ok(Ready::Pending)
}
fn choices(p: &Pending) -> String {
    let names: Vec<_> = p.stores.iter().map(|s| s.name.as_str()).collect();
    let conflicts: Vec<_> = p
        .conflicts
        .iter()
        .map(|(f, vs)| {
            (
                f,
                vs.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
            )
        })
        .collect();
    json!({"stores":names,"conflicts":conflicts}).to_string()
}
/// Merge only after every store has answered or timed out. Arrival order is irrelevant.
fn merged(p: &mut Pending) {
    for field in &p.form.fields {
        // Previously selected values (in particular the person's) remain authoritative.
        if p.values.contains_key(field) {
            continue;
        }
        let candidates: Vec<_> = p
            .queries
            .iter()
            .filter_map(|q| q.values.get(field).map(|v| (q.name.clone(), v.clone())))
            .collect();
        if let Some((_, first)) = candidates.first() {
            if candidates.iter().any(|(_, v)| v != first) {
                p.conflicts.insert(field.clone(), candidates);
            } else {
                p.values.insert(field.clone(), first.clone());
            }
        }
    }
    p.queries.clear();
}
pub fn cancelled(b: &Value) -> bool {
    b["ask"]["seen"] != true
        && b["ask"]["text"].as_str().is_some_and(|s| {
            s.trim()
                .trim_matches(|c: char| c.is_ascii_punctuation())
                .trim()
                .eq_ignore_ascii_case("cancel")
        })
}
/// Whether what looks like details from `from` must not reach the model: a form of theirs
/// waits for details, or closed a moment ago.
pub fn guards<H: Host>(ctx: &mut Context<'_, H>, from: &str) -> Result<bool, HostError> {
    let state: State = json_file(ctx, STATE)?;
    let closed = state.closed_at.get(from);
    Ok(state.pending.iter().any(|p| p.to == from)
        || closed.is_some_and(|at| ctx.logical_time < at.saturating_add(CLOSED_WAIT)))
}
/// Cancellation before model handover has no Pending yet, but needs the same late-answer guard.
pub fn close_face<H: Host>(ctx: &mut Context<'_, H>, from: &str) -> Result<(), HostError> {
    let mut state: State = json_file(ctx, STATE)?;
    state.close_face(from, ctx.logical_time);
    save(ctx, &state)
}
/// Whether a form of this face is under way.
pub fn pending<H: Host>(ctx: &mut Context<'_, H>, from: &str) -> Result<bool, HostError> {
    let state: State = json_file(ctx, STATE)?;
    Ok(state.pending.iter().any(|p| p.to == from))
}
pub fn heard<H: Host>(
    ctx: &mut Context<'_, H>,
    m: &Value,
    from: &str,
    kind: &str,
    b: &Value,
    e: &Event,
) -> Result<bool, HostError> {
    // Cancellation must retire this face before expiry can dispatch partial results.
    if matches!(kind, "cogent.ask" | "babybear.ask") && cancelled(b) {
        let mut state: State = json_file(ctx, STATE)?;
        if let Some(at) = state.pending.iter().position(|p| p.to == from) {
            let mut p = state.close(at, ctx.logical_time);
            p.number = b["number"].clone();
            let text = "The form was cancelled. No more details will be shared.";
            say(ctx, m, &p, text, e)?;
            save(ctx, &state)?;
            return Ok(true);
        }
    }
    // Timers may be delivered after messages: expiry is checked at acceptance too.
    expire(ctx, m, e)?;
    let mut state: State = json_file(ctx, STATE)?;
    if kind == "store.result" {
        if let Some(at) = state.pending.iter().position(|p| {
            p.queries
                .iter()
                .any(|q| q.path == from && b["id"] == q.id && !q.done)
        }) {
            let p = &mut state.pending[at];
            let q = p
                .queries
                .iter_mut()
                .find(|q| q.path == from && b["id"] == q.id && !q.done)
                .unwrap();
            q.done = true;
            if ctx.logical_time < p.at.saturating_add(STORE_WAIT)
                && b["error"].is_null()
                && b.to_string().len() <= LIMIT
                && let Some(values) = b["values"].as_object().filter(|v| {
                    v.iter()
                        .all(|(f, v)| p.form.fields.contains(f) && canonical(f, v))
                })
            {
                q.values = values.clone();
            }
            if p.queries.iter().all(|q| q.done) {
                merged(p);
                if ready(ctx, m, p, e)? == Ready::Terminal {
                    state.close(at, ctx.logical_time);
                }
            }
            save(ctx, &state)?;
            return Ok(true);
        }
        // A duplicate or forged reply cannot fall through to the legacy/save path.
        if state
            .pending
            .iter()
            .any(|p| !p.queries.is_empty() && b["id"] == p.request)
        {
            return Ok(true);
        }
        let Some(at) = state
            .pending
            .iter()
            .position(|p| p.store == from && b["id"] == p.request && !p.request.is_empty())
        else {
            return Ok(true);
        };
        if ctx.logical_time >= state.pending[at].at.saturating_add(STORE_WAIT) {
            expire(ctx, m, e)?;
            return Ok(true);
        }
        let p = &mut state.pending[at];
        p.send.clear();
        let failed = !b["error"].is_null();
        let values = b["values"].as_object().filter(|v| {
            b.to_string().len() <= LIMIT
                && v.iter()
                    .all(|(f, v)| p.form.fields.contains(f) && canonical(f, v))
        });
        // A save that worked answers with the new revision and commit.
        if p.saving && (failed || !b["revision"].is_string() || !b["commit"].is_string()) {
            say(ctx, m, p, SAVE_FAILED, e)?;
            state.close(at, ctx.logical_time);
        } else if failed {
            say(ctx, m, p, STORE_REFUSED, e)?;
            state.close(at, ctx.logical_time);
        } else if p.saving || values.is_some() {
            if !p.saving {
                // A continuation may read older store data. Values already selected for
                // this form, especially the person's unsaved answers, take precedence.
                for (field, value) in values.cloned().unwrap_or_default() {
                    p.values.entry(field).or_insert(value);
                }
            }
            p.saving = false;
            if ready(ctx, m, p, e)? == Ready::Terminal {
                state.close(at, ctx.logical_time);
            }
        } else {
            say(ctx, m, p, INVALID_DETAILS, e)?;
            state.close(at, ctx.logical_time);
        }
        save(ctx, &state)?;
        return Ok(true);
    }
    if !matches!(kind, "cogent.ask" | "babybear.ask") {
        return Ok(false);
    }
    let done = &b["chrome_task_result"];
    if let Some(at) = state
        .pending
        .iter()
        .position(|p| p.to == from && done["id"] == p.id)
    {
        let p = &mut state.pending[at];
        p.number = b["number"].clone();
        // What the browser left empty comes beside its outcome, which the person gets if
        // nothing approved can be added.
        let left = &done["missing"];
        let next = left["fields"]
            .as_array()
            .filter(|_| left["origin"] == p.form.origin && p.rounds < 2 && p.request.is_empty())
            .map(|rows| wanted(p, rows))
            .filter(|fs| !fs.is_empty());
        // The older form of the same, which has no outcome beside it.
        let legacy = done.get("missing_fields").filter(|_| left.is_null());
        let next = match legacy {
            Some(missing) => serde_json::from_value::<Vec<String>>(missing.clone())
                .ok()
                .filter(|fs| {
                    p.rounds < 2
                        && fields(fs)
                        && done["origin"] == p.form.origin
                        && fs.iter().all(|f| p.form.allowed_fields.contains(f))
                        && p.request.is_empty()
                }),
            None => next,
        };
        if let Some(fs) = next {
            p.form.fields = fs;
            p.rounds = p.rounds.saturating_add(1);
            lookup(ctx, m, p, e)?;
            save(ctx, &state)?;
            return Ok(true);
        }
        if legacy.is_some() {
            say(ctx, m, p, OUT_OF_SCOPE, e)?;
            state.close(at, ctx.logical_time);
            save(ctx, &state)?;
            return Ok(true);
        }
        state.close(at, ctx.logical_time);
        save(ctx, &state)?;
        return Ok(false);
    }
    // Apply the same fail-closed recognition after every terminal outcome.
    let closed = state
        .closed_at
        .get(from)
        .is_some_and(|at| ctx.logical_time < at.saturating_add(CLOSED_WAIT));
    let late_answer = !state.pending.iter().any(|p| p.to == from)
        && closed
        && b["ask"]["seen"] != true
        && b["ask"]["text"]
            .as_str()
            .is_some_and(crate::talk::detail_answer);
    // A continuation for a form this face had must not reach the model, which
    // would claim that nothing was sent.
    let late_fields = done.get("missing_fields").is_some()
        && (closed || state.pending.iter().any(|p| p.to == from));
    if late_fields || late_answer {
        act(
            ctx,
            m,
            "router.send",
            json!({"target_path":from,"kind":"cogent.answer",
            "correlation_id":"", "payload_json":json!({"number":b["number"],
                "say":"That form expired or is no longer pending. Please start it again if needed."}).to_string()}),
            e,
        )?;
        return Ok(true);
    }
    let Some(at) = state.pending.iter().position(|p| p.to == from) else {
        return Ok(false);
    };
    if b.get("ask").is_none() || b["ask"]["seen"] == true {
        return Ok(false);
    }
    let text = b["ask"]["text"].as_str().unwrap_or_default();
    if !crate::talk::detail_answer(text) {
        return Ok(false);
    }
    // Recognizable answers fail closed even when truncated, fenced or malformed.
    let answer = (text.len() <= LIMIT)
        .then(|| serde_json::from_str::<Value>(text).ok())
        .flatten()
        .unwrap_or_default();
    let p = &mut state.pending[at];
    p.number = b["number"].clone();
    if p.missing.is_empty() || !p.request.is_empty() {
        // Null leaves Babybear's wait as it is: a duplicate answer does not end it.
        let notice = json!({"say":NOT_WAITING,"form_details_waiting":null});
        reply(ctx, m, p, notice, e)?;
        return Ok(true);
    }
    let supplied = answer["values"].as_object().cloned().unwrap_or_default();
    let mut answer = answer;
    if let Some(selected) = answer["choices"].as_object().cloned() {
        if !answer["values"].is_object() {
            answer["values"] = json!({});
        }
        for (field, name) in selected {
            if let Some(value) = p
                .conflicts
                .get(&field)
                .and_then(|vs| vs.iter().find(|(n, _)| name == *n))
                .map(|(_, v)| v.clone())
            {
                answer["values"]
                    .as_object_mut()
                    .unwrap()
                    .entry(field)
                    .or_insert(value);
            } else {
                reply(
                    ctx,
                    m,
                    p,
                    json!({"form_details_waiting":true,"say":"Choose a listed store for each conflicting field, or supply values. Nothing was saved or sent."}),
                    e,
                )?;
                return Ok(true);
            }
        }
    }
    // With several stores, consent alone cannot choose a retention destination.
    if answer["keep"] == true
        && !supplied.is_empty()
        && (p.stores.len() > 1 || answer.get("store").is_some())
        && !p.stores.iter().any(|s| answer["store"] == s.name)
    {
        reply(
            ctx,
            m,
            p,
            json!({"form_details_waiting":true,"say":format!("Name one store for retention, or set keep to false. {}", choices(p))}),
            e,
        )?;
        return Ok(true);
    }
    let Some(values) = answer["values"].as_object().filter(|v| {
        answer.to_string().len() <= LIMIT
            && answer["keep"].is_boolean()
            && v.iter()
                .all(|(f, v)| p.missing.contains(f) && canonical(f, v))
    }) else {
        reply(
            ctx,
            m,
            p,
            json!({"form_details_waiting":true,"say":"Those details are invalid or outside the requested fields. Nothing was saved or sent. Say Cancel to stop."}),
            e,
        )?;
        return Ok(true);
    };
    // Omitted fields are explicitly skipped, not guessed or asked again.
    p.form
        .fields
        .retain(|f| !p.missing.contains(f) || values.contains_key(f));
    p.values.extend(values.clone());
    p.missing.clear();
    p.conflicts.clear();
    if answer["keep"] == true && !supplied.is_empty() {
        if let Some(store) = p.stores.iter().find(|s| answer["store"] == s.name) {
            p.store = store.path.clone();
        }
        p.saving = true;
        let body = json!({"store":"details_save","values":supplied,"source":"person_said"});
        request(ctx, m, p, body, e)?;
    } else if ready(ctx, m, p, e)? == Ready::Terminal {
        state.close(at, ctx.logical_time);
    }
    save(ctx, &state)?;
    Ok(true)
}
pub fn expire<H: Host>(ctx: &mut Context<'_, H>, m: &Value, e: &Event) -> Result<(), HostError> {
    let mut state: State = json_file(ctx, STATE)?;
    let now = ctx.logical_time;
    for at in (0..state.pending.len()).rev() {
        let p = &mut state.pending[at];
        if !p.queries.is_empty() && now >= p.at.saturating_add(STORE_WAIT) {
            merged(p);
            if ready(ctx, m, p, e)? == Ready::Terminal {
                state.close(at, now);
            }
        }
    }
    let expired = |p: &Pending| {
        now >= p.at.saturating_add(if p.request.is_empty() {
            300_000_000
        } else {
            STORE_WAIT
        })
    };
    for p in state.pending.iter().filter(|p| expired(p)) {
        let say = if !p.request.is_empty() {
            AWAY
        } else if p.missing.is_empty() {
            "The wait for browser details expired. The form may still be running or have finished. Check Chrome before starting it again; no further details will be sent."
        } else {
            "The pending form expired. Please start it again if needed."
        };
        reply(ctx, m, p, json!({"say":say}), e)?;
    }
    for at in (0..state.pending.len()).rev() {
        if expired(&state.pending[at]) {
            state.close(at, ctx.logical_time);
        }
    }
    if !state.pending.is_empty() || ctx.read_file(STATE)?.is_some() {
        save(ctx, &state)?;
    }
    Ok(())
}
#[cfg(test)]
#[path = "form_details_tests.rs"]
mod tests;

#[path = "form_details_send.rs"]
mod sends;
pub use sends::{came_back, waiting};
