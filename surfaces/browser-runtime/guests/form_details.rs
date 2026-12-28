//! Opt-in form disclosure. No model or page text is parsed as a disclosure request.
use crate::{act, inbox::json_file};
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const STATE: &str = "/data/form-details.json";
const SETTINGS: &str = "/code/settings.json";
const LIMIT: usize = 8192;
const AWAY: &str = "Your form-details store is unavailable. No details were sent to Chrome.";

/// Supplied by the owner's face, separately from page facts and model output.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Form {
    pub origin: String,
    pub fields: Vec<String>,
    /// The owner-approved ceiling for fields discovered on the page later.
    pub allowed_fields: Vec<String>,
}

#[derive(Default, Deserialize)]
struct Settings {
    form_details_store: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
struct State {
    pending: Vec<Pending>,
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
    at: u64,
    #[serde(default)]
    values: serde_json::Map<String, Value>,
    #[serde(default)]
    asked: Vec<String>,
    #[serde(default)]
    missing: Vec<String>,
    #[serde(default)]
    saving: bool,
}

fn field(field: &str) -> bool {
    matches!(field, "legal_name" | "preferred_name" | "birthday" | "emails" | "phones" | "employer" | "emergency_contact")
        || field.strip_prefix("addresses.").is_some_and(|rest| {
            let Some((kind, part)) = rest.split_once('.') else { return false };
            matches!(kind, "home" | "work" | "shipping" | "billing")
                && matches!(part, "line1" | "line2" | "city" | "region" | "postal_code" | "country")
        })
}

fn fields(fields: &[String]) -> bool {
    fields.len() <= 32 && fields.iter().enumerate().all(|(i, f)| field(f) && !fields[..i].contains(f))
}

fn valid(form: &Form) -> bool {
    // An origin, not a URL, path, query, fragment or a destination from page prose.
    let host = form.origin.strip_prefix("https://").unwrap_or_default();
    !host.is_empty() && host.bytes().all(|c| c.is_ascii_alphanumeric() || b".-:".contains(&c))
        && fields(&form.fields) && fields(&form.allowed_fields)
        && form.fields.iter().all(|f| form.allowed_fields.contains(f))
}

fn canonical(field: &str, value: &Value) -> bool {
    let text = |v: &Value| v.as_str().is_some_and(|s| !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control));
    match field {
        "birthday" => value.as_str().is_some_and(|s| {
            let bytes = s.as_bytes();
            bytes.len() == 10 && bytes[4] == b'-' && bytes[7] == b'-'
                && bytes.iter().enumerate().all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
                && s[5..7].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n))
                && s[8..].parse::<u8>().is_ok_and(|n| (1..=31).contains(&n))
        }),
        "emails" | "phones" => value.as_array().is_some_and(|a| !a.is_empty() && a.len() <= 8 && a.iter().all(text)),
        "emergency_contact" => value.as_object().is_some_and(|o| {
            !o.is_empty() && o.keys().all(|k| matches!(k.as_str(), "name" | "relationship" | "phone" | "email")) && o.values().all(text)
        }),
        _ => text(value),
    }
}

fn save<H: Host>(ctx: &mut Context<'_, H>, state: &State) -> Result<(), HostError> {
    ctx.write_file(STATE, &serde_json::to_vec(state).map_err(|_| HostError::InvalidArgument)?)
}

fn reply<H: Host>(ctx: &mut Context<'_, H>, manifest: &Value, p: &Pending, mut body: Value, cause: &Event) -> Result<(), HostError> {
    body["number"] = p.number.clone();
    act(ctx, manifest, "router.send", json!({"target_path": p.to, "kind": "cogent.answer", "correlation_id": "", "payload_json": body.to_string()}), cause)?;
    Ok(())
}

fn request<H: Host>(ctx: &mut Context<'_, H>, manifest: &Value, p: &mut Pending, kind: &str, mut body: Value, cause: &Event) -> Result<(), HostError> {
    let id = ctx.next_id()?;
    body["id"] = json!(id);
    p.request = id.clone();
    p.at = ctx.logical_time;
    act(ctx, manifest, "router.send", json!({"target_path": p.store, "kind": kind, "correlation_id": id, "payload_json": body.to_string()}), cause)?;
    ctx.timer(&id, ctx.logical_time.saturating_add(30_000_000))?;
    Ok(())
}

