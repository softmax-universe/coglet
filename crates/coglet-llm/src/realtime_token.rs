//! Ephemeral Realtime voice session-token minting (ADR-0049 §1, slice S1).
//!
//! The hub resolves the real provider API key through a host [`SecretStore`]
//! (normally [`crate::broker_secrets::TokenBrokerStore`]) and exchanges it for a
//! short-lived, single-session client token. Only that ephemeral token crosses
//! to `Softmax.app`; the provider key never ships in the app bundle and never
//! enters a coglet. Invoke on a bounded blocking worker, never an async reactor.
use crate::{Result, http::SecretStore};
use reqwest::{
    Url,
    blocking::Client,
    header::{AUTHORIZATION, HeaderValue},
};
use serde_json::{Value, json};
use std::{fmt, io::Read, time::Duration};

/// Hard ceiling on requested token lifetime. Tokens only need to outlive the
/// WarmEars pre-warm window plus one turn; longer lifetimes widen exposure.
pub const MAX_TOKEN_TTL: Duration = Duration::from_secs(600);
const MAX_RECEIPT: usize = 65_536;

/// A two-letter ISO-639-1 code with an optional BCP-47 region: `en`, `en-US`, `es-419`.
pub fn valid_language(tag: &str) -> bool {
    let (code, region) = match tag.split_once('-') {
        Some((code, region)) => (code, Some(region)),
        None => (tag, None),
    };
    code.len() == 2
        && code.bytes().all(|b| b.is_ascii_lowercase())
        && region.is_none_or(|r| {
            r.len() == 2 && r.bytes().all(|b| b.is_ascii_uppercase())
                || r.len() == 3 && r.bytes().all(|b| b.is_ascii_digit())
        })
}

