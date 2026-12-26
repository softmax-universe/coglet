//! The gateway for a host that is not written in Rust, such as a Python host of
//! `coglet-seat`. The `coglet-llm-gateway` program reads one JSON value per line:
//! first the configuration, then one command at a time, and answers each command
//! with one line. The process that starts it is the trusted host.
//!
//! - `{"coglet": id, "request": abi::llm-request}` answers `{"reply": abi::llm-reply}`.
//! - `{"coglet": id}` answers `{"ledger": {"budget", "spent", "reserved"}}`.
//! - A command that cannot be carried out answers `{"error": text}`.
//!
//! `coglet` is the account that pays and owns the recording, and request ids are
//! unique within it. Asking again for a recorded request returns the recorded
//! reply without a provider call. A request whose earlier call left no receipt
//! is never sent again.
use crate::{
    Admission, Call, Gateway, Provider, Result, Route, db, decode_json, encode_json, failure,
    http::{Api, ChatPricing, HttpConfig, HttpProvider},
    recovery::{AdmissionError, RequestState},
};
use coglet_types::encode_typed;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    /// SQLite file holding budgets, spend and recordings.
    ledger: PathBuf,
    /// Micro-units of one currency that each account may spend.
    budget: i64,
    /// By the model name a guest puts in its request.
    models: BTreeMap<String, Model>,
}

/// The fields of [`HttpConfig`], with the key taken from an environment variable.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    api: String,
    endpoint: String,
    model: String,
    secret_env: String,
    max_output_tokens: u32,
    max_prompt_bytes: u32,
    input_micro_per_token: i64,
    output_micro_per_token: i64,
    timeout_ms: u64,
    #[serde(default)]
    cache_write_micro_per_token: Option<i64>,
    #[serde(default)]
    cache_read_micro_per_token: Option<i64>,
    #[serde(default)]
    max_tool_overhead_tokens: u32,
}

type Secrets = fn(&str) -> Result<String>;

fn environment(name: &str) -> Result<String> {
    std::env::var(name).map_err(|_| format!("environment variable {name} is not set"))
}

pub struct Host {
    gateway: Gateway,
    budget: i64,
    /// By provider identity, as recorded with each admitted request.
    providers: BTreeMap<String, HttpProvider<Secrets>>,
}

fn identity(name: &str, model: &str) -> String {
    format!("{name}/{model}")
}

fn refused(id: &str, code: &str, message: &str) -> Value {
    failure(id, code, message, 0).reply
}

impl Host {
    /// Open the ledger. Fails on a bad policy or a missing key, before any request.
    pub fn open(config: &str) -> Result<Self> {
        let config: Config =
            serde_json::from_str(config).map_err(|e| format!("configuration: {e}"))?;
        if config.budget < 0 {
            return Err("negative budget".into());
        }
        let mut routes = BTreeMap::new();
        let mut providers = BTreeMap::new();
        for (name, model) in config.models {
            environment(&model.secret_env)?;
            let provider = identity(&name, &model.model);
            let http = HttpProvider::new(
                HttpConfig {
                    api: Api::parse(&model.api)?,
                    endpoint: model.endpoint,
                    model: model.model,
                    secret_name: model.secret_env,
                    max_output_tokens: model.max_output_tokens,
                    max_prompt_bytes: model.max_prompt_bytes,
                    input_micro_per_token: model.input_micro_per_token,
                    output_micro_per_token: model.output_micro_per_token,
                    timeout: Duration::from_millis(model.timeout_ms),
                    chat: ChatPricing {
                        cache_write_micro_per_token: model.cache_write_micro_per_token,
                        cache_read_micro_per_token: model.cache_read_micro_per_token,
                        max_tool_overhead_tokens: model.max_tool_overhead_tokens,
                        ..ChatPricing::default()
                    },
                },
                environment as Secrets,
            )?;
            // A free model still needs a positive route ceiling.
            let ceiling = http.required_ceiling().max(1);
            routes.insert(
                name,
                Route {
                    provider: provider.clone(),
                    ceiling,
                },
            );
            providers.insert(provider, http);
        }
        Ok(Self {
            gateway: Gateway::open(config.ledger, routes)?,
            budget: config.budget,
            providers,
        })
    }

    /// Answer one command line. Never fails: errors are part of the answer.
    pub fn handle(&mut self, line: &str) -> Value {
        self.command(line)
            .unwrap_or_else(|error| json!({ "error": error }))
    }

