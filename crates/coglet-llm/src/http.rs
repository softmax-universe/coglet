//! Non-streaming, text-only provider adapters. All configuration is trusted host policy.
//! Invoke on a bounded blocking outbox worker, never an async reactor or guest handle.
use crate::{Call, Completion, Provider, Result, failure};
pub mod pool;
use reqwest::{
    Url,
    blocking::Client,
    header::{AUTHORIZATION, HeaderValue},
};
use serde_json::{Value, json};
use std::{
    io::Read,
    time::{Duration, Instant},
};

#[cfg(test)]
mod decline_tests;

const DECLINE_COOLDOWN: Duration = Duration::from_secs(180);

#[derive(Clone, Copy)]
pub enum Api {
    OpenAi,
    Anthropic,
}
/// Pricing is integer micro-units per token, rounded UP by the deployment if needed.
/// Use only text models with known byte-token bounds and no ancillary charges.
pub struct HttpConfig {
    pub api: Api,
    /// Full trusted URL: https in production, http only for literal loopback fakes/proxy.
    pub endpoint: String,
    pub model: String,
    pub secret_name: String,
    pub max_output_tokens: u32,
    pub max_prompt_bytes: u32,
    pub input_micro_per_token: i64,
    pub output_micro_per_token: i64,
    pub timeout: Duration,
}
/// Implement with the hub secret store. Secrets are resolved per call, not journaled.
/// Errors must not include credentials; this adapter deliberately discards their text.
pub trait SecretStore {
    fn get(&mut self, name: &str) -> Result<String>;
}
impl<F: FnMut(&str) -> Result<String>> SecretStore for F {
    fn get(&mut self, name: &str) -> Result<String> {
        self(name)
    }
}
/// Host-only measurements, never provider credentials or prompt/reply content.
#[derive(Clone, Debug, Default)]
pub struct Timings {
    pub preflight_ms: u64,
    pub total_ms: u64,
    pub prompt_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
}
pub struct HttpProvider<S> {
    timings: Option<Timings>,
    config: HttpConfig,
    endpoint: Url,
    client: Client,
    secrets: S,
    ceiling: i64,
    decline_until: Option<Instant>,
}
impl HttpConfig {
    /// Pure startup validation: no secret lookup, client construction or I/O.
    pub(crate) fn validated(&self) -> Result<(Url, i64)> {
        let config = self;
        let endpoint = Url::parse(&config.endpoint).map_err(|_| "invalid provider endpoint")?;
        let loopback = endpoint
            .host_str()
            .is_some_and(|h| h == "127.0.0.1" || h == "[::1]" || h == "::1");
        if !(endpoint.scheme() == "https" || endpoint.scheme() == "http" && loopback)
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err("unsafe provider endpoint".into());
        }
        if config.max_output_tokens == 0
            || config.max_prompt_bytes == 0
            || config.model.is_empty()
            || config.secret_name.is_empty()
            || config.input_micro_per_token < 0
            || config.output_micro_per_token < 0
            || config.timeout.is_zero()
        {
            return Err("invalid provider policy".into());
        }
        // At most one token per UTF-8 byte plus a conservative 1024-token fixed wrapper.
        // Models not satisfying this configured deployment contract must not be routed here.
        let ceiling = (i64::from(config.max_prompt_bytes) + 1024)
            .checked_mul(config.input_micro_per_token)
            .and_then(|x| {
                i64::from(config.max_output_tokens)
                    .checked_mul(config.output_micro_per_token)
                    .and_then(|y| x.checked_add(y))
            })
            .ok_or("pricing overflow")?;
        Ok((endpoint, ceiling))
    }
    /// Validate the trusted local subscription-pool profile before starting work.
    pub fn validate_loopback(&self) -> Result<i64> {
        let (url, ceiling) = self.validated()?;
        if url.scheme() != "http" || !matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "::1"))
        {
            return Err("subscription pool must be literal loopback".into());
        }
        Ok(ceiling)
    }
}
impl<S: SecretStore> HttpProvider<S> {
    pub fn new(config: HttpConfig, secrets: S) -> Result<Self> {
        let (endpoint, ceiling) = config.validated()?;
        // Share the process provider with iroh; an existing installation wins.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = Client::builder()
            .timeout(config.timeout)
            .connect_timeout(config.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .build()
            .map_err(|_| "provider client setup failed")?;
        Ok(Self {
            timings: None,
            decline_until: None,
            config,
            endpoint,
            client,
            secrets,
            ceiling,
        })
    }
    pub fn take_timings(&mut self) -> Option<Timings> {
        self.timings.take()
    }
    pub fn required_ceiling(&self) -> i64 {
        self.ceiling
    }
}
impl<S: SecretStore> Provider for HttpProvider<S> {
    fn complete(&mut self, call: &Call) -> Result<Completion> {
        self.complete_checked(call, || Ok(()))
    }
    fn complete_scoped(
        &mut self,
        call: &Call,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Completion> {
        self.complete_checked(call, check)
    }
}
impl<S: SecretStore> HttpProvider<S> {
    /// Host-authorized dispatch. Recheck after the potentially blocking secret
    /// lookup and immediately before send; never hold an Authority lock over I/O.
    /// A denial after claim is uncertain, not an invented provider receipt.
    pub fn complete_checked(
        &mut self,
        call: &Call,
        authorize: impl FnMut() -> Result<()>,
    ) -> Result<Completion> {
        self.complete_with_clock(call, authorize, Instant::now)
    }