/// Pure OpenAI GA Realtime transcription session update. Send after connecting
/// an authorized transcription session; this does not mint a token or send audio.
/// Rebuild between turns when context changes. Language is a two-letter ISO-639-1
/// hint (None means automatic detection). Context is data, not session instructions.
pub fn transcription_session_update(
    context: &crate::transcript_cleaner::VoiceContext,
    language: Option<&str>,
) -> Result<Value> {
    if language.is_some_and(|s| s.len() != 2 || !s.bytes().all(|b| b.is_ascii_lowercase())) {
        return Err("invalid transcription language".into());
    }
    let mut transcription = json!({
        "model": "gpt-4o-transcribe",
    });
    let prompt = context.asr_prompt();
    if !prompt.is_empty() {
        transcription["prompt"] = json!(prompt);
    }
    if let Some(language) = language {
        transcription["language"] = json!(language);
    }
    Ok(json!({
        "type": "session.update",
        "session": {
            "type": "transcription",
            "audio": {"input": {
                "format": {"type": "audio/pcm", "rate": 24000},
                "transcription": transcription,
                "turn_detection": {"type": "server_vad"},
            }},
        },
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RealtimeProvider {
    /// OpenAI Realtime API (`POST /v1/realtime/client_secrets`).
    OpenAiRealtime,
    /// Google Gemini Live API (`POST /v1alpha/auth_tokens`, constrained session).
    GeminiLive,
}
impl RealtimeProvider {
    /// Route names shared with `RealtimeSessionManager.swift`.
    pub fn route(self) -> &'static str {
        match self {
            Self::OpenAiRealtime => "openai_realtime",
            Self::GeminiLive => "gemini_live",
        }
    }
    pub fn from_route(route: &str) -> Option<Self> {
        match route {
            "openai_realtime" => Some(Self::OpenAiRealtime),
            "gemini_live" => Some(Self::GeminiLive),
            _ => None,
        }
    }
}

/// Trusted host policy. No field comes from the app request except the route.
pub struct RealtimeTokenConfig {
    pub provider: RealtimeProvider,
    /// Full trusted mint URL: https, or http only for literal loopback fakes.
    pub endpoint: String,
    pub model: String,
    /// Optional provider voice name (OpenAI only; Gemini sets voice in setup).
    pub voice: Option<String>,
    /// Logical secret name resolved through the host secret store.
    pub secret_name: String,
    pub ttl: Duration,
    pub timeout: Duration,
}

/// Minted client token. `Debug` never prints the value.
#[derive(Clone, PartialEq, Eq)]
pub struct EphemeralToken {
    pub route: &'static str,
    pub value: String,
    pub expires_at_unix: u64,
    pub model: String,
    /// WebSocket URL the app connects to (no credential embedded).
    pub connect_url: String,
}
impl fmt::Debug for EphemeralToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EphemeralToken")
            .field("route", &self.route)
            .field("value", &"[REDACTED]")
            .field("expires_at_unix", &self.expires_at_unix)
            .field("model", &self.model)
            .finish()
    }
}
impl EphemeralToken {
    /// Wire body returned to the authenticated owner app.
    pub fn to_json(&self) -> Value {
        json!({
            "route": self.route,
            "token": self.value,
            "expires_at": self.expires_at_unix,
            "model": self.model,
            "url": self.connect_url,
        })
    }
}

pub struct RealtimeTokenMinter<S> {
    config: RealtimeTokenConfig,
    endpoint: Url,
    client: Client,
    secrets: S,
    transcription_session: Option<Value>,
}

impl<S: SecretStore> RealtimeTokenMinter<S> {
    pub fn new(config: RealtimeTokenConfig, secrets: S) -> Result<Self> {
        let endpoint = Url::parse(&config.endpoint).map_err(|_| "invalid mint endpoint")?;
        let loopback = endpoint
            .host_str()
            .is_some_and(|h| h == "127.0.0.1" || h == "[::1]" || h == "::1");
        if !(endpoint.scheme() == "https" || endpoint.scheme() == "http" && loopback)
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err("unsafe mint endpoint".into());
        }
        if config.model.is_empty()
            || !config
                .model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._/".contains(&b))
            || config.secret_name.is_empty()
            || config.ttl.as_secs() < 10
            || config.ttl > MAX_TOKEN_TTL
            || config.timeout.is_zero()
        {
            return Err("invalid realtime token policy".into());
        }
        // Share the process provider with iroh; an existing installation wins.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = Client::builder()
            .timeout(config.timeout)
            .connect_timeout(config.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .build()
            .map_err(|_| "mint client setup failed")?;
        Ok(Self {
            config,
            endpoint,
            client,
            secrets,
            transcription_session: None,
        })
    }

    /// OpenAI or Gemini transcription-only minter. Policy/model/context must be authorized
    /// by the embedding host, never taken directly from an untrusted app request.
    /// `manual_turns` disables VAD so the host commits each utterance explicitly.
    /// Without `language` ([`valid_language`]) the provider guesses it per utterance,
    /// and short or noisy audio can come back in a language nobody spoke.
    /// Reuses the same secret resolution, HTTP limits and receipt validation.
    pub fn new_transcription(
        config: RealtimeTokenConfig,
        secrets: S,
        context: &crate::transcript_cleaner::VoiceContext,
        language: Option<&str>,
        manual_turns: bool,
    ) -> Result<Self> {
        if !language.is_none_or(valid_language) {
            return Err("invalid transcription language".into());
        }
        let session = match config.provider {
            RealtimeProvider::OpenAiRealtime => {
                // OpenAI takes the bare language; Gemini documents the regional tag.
                let code = language.and_then(|tag| tag.get(..2));
                let mut session = transcription_session_update(context, code)?["session"].take();
                session["audio"]["input"]["transcription"]["model"] = json!(config.model);
                if manual_turns {
                    session["audio"]["input"]["turn_detection"] = Value::Null;
                }
                session
            }
            RealtimeProvider::GeminiLive => {
                let mut transcription = json!({"mode": "VERBATIM"});
                if let Some(lang) = language {
                    transcription["languageCodes"] = json!([lang]);
                }
                json!({
                    "model": gemini_model(&config.model),
                    "generationConfig": {"responseModalities": ["TEXT"]},
                    "realtimeInputConfig": {"automaticActivityDetection": {"disabled": manual_turns}},
                    "inputAudioTranscription": transcription,
                })
            }
        };
        let mut minter = Self::new(config, secrets)?;
        minter.transcription_session = Some(session);
        Ok(minter)
    }

    /// Provider request body (pure; contains no secret).
    pub fn request_body(&self, now_unix: u64) -> Value {
        let ttl = self.config.ttl.as_secs();
        if let Some(session) = &self.transcription_session {
            return match self.config.provider {
                RealtimeProvider::OpenAiRealtime => json!({
                    "expires_after": {"anchor": "created_at", "seconds": ttl},
                    "session": session,
                }),
                RealtimeProvider::GeminiLive => json!({
                    "uses": 1,
                    "expireTime": rfc3339(now_unix + ttl),
                    "newSessionExpireTime": rfc3339(now_unix + ttl),
                    "bidiGenerateContentSetup": session,
                }),
            };
        }
        match self.config.provider {
            RealtimeProvider::OpenAiRealtime => {
                let mut session = json!({"type": "realtime", "model": self.config.model});
                if let Some(voice) = &self.config.voice {
                    session["audio"] = json!({"output": {"voice": voice}});
                }
                json!({
                    "expires_after": {"anchor": "created_at", "seconds": ttl},
                    "session": session,
                })
            }
            RealtimeProvider::GeminiLive => json!({
                "uses": 1,
                "expireTime": rfc3339(now_unix + ttl),
                // The session itself must start within the same window.
                "newSessionExpireTime": rfc3339(now_unix + ttl),
                "bidiGenerateContentSetup": {"model": gemini_model(&self.config.model)},
            }),
        }
    }

    /// Resolve the provider key and mint one ephemeral token.
    pub fn mint(&mut self, now_unix: u64) -> Result<EphemeralToken> {
        self.mint_with_secret(|secrets, name| {
            let key = secrets
                .get(name)
                .map_err(|_| "realtime provider secret unavailable")?;
            Ok((key, now_unix))
        })
    }

    /// Resolve exactly once under the host's current authority guard, then release
    /// that custody before provider I/O. The returned time includes secret wait.
    pub fn mint_with_secret(
        &mut self,
        resolve: impl FnOnce(&mut S, &str) -> Result<(String, u64)>,
    ) -> Result<EphemeralToken> {
        let (key, now_unix) = resolve(&mut self.secrets, &self.config.secret_name)?;
        let mut builder = self.client.post(self.endpoint.clone());
        match self.config.provider {
            RealtimeProvider::OpenAiRealtime => {
                let mut bearer = HeaderValue::from_str(&format!("Bearer {key}"))
                    .map_err(|_| "realtime provider secret invalid")?;
                bearer.set_sensitive(true);
                builder = builder.header(AUTHORIZATION, bearer);
            }
            RealtimeProvider::GeminiLive => {
                let mut header =
                    HeaderValue::from_str(&key).map_err(|_| "realtime provider secret invalid")?;
                header.set_sensitive(true);
                builder = builder.header("x-goog-api-key", header);
            }
        }
        drop(key);
        let response = builder
            .json(&self.request_body(now_unix))
            .send()
            .map_err(|_| "realtime mint transport failed")?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(match status {
                401 | 403 => "realtime mint permission_denied",
                429 => "realtime mint resource_exhausted",
                _ => "realtime mint unavailable",
            }
            .into());
        }
        let mut raw = Vec::new();
        response
            .take(MAX_RECEIPT as u64 + 1)
            .read_to_end(&mut raw)
            .map_err(|_| "realtime mint body failed")?;
        if raw.len() > MAX_RECEIPT {
            return Err("oversized realtime mint receipt".into());
        }
        let body: Value =
            serde_json::from_slice(&raw).map_err(|_| "invalid realtime mint receipt")?;
        let mut token = parse_receipt(&self.config, &body, now_unix)?;
        if self.transcription_session.is_some()
            && self.config.provider == RealtimeProvider::OpenAiRealtime
        {
            token.connect_url = "wss://api.openai.com/v1/realtime?intent=transcription".into();
        }
        Ok(token)
    }
}