    fn command(&mut self, line: &str) -> Result<Value> {
        let command: Value = serde_json::from_str(line).map_err(|e| format!("command: {e}"))?;
        let coglet = command["coglet"].as_str().ok_or("missing coglet")?;
        encode_typed("coglet-id", &coglet)?;
        match command.get("request") {
            Some(request) => Ok(json!({ "reply": self.ask(coglet, request)? })),
            None => self.ledger(coglet),
        }
    }

    fn ledger(&self, coglet: &str) -> Result<Value> {
        let known: bool = self
            .gateway
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM accounts WHERE coglet=?)",
                [coglet],
                |row| row.get(0),
            )
            .map_err(db)?;
        let (budget, spent, reserved) = if known {
            let ledger = self.gateway.ledger(coglet)?;
            (ledger.budget, ledger.spent, ledger.reserved)
        } else {
            (self.budget, 0, 0)
        };
        Ok(json!({"ledger": {"budget": budget, "spent": spent, "reserved": reserved}}))
    }

    fn ask(&mut self, coglet: &str, request: &Value) -> Result<Value> {
        let raw = encode_json("llm-request", request)?;
        let id = request["id"].as_str().ok_or("id")?;
        if request["capability"] != "llm.chat" {
            return Ok(refused(
                id,
                "permission_denied",
                "this host answers only llm.chat",
            ));
        }
        match self.gateway.request_state(coglet, id)? {
            Some(old) => {
                if encode_json("llm-request", &old.call.request)? != raw {
                    return Ok(refused(id, "conflict", "the request id is already used"));
                }
                match old.state {
                    // Admitted but never claimed, so nothing was sent.
                    RequestState::Queued => {
                        if !self.providers.contains_key(&old.call.provider) {
                            return Ok(refused(id, "unavailable", "the model changed"));
                        }
                    }
                    RequestState::Uncertain => {
                        return Ok(refused(
                            id,
                            "unavailable",
                            "an earlier call has no receipt and is not sent again",
                        ));
                    }
                    RequestState::Terminal { reply, .. }
                    | RequestState::DeliveryIntent { reply, .. }
                    | RequestState::ConfirmedInbox { reply, .. } => {
                        return decode_json("llm-reply", &reply);
                    }
                }
            }
            None => {
                if let Err((code, message)) = self.admit(coglet, request)? {
                    return Ok(refused(id, code, message));
                }
            }
        }
        let providers = &mut self.providers;
        let sent = self.gateway.dispatch_exact_checked(
            coglet,
            id,
            |_| Ok(()),
            |call| {
                providers
                    .get_mut(&call.provider)
                    .ok_or_else(|| "unsupported provider".to_owned())?
                    .complete(call)
            },
        );
        match sent {
            Ok(true) => decode_json("llm-reply", &self.gateway.replay(coglet, id)?),
            Ok(false) => Ok(refused(id, "unavailable", "the call is already taken")),
            Err(error) => {
                // The gateway's errors carry no keys, URLs or provider text.
                eprintln!("request {id}: {error}");
                Ok(refused(id, "unavailable", "the model call failed"))
            }
        }
    }

    /// Reserve a new request. The inner error is a refusal for the guest.
    fn admit(
        &mut self,
        coglet: &str,
        request: &Value,
    ) -> Result<std::result::Result<(), (&'static str, &'static str)>> {
        const EXHAUSTED: (&str, &str) = ("resource_exhausted", "the budget is spent");
        let Some(route) = request["model"]
            .as_str()
            .and_then(|model| self.gateway.routes.get(model))
            .cloned()
        else {
            return Ok(Err(("not_found", "no such model")));
        };
        match self.gateway.set_budget(coglet, self.budget) {
            Ok(()) => {}
            Err(error) if error == "budget below committed exposure" => return Ok(Err(EXHAUSTED)),
            Err(error) => return Err(error),
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "clock unavailable")?
            .as_millis();
        let admitted = self.gateway.enqueue_exact_at(
            Admission {
                coglet,
                llm_complete_granted: false,
                llm_chat_granted: true,
            },
            &Call {
                coglet: coglet.into(),
                request: request.clone(),
                provider: route.provider,
                ceiling: route.ceiling,
            },
            u64::try_from(now).map_err(|_| "clock overflow")?,
        );
        match admitted {
            Ok(_) => Ok(Ok(())),
            Err(AdmissionError::Rejected(error)) if error.starts_with("resource_exhausted") => {
                Ok(Err(EXHAUSTED))
            }
            Err(error) => Err(error.to_string()),
        }
    }
}