    // Private monotonic time seam; production always samples Instant::now.
    fn complete_with_clock(
        &mut self,
        call: &Call,
        mut authorize: impl FnMut() -> Result<()>,
        mut now: impl FnMut() -> Instant,
    ) -> Result<Completion> {
        self.timings = None;
        let preflight = std::time::Instant::now();
        authorize().map_err(|_| "permission_denied".to_owned())?;
        let id = call.request["id"]
            .as_str()
            .ok_or("missing request identity")?;
        let rejected = |code, msg| Ok(failure(id, code, msg, 0));
        let input = call.request["input"]
            .as_object()
            .ok_or("invalid provider input")?;
        let Some(body) = request_body(&self.config, input) else {
            return rejected(
                "invalid_argument",
                "unsupported or oversized provider input",
            );
        };
        if call.ceiling < self.ceiling {
            return rejected(
                "resource_exhausted",
                "route ceiling below configured provider maximum",
            );
        }
        // Validate and authorize every new call, even while declining. No secret
        // or provider content is retained, and suppressed calls never move expiry.
        if self.decline_until.is_some_and(|until| now() < until) {
            return rejected("unavailable", "provider temporarily unavailable");
        }
        let secret_value = match self.secrets.get(&self.config.secret_name) {
            Ok(s) => s,
            Err(_) => return rejected("unavailable", "provider secret unavailable"),
        };
        let mut secret = match HeaderValue::from_str(&secret_value) {
            Ok(s) if !s.is_empty() => s,
            _ => return rejected("unavailable", "provider secret invalid"),
        };
        secret.set_sensitive(true);
        let mut builder = self.client.post(self.endpoint.clone());
        match self.config.api {
            Api::OpenAi => {
                let mut bearer = HeaderValue::from_str(&format!(
                    "Bearer {}",
                    secret.to_str().map_err(|_| "invalid provider secret")?
                ))
                .map_err(|_| "invalid provider secret")?;
                bearer.set_sensitive(true);
                builder = builder.header(AUTHORIZATION, bearer);
            }
            Api::Anthropic => {
                builder = builder
                    .header("x-api-key", secret)
                    .header("anthropic-version", "2023-06-01");
            }
        }
        authorize().map_err(|_| "permission_denied".to_owned())?;
        let started = std::time::Instant::now();
        let preflight_ms = started.duration_since(preflight).as_millis() as u64;
        let response = builder
            .json(&body)
            .send()
            .map_err(|_| "uncertain provider transport")?;
        let status = response.status().as_u16();
        if matches!(status, 401 | 402) {
            self.decline_until = Some(now() + DECLINE_COOLDOWN);
        }
        let code = match status {
            400 | 413 | 422 => Some("invalid_argument"),
            401 | 403 => Some("permission_denied"),
            404 => Some("not_found"),
            429 => Some("resource_exhausted"),
            _ => None,
        };
        if let Some(code) = code {
            return rejected(code, "provider rejected request");
        }
        if !(200..300).contains(&status) {
            return Err("uncertain provider response".into());
        }
        let mut raw = Vec::new();
        response
            .take(1_048_577)
            .read_to_end(&mut raw)
            .map_err(|_| "uncertain provider body")?;
        if raw.len() > 1_048_576 {
            return Err("oversized provider receipt".into());
        }
        let completion = decode_receipt(&self.config, id, &raw, &secret_value)?;
        let value: Value = serde_json::from_slice(&raw).map_err(|_| "invalid provider receipt")?;
        self.timings = Some(Timings {
            preflight_ms,
            total_ms: started.elapsed().as_millis() as u64,
            prompt_tokens: completion.reply["output"]["input_tokens"].as_u64(),
            cached_tokens: match self.config.api {
                Api::OpenAi => value["usage"]["prompt_tokens_details"]["cached_tokens"].as_u64(),
                // Nonzero Anthropic cache billing is independently refused above.
                Api::Anthropic => value["usage"]["cache_read_input_tokens"].as_u64(),
            },
        });
        Ok(completion)
    }
}

// Shared by ordinary HTTP and synchronous writer-gated pool transport.
pub(crate) fn decode_receipt(
    config: &HttpConfig,
    id: &str,
    raw: &[u8],
    secret_value: &str,
) -> Result<Completion> {
    let value: Value = serde_json::from_slice(raw).map_err(|_| "invalid provider receipt")?;
    let (text, input, output) = match config.api {
        Api::OpenAi => {
            let choices = value["choices"]
                .as_array()
                .ok_or("missing provider choices")?;
            if choices.len() != 1 || !choices[0]["message"]["tool_calls"].is_null() {
                return Err("unsupported provider choices".into());
            }
            (
                choices[0]["message"]["content"]
                    .as_str()
                    .ok_or("missing provider text")?
                    .to_owned(),
                value["usage"]["prompt_tokens"].as_u64(),
                value["usage"]["completion_tokens"].as_u64(),
            )
        }
        Api::Anthropic => {
            for key in ["cache_creation_input_tokens", "cache_read_input_tokens"] {
                if value["usage"]
                    .get(key)
                    .is_some_and(|n| n.as_u64() != Some(0))
                {
                    return Err("unsupported cache billing".into());
                }
            }
            let blocks = value["content"]
                .as_array()
                .ok_or("missing provider content")?;
            let mut text = String::new();
            for block in blocks {
                if block["type"] != "text" {
                    return Err("unsupported provider content".into());
                }
                text.push_str(block["text"].as_str().ok_or("missing provider text")?);
            }
            (
                text,
                value["usage"]["input_tokens"].as_u64(),
                value["usage"]["output_tokens"].as_u64(),
            )
        }
    };
    // A provider/proxy may reflect its authentication header into otherwise
    // valid successful text. Never turn that into a durable gateway reply.
    // Billing remains uncertain: retain exposure for actual-receipt
    // reconciliation rather than inventing an unbilled terminal failure.
    if text.contains(secret_value) {
        return Err("provider receipt contains credential".into());
    }
    let input = input.ok_or("missing provider usage")?;
    let output = output.ok_or("missing provider usage")?;
    if input > u64::from(config.max_prompt_bytes) + 1024
        || output > u64::from(config.max_output_tokens)
    {
        return Err("provider exceeded token contract".into());
    }
    let cost = i64::try_from(input)
        .ok()
        .and_then(|n| n.checked_mul(config.input_micro_per_token))
        .and_then(|x| {
            i64::try_from(output)
                .ok()
                .and_then(|n| n.checked_mul(config.output_micro_per_token))
                .and_then(|y| x.checked_add(y))
        })
        .ok_or("provider cost overflow")?;
    let mut telemetry = json!({"text":text,"input_tokens":input,"output_tokens":output});
    if matches!(config.api, Api::OpenAi)
        && let Some(cached) = value["usage"]["prompt_tokens_details"].get("cached_tokens")
    {
        let cached = cached
            .as_u64()
            .filter(|n| *n <= input)
            .ok_or("invalid cache usage")?;
        telemetry["cached_tokens"] = json!(cached);
    }
    Ok(Completion {
        reply: json!({"request_id":id,"status":"succeeded","output":telemetry}),
        cost,
    })
}

pub(crate) fn request_body(
    config: &HttpConfig,
    input: &serde_json::Map<String, Value>,
) -> Option<Value> {
    let (system, user) = match input.len() {
        1 => (None, input.get("prompt")?.as_str()?),
        2 => (
            Some(input.get("system")?.as_str()?),
            input.get("user")?.as_str()?,
        ),
        _ => return None,
    };
    if system.map_or(0, str::len).saturating_add(user.len()) > config.max_prompt_bytes as usize {
        return None;
    }
    let mut messages = vec![];
    if let Some(system) = system.filter(|_| matches!(config.api, Api::OpenAi)) {
        messages.push(json!({"role":"system","content":system}));
    }
    messages.push(json!({"role":"user","content":user}));
    let mut body = json!({"model":config.model,"messages":messages,"stream":false});
    match config.api {
        Api::OpenAi => {
            body["max_completion_tokens"] = json!(config.max_output_tokens);
            // Fast concierge tier is non-reasoning; the slow gpt-5.4 planner keeps
            // its default reasoning behavior.
            let nano = config.model.starts_with("gpt-5.4-nano")
                || config.model.ends_with("/gpt-5.4-nano");
            if nano {
                body["reasoning_effort"] = json!("none");
            }
        }
        Api::Anthropic => {
            body["max_tokens"] = json!(config.max_output_tokens);
            if let Some(system) = system {
                body["system"] = json!(system);
            }
        }
    }
    Some(body)
}