fn gemini_model(model: &str) -> String {
    if model.starts_with("models/") {
        model.to_owned()
    } else {
        format!("models/{model}")
    }
}

/// Normalize a provider receipt. Never trusts a provider expiry past policy TTL.
pub fn parse_receipt(
    config: &RealtimeTokenConfig,
    body: &Value,
    now_unix: u64,
) -> Result<EphemeralToken> {
    let ceiling = now_unix + config.ttl.as_secs();
    let (value, expires, url) = match config.provider {
        RealtimeProvider::OpenAiRealtime => {
            // GA shape: {value, expires_at}; beta shape: {client_secret:{value,expires_at}}.
            let holder = body.get("client_secret").unwrap_or(body);
            let value = holder["value"].as_str().ok_or("missing realtime token")?;
            let expires = holder["expires_at"].as_u64().unwrap_or(ceiling);
            (
                value,
                expires,
                format!("wss://api.openai.com/v1/realtime?model={}", config.model),
            )
        }
        RealtimeProvider::GeminiLive => {
            let value = body["name"].as_str().ok_or("missing realtime token")?;
            (
                value,
                ceiling,
                format!(
                    "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.{}.GenerativeService.BidiGenerateContentConstrained",
                    if config.endpoint.contains("/v1beta/") {
                        "v1beta"
                    } else {
                        "v1alpha"
                    }
                ),
            )
        }
    };
    if value.is_empty() || value.len() > 4096 || !value.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("invalid realtime token".into());
    }
    if expires <= now_unix {
        return Err("realtime token already expired".into());
    }
    Ok(EphemeralToken {
        route: config.provider.route(),
        value: value.to_owned(),
        expires_at_unix: expires.min(ceiling),
        model: config.model.clone(),
        connect_url: url,
    })
}

/// UTC RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`) without a date dependency.
pub fn rfc3339(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let secs = unix % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}
