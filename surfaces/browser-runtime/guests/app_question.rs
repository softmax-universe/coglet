//! Cross-face requests use only existing router.send authorization. Presence grants nothing.
#[cfg(feature = "babybear")]
use crate::act;
#[cfg(feature = "babybear")]
use coglet_guest_rust::{Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
#[cfg(feature = "babybear")]
use serde_json::{Value, json};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub id: String,
    pub runtime_id: String,
    pub target_path: String,
    pub text: String,
}
impl Question {
    pub fn valid(&self) -> bool {
        let id = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        };
        id(&self.id)
            && id(&self.runtime_id)
            && !self.text.trim().is_empty()
            && self.text.len() <= 4000
            && self.target_path.starts_with("/user/")
            && self.target_path.ends_with("/babybear")
            && self.target_path.split('/').skip(1).all(id)
    }
}
#[cfg(feature = "babybear")]
#[derive(Default, Deserialize, Serialize)]
struct State {
    cogent: String,
    runtime_id: String,
    #[serde(default)]
    pending: Option<Question>,
    #[serde(default)]
    seen: Vec<String>,
}
#[cfg(feature = "babybear")]
const FILE: &str = "/data/app-question.json";
#[cfg(feature = "babybear")]
fn state<H: Host>(ctx: &mut Context<'_, H>) -> Result<State, HostError> {
    Ok(serde_json::from_slice(&ctx.read_file(FILE)?.unwrap_or_default()).unwrap_or_default())
}
#[cfg(feature = "babybear")]
fn save<H: Host>(ctx: &mut Context<'_, H>, s: &State) -> Result<(), HostError> {
    ctx.write_file(
        FILE,
        &serde_json::to_vec(s).map_err(|_| HostError::InvalidArgument)?,
    )
}
/// Returns true only for this protocol, leaving ordinary page chat untouched.
#[cfg(feature = "babybear")]
pub fn receive<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    event: &Event,
    payload: &Value,
) -> Result<bool, HostError> {
    if event.kind == "page.submit" && payload["target"] == "app-question" {
        let body: Value =
            serde_json::from_str(payload["text"].as_str().unwrap_or_default()).unwrap_or_default();
        let mut s = state(ctx)?;
        if let (Some(cogent), Some(runtime)) = (body["bind"].as_str(), body["runtime_id"].as_str())
        {
            if cogent.starts_with("/user/") && runtime.len() <= 128 {
                s.cogent = cogent.into();
                s.runtime_id = runtime.into();
                s.pending = None;
                save(ctx, &s)?;
            }
        } else if let Some(q) = s.pending.take_if(|q| body["id"] == q.id) {
            let answer = body["say"]
                .as_str()
                .unwrap_or("Athena could not complete the request.");
            if answer.len() <= 8000 {
                let args = json!({"target_path":s.cogent,"kind":"athena.answer","correlation_id":"","payload_json":json!({"id":q.id,"runtime_id":q.runtime_id,"say":answer}).to_string()});
                act(ctx, manifest, "router.send", args, event)?;
            }
            save(ctx, &s)?;
        }
        return Ok(true);
    }
    if event.kind != "router.message" || payload["kind"] != "athena.question" {
        return Ok(false);
    }
    let mut s = state(ctx)?;
    if payload["sender_path"] != s.cogent || s.cogent.is_empty() {
        return Ok(true);
    }
    let Ok(q) =
        serde_json::from_str::<Question>(payload["payload_json"].as_str().unwrap_or_default())
    else {
        return Ok(true);
    };
    if !q.valid() || q.runtime_id != s.runtime_id || s.pending.is_some() || s.seen.contains(&q.id) {
        return Ok(true);
    }
    s.seen.push(q.id.clone());
    if s.seen.len() > 32 {
        s.seen.remove(0);
    }
    s.pending = Some(q.clone());
    save(ctx, &s)?;
    let args = json!({"target":"babybear","text":json!({"app_question":q}).to_string()});
    act(ctx, manifest, "page.render", args, event)?;
    Ok(true)
}