/// Called only after a Chrome handover for an owner-authorized form.
pub fn start<H: Host>(ctx: &mut Context<'_, H>, manifest: &Value, to: &str, number: Value, task: &Value, form: Form, cause: &Event) -> Result<Value, HostError> {
    if !valid(&form) {
        return Ok(json!({"say": "Those form fields or that destination are not allowed."}));
    }
    let settings: Settings = json_file(ctx, SETTINGS)?;
    let Some(store) = settings.form_details_store.filter(|s| s.starts_with('/') && s.len() <= 256) else {
        return Ok(json!({"say": "No form-details store is configured. Please choose a store in your Cogent settings."}));
    };
    let mut state: State = json_file(ctx, STATE)?;
    if state.pending.len() >= 16 {
        return Ok(json!({"say": "Too many forms are waiting. Please finish one first."}));
    }
    let mut p = Pending { id: task["id"].as_str().unwrap_or_default().into(), to: to.into(), number,
        task: task["task"].as_str().unwrap_or_default().into(), form, store, request: String::new(), at: 0,
        values: Default::default(), asked: vec![], missing: vec![], saving: false };
    let body = json!({"fields": p.form.fields, "purpose": {"kind": "fill_form", "origin": p.form.origin}});
    request(ctx, manifest, &mut p, "store.details", body, cause)?;
    state.pending.push(p);
    save(ctx, &state)?;
    Ok(Value::Null) // The store, not the language model, supplies the facts.
}

fn ready<H: Host>(ctx: &mut Context<'_, H>, manifest: &Value, p: &mut Pending, cause: &Event) -> Result<(), HostError> {
    p.request.clear();
    p.missing = p.form.fields.iter().filter(|f| !p.values.contains_key(*f)).cloned().collect();
    if !p.missing.is_empty() {
        if p.missing.iter().any(|f| p.asked.contains(f)) {
            return reply(ctx, manifest, p, json!({"say": "Those details are still missing. I will not guess or ask for them again."}), cause);
        }
        p.asked.extend(p.missing.clone());
        return reply(ctx, manifest, p, json!({"say": format!("Please provide {} as canonical JSON values. May I keep them in your store? Reply with a JSON object containing values and keep (true or false). Journal copies cannot reliably be removed.", p.missing.join(", "))}), cause);
    }
    let values: serde_json::Map<String, Value> = p.values.iter().filter(|(f, _)| p.form.fields.contains(f)).map(|(f, v)| (f.clone(), v.clone())).collect();
    let facts = json!({"form_details": {"origin": p.form.origin, "values": values}});
    if facts.to_string().len() > LIMIT {
        return reply(ctx, manifest, p, json!({"say": "The form details exceed the 8 KiB limit. No details were sent to Chrome."}), cause);
    }
    reply(ctx, manifest, p, json!({"chrome_task": {"id": p.id, "task": p.task, "facts": facts,
        "form": {"origin": p.form.origin, "allowed_fields": p.form.allowed_fields}}}), cause)
}

