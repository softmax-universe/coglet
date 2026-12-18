//! The smallest cogent an AIDE 2 app can talk to, as one deterministic coglet. No model.
//!
//! It shows what the adapter leaves to a coglet: the thread, its history, repeated requests, and
//! which app an answer belongs to. `/act <actuator> <json>` uses an actuator, `/see <sensor>` tells its
//! last reading, and other text is echoed.
use ciborium::Value;
use coglet_guest_rust::{Action, Context, Event, Host, HostError, coglet};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};

pub const ID: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const STATE: &str = "/data/aide.json";
const INBOX: &str = "/data/inbox.jsonl";
const THREAD: &str = "main";
const TIMEOUT_US: u64 = 20_000_000;

#[derive(Default, Serialize, Deserialize)]
struct State {
    apps: BTreeSet<String>,
    messages: Vec<Json>,
    /// The `seq` each `chat.send` was given, by request id: a repeat gets the same answer.
    sent: BTreeMap<String, u64>,
    /// `act` calls in flight, by correlation id, and when to stop waiting: if the adapter or the
    /// runtime restarts meanwhile, no outcome comes.
    acting: BTreeMap<String, u64>,
    inbox_read: usize,
    /// The last reading of each sensor. Saying something for each would cost a step per app.
    seen: BTreeMap<String, Json>,
}

struct Cogent<'c, 'h, H: Host> {
    ctx: &'c mut Context<'h, H>,
    state: State,
}

fn field<'a>(payload: &'a BTreeMap<String, Value>, key: &str) -> Result<&'a str, HostError> {
    payload
        .get(key)
        .and_then(Value::as_text)
        .ok_or(HostError::InvalidArgument)
}

fn json(text: &str) -> Result<Json, HostError> {
    serde_json::from_str(text).map_err(|_| HostError::InvalidArgument)
}

impl<H: Host> Cogent<'_, '_, H> {
    /// Returns the correlation id that the action's outcome will carry.
    fn emit(&mut self, capability: &str, args: &[(&str, Value)]) -> Result<String, HostError> {
        let id = self.ctx.next_id()?;
        let deadline = self.ctx.logical_time.checked_add(TIMEOUT_US);
        self.ctx.emit(&Action {
            id: id.clone(),
            coglet: ID.into(),
            capability: capability.into(),
            args: args.iter().map(|(k, v)| ((*k).into(), v.clone())).collect(),
            deadline: deadline.ok_or(HostError::InvalidArgument)?,
            correlation_id: id.clone(),
        })?;
        Ok(id)
    }

    fn reply(&mut self, app: &str, id: &str, answer: Result<Json, Json>) -> Result<(), HostError> {
        let ok = answer.is_ok();
        let body = answer.unwrap_or_else(|error| error).to_string();
        let args = [
            ("app", app.into()),
            ("id", id.into()),
            ("ok", ok.into()),
            ("body_json", body.into()),
        ];
        self.emit("aide.reply", &args).map(drop)
    }

    fn call(&mut self, method: &str, app: &str, params: &Json) -> Result<String, HostError> {
        let args = [
            ("app", app.into()),
            ("params_json", params.to_string().into()),
        ];
        self.emit(&format!("aide.{method}"), &args)
    }

    fn say(&mut self, role: &str, text: &str) -> Result<u64, HostError> {
        let seq = self.state.messages.len() as u64 + 1;
        let message = json!({"seq": seq, "role": role, "text": text});
        self.state.messages.push(message.clone());
        let params = json!({"thread": THREAD, "message": message});
        for app in self.state.apps.clone() {
            self.call("chat_message", &app, &params)?;
        }
        Ok(seq)
    }

    fn request(&mut self, payload: &BTreeMap<String, Value>) -> Result<(), HostError> {
        let (app, id) = (field(payload, "app")?, field(payload, "id")?);
        let params = json(field(payload, "params_json")?)?;
        match field(payload, "method")? {
            "hello" => {
                self.state.apps.insert(app.into());
                let last = self.state.messages.len();
                let chat = json!({"chat": {"thread": THREAD, "last_seq": last, "busy": false}});
                self.reply(app, id, Ok(chat))?;
                // The adapter takes 64 calls at a time, and each answer costs a step.
                for sensor in params["sensors"].as_array().into_iter().flatten().take(32) {
                    if let (Some(name), true) =
                        (sensor["name"].as_str(), sensor["subscribe"].is_object())
                    {
                        self.call("subscribe", app, &json!({"sensor": name}))?;
                    }
                }
            }
            "chat.send" => {
                let text = params["text"].as_str().unwrap_or_default();
                let known = self.state.sent.get(id).copied();
                let seq = match known {
                    Some(seq) => seq,
                    None => self.say("user", text)?,
                };
                self.reply(app, id, Ok(json!({"thread": THREAD, "seq": seq})))?;
                if known.is_some() {
                    return Ok(());
                }
                self.state.sent.insert(id.into(), seq);
                if let Some((actuator, args)) = text
                    .strip_prefix("/act ")
                    .and_then(|rest| rest.split_once(' '))
                {
                    let Ok(args) = json(args) else {
                        self.say("cogent", "those arguments are not JSON")?;
                        return Ok(());
                    };
                    let params = json!({"actuator": actuator, "args": args});
                    let call = self.call("act", app, &params)?;
                    let given_up = self.ctx.logical_time.saturating_add(2 * TIMEOUT_US);
                    self.state.acting.insert(call, given_up);
                } else if let Some(sensor) = text.strip_prefix("/see ") {
                    let seen = self.state.seen.get(sensor).unwrap_or(&Json::Null);
                    self.say("cogent", &format!("saw: {seen}"))?;
                } else {
                    self.say("cogent", &format!("echo: {text}"))?;
                }
            }
            "chat.history" => {
                let after = params["after_seq"].as_u64().unwrap_or(0);
                let messages: Vec<_> = self.state.messages.iter().skip(after as usize).collect();
                let page =
                    json!({"thread": THREAD, "messages": messages, "more": false, "busy": false});
                self.reply(app, id, Ok(page))?;
            }
            method => {
                let error = json!({"code": -32000, "message": format!("{method} is not known here"),
                    "data": {"code": "unsupported"}});
                self.reply(app, id, Err(error))?;
            }
        }
        Ok(())
    }

    /// What became of an `act`, which arrives in the inbox and not as an event.
    fn outcomes(&mut self) -> Result<(), HostError> {
        let bytes = self.ctx.read_file(INBOX)?.unwrap_or_default();
        let inbox = String::from_utf8(bytes).map_err(|_| HostError::InvalidArgument)?;
        let read = self.state.inbox_read;
        for line in inbox.lines().skip(read) {
            self.state.inbox_read += 1;
            let event = json(line)?["event"].take();
            let call = event["correlation_id"].as_str().unwrap_or_default();
            if self.state.acting.remove(call).is_none() {
                continue;
            }
            let result = &event["payload"]["result"];
            let text = match result["body_json"].as_str() {
                Some(body) if result["ok"] == true => format!("done: {body}"),
                Some(body) => format!("refused: {body}"),
                None => format!("failed: {}", event["payload"]["error"]["code"]),
            };
            self.say("cogent", &text)?;
        }
        Ok(())
    }
}

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let state = match ctx.read_file(STATE)? {
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| HostError::InvalidArgument)?,
        None => State::default(),
    };
    let mut cogent = Cogent { ctx, state };
    for event in events {
        match event.kind.as_str() {
            "aide.request" => cogent.request(&event.payload)?,
            "aide.sense" => {
                let reading = json(field(&event.payload, "params_json")?)?;
                if let Some(sensor) = reading["sensor"].as_str() {
                    let value = reading["value"].clone();
                    cogent.state.seen.insert(sensor.into(), value);
                }
            }
            "aide.closed" => {
                cogent.state.apps.remove(field(&event.payload, "app")?);
            }
            "runtime.inbox" => cogent.outcomes()?,
            _ => {}
        }
    }
    let now = cogent.ctx.logical_time;
    let waiting = cogent.state.acting.len();
    cogent.state.acting.retain(|_, given_up| *given_up > now);
    if cogent.state.acting.len() < waiting {
        cogent.say("cogent", "failed: no answer came")?;
    }
    let bytes = serde_json::to_vec(&cogent.state).map_err(|_| HostError::InvalidArgument)?;
    cogent.ctx.write_file(STATE, &bytes)
}