/// Intercepts structured store replies and same-task browser continuations. Page prose is ignored.
pub fn heard<H: Host>(ctx: &mut Context<'_, H>, manifest: &Value, from: &str, kind: &str, body: &Value, cause: &Event) -> Result<bool, HostError> {
    let mut state: State = json_file(ctx, STATE)?;
    if matches!(kind, "store.details_result" | "store.details_save_result") {
        let Some(at) = state.pending.iter().position(|p| p.store == from && body["id"] == p.request && !p.request.is_empty()) else { return Ok(true) };
        let p = &mut state.pending[at];
        if body["refused"] == true || body["unavailable"] == true {
            reply(ctx, manifest, p, json!({"say": "Your form-details store refused or could not provide the details. Nothing was sent to Chrome."}), cause)?;
            state.pending.remove(at);
        } else if p.saving {
            if body["saved"] != true {
                reply(ctx, manifest, p, json!({"say": "Your store did not confirm saving the details."}), cause)?;
            } else {
                p.saving = false;
                ready(ctx, manifest, p, cause)?;
            }
        } else {
            let values = body["values"].as_object();
            if let Some(values) = values.filter(|v| v.iter().all(|(f, v)| p.form.fields.contains(f) && canonical(f, v)) && body.to_string().len() <= LIMIT) {
                p.values.extend(values.clone());
                ready(ctx, manifest, p, cause)?;
            } else {
                reply(ctx, manifest, p, json!({"say": "Your form-details store returned invalid details. Nothing was sent to Chrome."}), cause)?;
                state.pending.remove(at);
            }
        }
        save(ctx, &state)?;
        return Ok(true);
    }
    if !matches!(kind, "cogent.ask" | "babybear.ask") { return Ok(false) }
    let done = &body["chrome_task_result"];
    if let Some(at) = state.pending.iter().position(|p| p.to == from && done["id"] == p.id) {
        let p = &mut state.pending[at];
        p.number = body["number"].clone();
        if let Some(missing) = done.get("missing_fields") {
            let requested = serde_json::from_value::<Vec<String>>(missing.clone()).ok();
            if let Some(requested) = requested.filter(|fs| fields(fs) && done["origin"] == p.form.origin && fs.iter().all(|f| p.form.allowed_fields.contains(f)) && p.request.is_empty()) {
                p.form.fields = requested;
                let body = json!({"fields": p.form.fields, "purpose": {"kind": "fill_form", "origin": p.form.origin}});
                request(ctx, manifest, p, "store.details", body, cause)?;
            } else {
                reply(ctx, manifest, p, json!({"say": "The page requested details outside this form's approved scope. Nothing more was shared."}), cause)?;
            }
            save(ctx, &state)?;
            return Ok(true);
        }
        state.pending.remove(at);
        save(ctx, &state)?;
        return Ok(false);
    }
    // The owner's next turn answers the one outstanding missing-field question. No LLM sees values.
    let Some(p) = state.pending.iter_mut().find(|p| p.to == from && !p.missing.is_empty() && p.request.is_empty()) else { return Ok(false) };
    if body["ask"]["seen"] == true { return Ok(true) }
    p.number = body["number"].clone();
    let answer = body["ask"]["text"].as_str().and_then(|s| serde_json::from_str::<Value>(s).ok());
    let Some(answer) = answer else {
        reply(ctx, manifest, p, json!({"say": "I could not read those details. Nothing was saved or sent."}), cause)?;
        return Ok(true);
    };
    let Some(values) = answer["values"].as_object().filter(|v| v.len() == p.missing.len() && v.iter().all(|(f, v)| p.missing.contains(f) && canonical(f, v)) && answer.to_string().len() <= LIMIT && answer["keep"].is_boolean()) else {
        reply(ctx, manifest, p, json!({"say": "Those details are invalid or outside the requested fields. Nothing was saved or sent."}), cause)?;
        return Ok(true);
    };
    p.values.extend(values.clone());
    p.missing.clear();
    if answer["keep"] == true {
        p.saving = true;
        let body = json!({"values": values, "source": "owner", "date": body["ask"]["time"], "recorded_at_us": ctx.logical_time});
        request(ctx, manifest, p, "store.details_save", body, cause)?;
    } else {
        ready(ctx, manifest, p, cause)?;
    }
    save(ctx, &state)?;
    Ok(true)
}

pub fn expire<H: Host>(ctx: &mut Context<'_, H>, manifest: &Value, cause: &Event) -> Result<(), HostError> {
    let mut state: State = json_file(ctx, STATE)?;
    for p in &state.pending {
        if !p.request.is_empty() && ctx.logical_time >= p.at.saturating_add(30_000_000) {
            reply(ctx, manifest, p, json!({"say": AWAY}), cause)?;
        }
    }
    state.pending.retain(|p| ctx.logical_time < p.at.saturating_add(30_000_000) || p.request.is_empty());
    save(ctx, &state)
}
